pub mod pdf_typst;
pub mod text_writers;
pub mod xlsx_writer;

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::time::Instant;

use duckdb::Connection;

use crate::engine::ingest::emit_progress;
use crate::engine::query_builder::build_query_parts;
use crate::engine::schema::{resolve_sheet, ResolvedSheet};
use crate::error::{AppError, AppResult};
use crate::export::pdf_typst::{
    compile_report_to_pdf_bytes, open_native_pdf_print_preview, CompiledReportData,
};
use crate::export::text_writers::{
    sanitize_xml_tag, write_csv_header, write_csv_row, write_json_end, write_json_row,
    write_json_start, write_sql_batch, write_sql_ddl, write_xml_end, write_xml_row,
    write_xml_start, write_yaml_row,
};
use crate::export::xlsx_writer::StreamingXlsxWorkbook;
use crate::security::{atomic_write_to_unique_path, resolve_unique_path, validate_export_target};
use crate::tasks::TaskGuard;
use crate::types::{
    ColumnProfile, ExportDatasetResult, ExportFormat, ExportOptions, ExportPdfResult,
    KpiMetricResult, ReportBlock, ReportDocumentSpec, ReportKpiItem, TaskProgressPayload,
    ValueMode,
};

const EXPORT_CHUNK_SIZE: u64 = 10_000;

/// Stream all rows of a resolved sheet in 10k-row chunks (with active edits and optional Excel display).
pub fn stream_sheet_rows<F>(
    conn: &Connection,
    sheet: &ResolvedSheet,
    value_mode: ValueMode,
    guard: &TaskGuard,
    mut on_chunk: F,
) -> AppResult<u64>
where
    F: FnMut(u64, &[Vec<String>]) -> AppResult<()>,
{
    let col_count = sheet.headers.len();
    let all_cols: Vec<usize> = (0..col_count).collect();
    let parts = build_query_parts(
        sheet,
        &[],
        &[],
        value_mode,
        &all_cols,
        if value_mode == ValueMode::Excel && sheet.has_display {
            &all_cols
        } else {
            &[]
        },
    )?;

    let joined_meta: std::collections::HashSet<usize> =
        if value_mode == ValueMode::Excel && sheet.has_display && sheet.meta_table.is_some() {
            all_cols.iter().copied().collect()
        } else {
            std::collections::HashSet::new()
        };

    let select_exprs: Vec<String> = (0..col_count)
        .map(|i| parts.eff_shown(sheet, i, value_mode, &joined_meta))
        .collect();

    let sql = format!(
        "{}SELECT {} {} {} ORDER BY s.__row_id ASC LIMIT ? OFFSET ?",
        parts.cte,
        select_exprs.join(", "),
        parts.from_joins,
        parts.where_clause,
    );

    let mut offset = 0u64;
    let mut chunk: Vec<Vec<String>> = Vec::with_capacity(EXPORT_CHUNK_SIZE as usize);

    loop {
        guard.check_cancelled()?;
        chunk.clear();

        let mut stmt = conn.prepare(&sql)?;
        let mut iter_params = parts.params.clone();
        iter_params.push(duckdb::types::Value::BigInt(EXPORT_CHUNK_SIZE as i64));
        iter_params.push(duckdb::types::Value::BigInt(offset as i64));

        let rows_iter = stmt.query_map(duckdb::params_from_iter(iter_params.iter()), |row| {
            let mut vals = Vec::with_capacity(col_count);
            for i in 0..col_count {
                let s: Option<String> = row.get(i)?;
                vals.push(s.unwrap_or_default());
            }
            Ok(vals)
        })?;

        for r in rows_iter {
            chunk.push(r?);
        }

        if chunk.is_empty() {
            break;
        }
        let got = chunk.len() as u64;
        on_chunk(offset, &chunk)?;
        offset += got;
        if got < EXPORT_CHUNK_SIZE {
            break;
        }
    }

    Ok(offset)
}

fn format_ext(fmt: ExportFormat) -> &'static str {
    match fmt {
        ExportFormat::Xlsx => "xlsx",
        ExportFormat::Csv => "csv",
        ExportFormat::Json => "json",
        ExportFormat::Xml => "xml",
        ExportFormat::Yaml => "yaml",
        ExportFormat::Sql => "sql",
    }
}

#[allow(clippy::too_many_arguments)]
pub fn export_dataset_to_file<F>(
    conn: &Connection,
    sheet_ids: &[String],
    format: ExportFormat,
    target_path: &str,
    value_mode: ValueMode,
    options: &ExportOptions,
    use_working_steps: bool,
    allowed_roots: &[PathBuf],
    task_id: &str,
    guard: &TaskGuard,
    mut on_progress: F,
) -> AppResult<ExportDatasetResult>
where
    F: FnMut(TaskProgressPayload),
{
    if sheet_ids.is_empty() {
        return Err(AppError::invalid_input("请至少选择一张要导出的工作表"));
    }
    if format != ExportFormat::Xlsx && sheet_ids.len() > 1 {
        return Err(AppError::invalid_input(
            "仅 Excel (.xlsx) 格式支持单文件多工作表导出",
        ));
    }

    let validated = validate_export_target(target_path, Some(format_ext(format)), allowed_roots)?;
    let final_path = resolve_unique_path(&validated)?;
    let parent = final_path
        .parent()
        .ok_or_else(|| AppError::permission_denied("无法确定导出目录"))?;

    let mut sheets = Vec::with_capacity(sheet_ids.len());
    let mut total_rows_all = 0u64;
    for sid in sheet_ids {
        let resolved = resolve_sheet(conn, sid, use_working_steps)?;
        total_rows_all += resolved.row_count;
        sheets.push(resolved);
    }

    let mut last_emit = Instant::now();
    emit_progress(
        &mut on_progress,
        &mut last_emit,
        task_id,
        "exporting",
        0,
        Some(total_rows_all),
        "正在准备流式导出…".to_string(),
        true,
    );

    let tmp_name = format!(".{}.tablesmith.tmp", crate::security::new_hex_id());
    let tmp_path = parent.join(tmp_name);

    let export_res = (|| -> AppResult<()> {
        if format == ExportFormat::Xlsx {
            let mut wb = StreamingXlsxWorkbook::new();
            let mut written_total = 0u64;

            for sheet in &sheets {
                let custom_name = options
                    .xlsx_sheet_names
                    .as_ref()
                    .and_then(|m| m.get(&sheet.sheet_id))
                    .map(String::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&sheet.name);

                wb.write_sheet_streaming(custom_name, &sheet.headers, value_mode, |emit_row| {
                    stream_sheet_rows(conn, sheet, value_mode, guard, |offset, rows| {
                        for (i, r) in rows.iter().enumerate() {
                            let excel_row = (offset as u32)
                                .saturating_add(i as u32)
                                .saturating_add(1);
                            emit_row(excel_row, r)?;
                        }
                        written_total += rows.len() as u64;
                        emit_progress(
                            &mut on_progress,
                            &mut last_emit,
                            task_id,
                            "exporting",
                            written_total,
                            Some(total_rows_all),
                            format!("正在流式写出 Excel（已写 {written_total} 行）…"),
                            false,
                        );
                        Ok(())
                    })?;
                    Ok(())
                })?;
            }
            wb.save_to_path(&tmp_path)?;
            return Ok(());
        }

        // Single-sheet text formats (CSV / JSON / XML / YAML / SQL)
        let sheet = &sheets[0];
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        let mut w = BufWriter::with_capacity(256 * 1024, file);
        let mut written_total = 0u64;

        match format {
            ExportFormat::Csv => {
                write_csv_header(&mut w, &sheet.headers, options)?;
                let delim = options
                    .csv_delimiter
                    .as_deref()
                    .and_then(|s| s.chars().next())
                    .unwrap_or(',');
                let escape_formula = options.csv_escape_formula_prefix.unwrap_or(false);
                stream_sheet_rows(conn, sheet, value_mode, guard, |_, rows| {
                    for r in rows {
                        write_csv_row(&mut w, r, delim, escape_formula)?;
                    }
                    written_total += rows.len() as u64;
                    emit_progress(
                        &mut on_progress,
                        &mut last_emit,
                        task_id,
                        "exporting",
                        written_total,
                        Some(total_rows_all),
                        format!("正在导出 CSV（已写 {written_total} 行）…"),
                        false,
                    );
                    Ok(())
                })?;
            }
            ExportFormat::Json => {
                let pretty = options.json_pretty.unwrap_or(true);
                write_json_start(&mut w, pretty)?;
                stream_sheet_rows(conn, sheet, value_mode, guard, |offset, rows| {
                    for (i, r) in rows.iter().enumerate() {
                        write_json_row(
                            &mut w,
                            &sheet.headers,
                            r,
                            offset + i as u64,
                            pretty,
                            value_mode,
                        )?;
                    }
                    written_total += rows.len() as u64;
                    emit_progress(
                        &mut on_progress,
                        &mut last_emit,
                        task_id,
                        "exporting",
                        written_total,
                        Some(total_rows_all),
                        format!("正在导出 JSON（已写 {written_total} 行）…"),
                        false,
                    );
                    Ok(())
                })?;
                write_json_end(&mut w, written_total, pretty)?;
            }
            ExportFormat::Xml => {
                let root_tag = sanitize_xml_tag(
                    options.xml_root_name.as_deref().unwrap_or("Records"),
                    "Records",
                );
                let row_tag = sanitize_xml_tag(
                    options.xml_row_name.as_deref().unwrap_or("Record"),
                    "Record",
                );
                write_xml_start(&mut w, &root_tag)?;
                stream_sheet_rows(conn, sheet, value_mode, guard, |_, rows| {
                    for r in rows {
                        write_xml_row(&mut w, &row_tag, &sheet.headers, r)?;
                    }
                    written_total += rows.len() as u64;
                    emit_progress(
                        &mut on_progress,
                        &mut last_emit,
                        task_id,
                        "exporting",
                        written_total,
                        Some(total_rows_all),
                        format!("正在导出 XML（已写 {written_total} 行）…"),
                        false,
                    );
                    Ok(())
                })?;
                write_xml_end(&mut w, &root_tag)?;
            }
            ExportFormat::Yaml => {
                stream_sheet_rows(conn, sheet, value_mode, guard, |_, rows| {
                    for r in rows {
                        write_yaml_row(&mut w, &sheet.headers, r)?;
                    }
                    written_total += rows.len() as u64;
                    emit_progress(
                        &mut on_progress,
                        &mut last_emit,
                        task_id,
                        "exporting",
                        written_total,
                        Some(total_rows_all),
                        format!("正在导出 YAML（已写 {written_total} 行）…"),
                        false,
                    );
                    Ok(())
                })?;
                if written_total == 0 {
                    use std::io::Write;
                    w.write_all(b"[]\n")?;
                }
            }
            ExportFormat::Sql => {
                let tbl = options
                    .sql_table_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("exported_table");
                let include_ddl = options.sql_include_ddl.unwrap_or(true);
                let empty_as_null = options.sql_empty_text_as_null.unwrap_or(true);
                let batch_size = options.sql_batch_size.unwrap_or(500).clamp(1, 5000);
                if include_ddl {
                    write_sql_ddl(&mut w, tbl, &sheet.headers, &sheet.column_profiles)?;
                }
                stream_sheet_rows(conn, sheet, value_mode, guard, |_, rows| {
                    for chunk in rows.chunks(batch_size) {
                        write_sql_batch(
                            &mut w,
                            tbl,
                            &sheet.headers,
                            &sheet.column_profiles,
                            chunk,
                            empty_as_null,
                            value_mode,
                        )?;
                    }
                    written_total += rows.len() as u64;
                    emit_progress(
                        &mut on_progress,
                        &mut last_emit,
                        task_id,
                        "exporting",
                        written_total,
                        Some(total_rows_all),
                        format!("正在导出 SQL（已写 {written_total} 行）…"),
                        false,
                    );
                    Ok(())
                })?;
            }
            ExportFormat::Xlsx => unreachable!(),
        }

        use std::io::Write;
        w.flush()?;
        let inner = w
            .into_inner()
            .map_err(|e| AppError::io(format!("刷盘缓冲失败：{e}")))?;
        inner.sync_all()?;
        Ok(())
    })();

    if let Err(err) = export_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    // Re-verify final destination is not a symlink right before atomic rename
    if let Ok(meta) = fs::symlink_metadata(&final_path) {
        if meta.file_type().is_symlink() {
            let _ = fs::remove_file(&tmp_path);
            return Err(AppError::permission_denied(
                "检测到目标文件为符号链接，已取消落盘",
            ));
        }
    }

    let bytes_written = fs::metadata(&tmp_path).map(|m| m.len()).unwrap_or(0);
    fs::rename(&tmp_path, &final_path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        AppError::io(format!("原子重命名导出文件失败：{e}"))
    })?;

    Ok(ExportDatasetResult {
        saved_path: final_path.to_string_lossy().to_string(),
        bytes_written,
    })
}

/// Compute KPI metrics in DuckDB for report cards (`query_kpi_metrics` & PDF report compilation).
pub fn compute_kpi_metrics(
    conn: &Connection,
    items: &[ReportKpiItem],
    guard: &TaskGuard,
) -> AppResult<Vec<KpiMetricResult>> {
    let mut results = Vec::with_capacity(items.len());
    for item in items {
        guard.check_cancelled()?;
        let sheet = resolve_sheet(conn, &item.sheet_id, item.use_working_steps.unwrap_or(false))?;
        let Some(col_idx) = sheet.headers.iter().position(|h| h == &item.col) else {
            results.push(KpiMetricResult {
                id: item.id.clone(),
                value: None,
                display: "—".to_string(),
            });
            continue;
        };

        let parts = build_query_parts(&sheet, &[], &[], ValueMode::Raw, &[col_idx], &[])?;
        let eff_raw = parts.eff_raw(&sheet, col_idx);
        let eff_num = parts.eff_num(&sheet, col_idx);

        let agg_sql = match item.agg {
            crate::types::KpiAgg::Sum => format!("FSUM({eff_num})"),
            crate::types::KpiAgg::Avg => format!("AVG({eff_num})"),
            crate::types::KpiAgg::Max => format!("MAX({eff_num})"),
            crate::types::KpiAgg::Min => format!("MIN({eff_num})"),
            crate::types::KpiAgg::Count => {
                format!("CAST(COUNT(CASE WHEN {eff_raw} <> '' THEN 1 END) AS DOUBLE)")
            }
        };

        let sql = format!(
            "{}SELECT {agg_sql} {} {}",
            parts.cte, parts.from_joins, parts.where_clause
        );
        let val: Option<f64> = conn
            .query_row(&sql, duckdb::params_from_iter(parts.params.iter()), |r| {
                r.get(0)
            })
            .ok()
            .flatten()
            .filter(|v: &f64| v.is_finite());

        let formatted = match val {
            Some(v) => {
                let body = if v.fract().abs() < 1e-9 && v.abs() < 1e15 {
                    format_thousands_i64(v.round() as i64)
                } else {
                    format_thousands_f64(v)
                };
                format!(
                    "{}{}{}",
                    item.prefix.as_deref().unwrap_or(""),
                    body,
                    item.suffix.as_deref().unwrap_or("")
                )
            }
            None => "—".to_string(),
        };

        results.push(KpiMetricResult {
            id: item.id.clone(),
            value: val,
            display: formatted,
        });
    }
    Ok(results)
}

fn format_thousands_i64(n: i64) -> String {
    let neg = n < 0;
    let s = n.unsigned_abs().to_string();
    let grouped = insert_commas(&s);
    if neg {
        format!("-{grouped}")
    } else {
        grouped
    }
}

fn format_thousands_f64(n: f64) -> String {
    let neg = n < 0.0;
    let s = format!("{:.2}", n.abs());
    let (int_p, frac_p) = s.split_once('.').unwrap_or((&s, "00"));
    let grouped = insert_commas(int_p);
    if neg {
        format!("-{grouped}.{frac_p}")
    } else {
        format!("{grouped}.{frac_p}")
    }
}

fn insert_commas(digits: &str) -> String {
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    let rem = digits.len() % 3;
    if rem > 0 {
        out.push_str(&digits[..rem]);
        if digits.len() > rem {
            out.push(',');
        }
    }
    for (idx, chunk) in digits.as_bytes()[rem..].chunks(3).enumerate() {
        if idx > 0 {
            out.push(',');
        }
        if let Ok(part) = std::str::from_utf8(chunk) {
            out.push_str(part);
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub fn export_report_to_pdf<F>(
    conn: &Connection,
    spec: &ReportDocumentSpec,
    target_path: Option<&str>,
    print_preview: bool,
    tmp_dir: &Path,
    allowed_roots: &[PathBuf],
    task_id: &str,
    guard: &TaskGuard,
    mut on_progress: F,
) -> AppResult<ExportPdfResult>
where
    F: FnMut(TaskProgressPayload),
{
    let mut last_emit = Instant::now();
    emit_progress(
        &mut on_progress,
        &mut last_emit,
        task_id,
        "compiling_pdf",
        0,
        None,
        "正在拉取 KPI 与摘要表数据…".to_string(),
        true,
    );

    // 1. Collect KPI items across all kpiRow blocks
    let mut all_kpis: Vec<ReportKpiItem> = Vec::new();
    for blk in &spec.blocks {
        if let ReportBlock::KpiRow { items, .. } = blk {
            all_kpis.extend(items.iter().cloned());
        }
    }
    let kpi_list = compute_kpi_metrics(conn, &all_kpis, guard)?;
    let kpi_by_id: HashMap<String, KpiMetricResult> =
        kpi_list.into_iter().map(|r| (r.id.clone(), r)).collect();

    // 2. Fetch summaryTable rows from DuckDB (up to 500 rows per block)
    let mut tables_by_block_id = HashMap::new();
    for blk in &spec.blocks {
        guard.check_cancelled()?;
        if let ReportBlock::SummaryTable {
            id,
            sheet_id,
            use_working_steps,
            cols,
            max_rows,
            value_mode,
            ..
        } = blk
        {
            let sheet = resolve_sheet(conn, sheet_id, use_working_steps.unwrap_or(false))?;
            let col_indices: Vec<usize> = if cols.is_empty() {
                (0..sheet.headers.len().min(8)).collect()
            } else {
                cols.iter()
                    .filter_map(|c| sheet.headers.iter().position(|h| h == c))
                    .collect()
            };
            if col_indices.is_empty() {
                continue;
            }
            let headers: Vec<String> = col_indices
                .iter()
                .map(|&i| sheet.headers[i].clone())
                .collect();
            let is_num_col: Vec<bool> = col_indices
                .iter()
                .map(|&i| sheet.column_profiles.get(i) == Some(&ColumnProfile::Number))
                .collect();

            let limit = (*max_rows).clamp(1, 500);
            let page = crate::engine::query_builder::query_page(
                conn,
                &sheet,
                0,
                limit as u64,
                &[],
                &[],
                *value_mode,
            )?;

            let mut out_rows = Vec::with_capacity(page.rows.len());
            for pr in page.rows {
                let row: Vec<String> = col_indices
                    .iter()
                    .map(|&ci| {
                        if *value_mode == ValueMode::Excel {
                            if let Some(d) = pr.display.as_ref().and_then(|m| m.get(&ci)) {
                                return d.clone();
                            }
                        }
                        pr.cells.get(ci).cloned().unwrap_or_default()
                    })
                    .collect();
                out_rows.push(row);
            }
            tables_by_block_id.insert(id.clone(), (headers, out_rows, is_num_col));
        }
    }

    emit_progress(
        &mut on_progress,
        &mut last_emit,
        task_id,
        "compiling_pdf",
        1,
        None,
        "正在沙箱编译原生矢量 PDF…".to_string(),
        true,
    );

    let compiled_data = CompiledReportData {
        kpi_by_id,
        tables_by_block_id,
    };
    let (pdf_bytes, page_count) = compile_report_to_pdf_bytes(spec, &compiled_data)?;
    guard.check_cancelled()?;

    if print_preview {
        fs::create_dir_all(tmp_dir)?;
        let tmp_pdf = tmp_dir.join(format!("print_{}.pdf", crate::security::new_hex_id()));
        fs::write(&tmp_pdf, &pdf_bytes)?;
        open_native_pdf_print_preview(&tmp_pdf)?;
        return Ok(ExportPdfResult {
            saved_path: tmp_pdf.to_string_lossy().to_string(),
            page_count,
        });
    }

    let raw_target = target_path.ok_or_else(|| AppError::invalid_input("缺少 PDF 导出目标路径"))?;
    let validated = validate_export_target(raw_target, Some("pdf"), allowed_roots)?;
    let (saved, _) = atomic_write_to_unique_path(&validated, |f| {
        std::io::Write::write_all(f, &pdf_bytes)?;
        Ok(())
    })?;

    Ok(ExportPdfResult {
        saved_path: saved.to_string_lossy().to_string(),
        page_count,
    })
}
