use std::collections::HashMap;
use std::time::Instant;

use duckdb::Connection;
use duckdb::types::Value as DuckValue;

use crate::engine::pool::{DbPool, TempTableGuard};
use crate::engine::schema::{
    MAX_CELL_BYTES, MAX_COLUMNS, MAX_ROWS, count_active_edits, count_sheet_steps,
    create_data_table_sql, create_meta_table_sql, sheet_meta_table, sheet_raw_table,
};
use crate::error::{AppError, AppResult};
use crate::ops::numeric_date::{parse_date_cell, parse_numeric_cell};
use crate::security::new_hex_id;
use crate::tasks::TaskGuard;
use crate::types::{
    ColumnProfile, CompanionFlags, DatasetMeta, PivotColDescriptor, SheetMeta, TaskProgressPayload,
    WorkspaceSnapshot,
};

#[derive(Debug, Clone)]
pub struct NormalizedSheet {
    pub name: String,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// Sparse `(row_idx, col_idx, display_text)` where `display_text != raw`.
    pub display: Vec<(usize, usize, String)>,
    /// Sparse `(row_idx, col_idx, formula_text)` without leading `=`.
    pub formulas: Vec<(usize, usize, String)>,
}

/// Uniformly sample up to 500 non-empty cells per column to determine `ColumnProfile` (>=80%)
/// and companion column creation flags (>=60%) per SDD §2.3.
pub fn profile_columns(
    col_count: usize,
    rows: &[Vec<String>],
) -> (Vec<ColumnProfile>, Vec<CompanionFlags>) {
    let mut profiles = vec![ColumnProfile::Text; col_count];
    let mut flags = vec![CompanionFlags::default(); col_count];
    if rows.is_empty() || col_count == 0 {
        return (profiles, flags);
    }

    let step = (rows.len() / 500).max(1);
    for col in 0..col_count {
        let mut filled = 0usize;
        let mut num_ok = 0usize;
        let mut date_ok = 0usize;

        let mut idx = 0usize;
        while idx < rows.len() && filled < 500 {
            if let Some(val) = rows[idx].get(col)
                && !val.trim().is_empty()
            {
                filled += 1;
                if parse_numeric_cell(val).is_some() {
                    num_ok += 1;
                } else if parse_date_cell(val).is_some() {
                    date_ok += 1;
                }
            }
            idx += step;
        }
        // If sparse column had few non-empty hits with stride > 1, scan linearly up to 500 non-empty.
        if step > 1 && filled < 50 {
            filled = 0;
            num_ok = 0;
            date_ok = 0;
            for row in rows {
                if let Some(val) = row.get(col)
                    && !val.trim().is_empty()
                {
                    filled += 1;
                    if parse_numeric_cell(val).is_some() {
                        num_ok += 1;
                    } else if parse_date_cell(val).is_some() {
                        date_ok += 1;
                    }
                    if filled >= 500 {
                        break;
                    }
                }
            }
        }

        if filled > 0 {
            let num_ratio = num_ok as f64 / filled as f64;
            let date_ratio = date_ok as f64 / filled as f64;
            if num_ratio >= 0.80 {
                profiles[col] = ColumnProfile::Number;
            } else if date_ratio >= 0.80 {
                profiles[col] = ColumnProfile::Date;
            }
            flags[col] = CompanionFlags {
                has_num: num_ratio >= 0.60,
                has_date: date_ratio >= 0.60,
            };
        }
    }
    (profiles, flags)
}

/// Profile columns directly from an existing DuckDB table (used after step materialization).
pub fn profile_duckdb_table(
    conn: &Connection,
    table_name: &str,
    col_count: usize,
) -> AppResult<(Vec<ColumnProfile>, Vec<CompanionFlags>)> {
    let total: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM {table_name}"), [], |r| {
        r.get(0)
    })?;
    if total <= 0 || col_count == 0 {
        return Ok((
            vec![ColumnProfile::Text; col_count],
            vec![CompanionFlags::default(); col_count],
        ));
    }
    let stride = (total / 500).max(1);
    let select_cols: Vec<String> = (0..col_count).map(|i| format!("c_{i}")).collect();
    let sql = format!(
        "SELECT {} FROM {table_name} WHERE (__row_id % {stride}) = 0 LIMIT 600",
        select_cols.join(", ")
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut sample_rows: Vec<Vec<String>> = Vec::with_capacity(500);
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let mut vals = Vec::with_capacity(col_count);
        for i in 0..col_count {
            vals.push(row.get::<_, String>(i).unwrap_or_default());
        }
        sample_rows.push(vals);
    }
    Ok(profile_columns(col_count, &sample_rows))
}

#[allow(clippy::too_many_arguments)]
pub fn emit_progress<F>(
    callback: &mut F,
    last_emit: &mut Instant,
    task_id: &str,
    phase: &str,
    processed_rows: u64,
    total_rows: Option<u64>,
    message: String,
    force: bool,
) where
    F: FnMut(TaskProgressPayload),
{
    if !force && last_emit.elapsed().as_millis() < 80 {
        return;
    }
    *last_emit = Instant::now();
    let percent = total_rows.and_then(|t| {
        if t > 0 {
            Some(((processed_rows as f64 / t as f64) * 100.0).min(100.0))
        } else {
            None
        }
    });
    callback(TaskProgressPayload {
        task_id: task_id.to_string(),
        phase: phase.to_string(),
        processed_rows,
        total_rows,
        percent,
        message,
    });
}

/// Ingest a vector of normalized sheets into DuckDB inside an ACID transaction using `Appender`
/// in 10,000-row batches with cancellation checks and throttled progress notifications.
#[allow(clippy::too_many_arguments)]
pub fn ingest_normalized_sheets<F>(
    conn: &Connection,
    file_name: &str,
    file_type: &str,
    source_path_hash: &str,
    import_notes: &[String],
    sheets: Vec<NormalizedSheet>,
    task_id: &str,
    guard: &TaskGuard,
    mut on_progress: F,
) -> AppResult<DatasetMeta>
where
    F: FnMut(TaskProgressPayload),
{
    if sheets.is_empty() {
        return Err(AppError::invalid_input("文件内容为空，未检测到有效数据行"));
    }

    // Validate sheet limits before touching DB
    let total_rows_all: u64 = sheets.iter().map(|s| s.rows.len() as u64).sum();
    for s in &sheets {
        if s.headers.is_empty() {
            return Err(AppError::invalid_input("未检测到有效列标题"));
        }
        if s.headers.len() > MAX_COLUMNS {
            return Err(AppError::invalid_input(format!(
                "工作表「{}」列数（{}）超过 {MAX_COLUMNS} 列上限",
                s.name,
                s.headers.len()
            )));
        }
        if s.rows.len() as u64 > MAX_ROWS {
            return Err(AppError::invalid_input(format!(
                "工作表「{}」行数（{}）超过 {MAX_ROWS} 行上限",
                s.name,
                s.rows.len()
            )));
        }
    }

    let dataset_id = new_hex_id();
    let created_at = chrono::Utc::now().timestamp_millis();
    let mut created_tables: Vec<String> = Vec::new();
    let mut sheet_metas: Vec<SheetMeta> = Vec::with_capacity(sheets.len());
    let mut last_emit = Instant::now();
    let mut processed_total: u64 = 0;

    emit_progress(
        &mut on_progress,
        &mut last_emit,
        task_id,
        "ingesting",
        0,
        Some(total_rows_all),
        format!("正在写入工作区（共 {total_rows_all} 行）…"),
        true,
    );

    let result: AppResult<()> = (|| {
        conn.execute_batch("BEGIN TRANSACTION;")?;

        let notes_json = serde_json::to_string(import_notes)
            .map_err(|e| AppError::db(format!("序列化导入说明失败：{e}")))?;
        conn.execute(
            "INSERT INTO datasets (dataset_id, file_name, file_type, source_path_hash, import_notes, created_at) VALUES (?, ?, ?, ?, ?, ?)",
            duckdb::params![dataset_id, file_name, file_type, source_path_hash, notes_json, created_at],
        )?;

        for (ordinal, sheet) in sheets.into_iter().enumerate() {
            guard.check_cancelled()?;
            let sheet_id = new_hex_id();
            let raw_tbl = sheet_raw_table(&sheet_id)?;
            let col_count = sheet.headers.len();
            let (profiles, flags) = profile_columns(col_count, &sheet.rows);

            let ddl = create_data_table_sql(&raw_tbl, &flags, false)?;
            conn.execute_batch(&ddl)?;
            created_tables.push(raw_tbl.clone());

            let has_display = !sheet.display.is_empty();
            let has_formulas = !sheet.formulas.is_empty();
            let row_count = sheet.rows.len() as u64;

            // Write raw rows with DuckDB Appender
            {
                let mut appender = conn.appender(&raw_tbl)?;
                let col_slot_count = 1 + flags
                    .iter()
                    .map(|f| 1 + usize::from(f.has_num) + usize::from(f.has_date))
                    .sum::<usize>();
                let mut row_vals: Vec<DuckValue> = Vec::with_capacity(col_slot_count);

                let sheet_name = sheet.name.clone();
                for (r_idx, row) in sheet.rows.into_iter().enumerate() {
                    if r_idx.is_multiple_of(10_000) {
                        guard.check_cancelled()?;
                        if r_idx > 0 {
                            emit_progress(
                                &mut on_progress,
                                &mut last_emit,
                                task_id,
                                "ingesting",
                                processed_total,
                                Some(total_rows_all),
                                format!(
                                    "正在入库「{sheet_name}」（{processed_total} / {total_rows_all} 行）…"
                                ),
                                false,
                            );
                        }
                    }

                    row_vals.clear();
                    row_vals.push(DuckValue::BigInt(r_idx as i64));
                    let mut row_iter = row.into_iter();
                    for (c_idx, flag) in flags.iter().enumerate().take(col_count) {
                        let cell_str = row_iter.next().unwrap_or_default();
                        if cell_str.len() > MAX_CELL_BYTES {
                            return Err(AppError::invalid_input(format!(
                                "第 {} 行第 {} 列单元格文本超过 1 MB 单格上限",
                                r_idx + 1,
                                c_idx + 1
                            )));
                        }
                        let num_val = if flag.has_num {
                            parse_numeric_cell(&cell_str)
                        } else {
                            None
                        };
                        let date_val = if flag.has_date {
                            parse_date_cell(&cell_str)
                        } else {
                            None
                        };
                        row_vals.push(DuckValue::Text(cell_str));
                        if flag.has_num {
                            match num_val {
                                Some(n) => row_vals.push(DuckValue::Double(n)),
                                None => row_vals.push(DuckValue::Null),
                            }
                        }
                        if flag.has_date {
                            match date_val {
                                Some(ms) => row_vals.push(DuckValue::BigInt(ms)),
                                None => row_vals.push(DuckValue::Null),
                            }
                        }
                    }
                    appender.append_row(duckdb::appender_params_from_iter(row_vals.iter()))?;
                    processed_total += 1;
                }
                appender.flush()?;
            }

            // Write sparse channel 2 (`m_<sheet_id>`) only when needed
            if has_display || has_formulas {
                let meta_tbl = sheet_meta_table(&sheet_id)?;
                let meta_ddl = create_meta_table_sql(&meta_tbl)?;
                conn.execute_batch(&meta_ddl)?;
                created_tables.push(meta_tbl.clone());

                let mut merged: HashMap<(usize, usize), (Option<String>, Option<String>)> =
                    HashMap::with_capacity(sheet.display.len() + sheet.formulas.len());
                for (r, c, d) in sheet.display {
                    merged.entry((r, c)).or_insert((None, None)).0 = Some(d);
                }
                for (r, c, f) in sheet.formulas {
                    merged.entry((r, c)).or_insert((None, None)).1 = Some(f);
                }
                type MetaCellEntry = ((usize, usize), (Option<String>, Option<String>));
                let mut entries: Vec<MetaCellEntry> = merged.into_iter().collect();
                entries.sort_unstable_by_key(|((r, c), _)| (*r, *c));

                let mut appender = conn.appender(&meta_tbl)?;
                for ((r, c), (disp, form)) in entries {
                    appender.append_row(duckdb::params![r as i64, c as i32, disp, form])?;
                }
                appender.flush()?;
            }

            let headers_json = serde_json::to_string(&sheet.headers)
                .map_err(|e| AppError::db(format!("序列化列名失败：{e}")))?;
            let profiles_json = serde_json::to_string(&profiles)
                .map_err(|e| AppError::db(format!("序列化列画像失败：{e}")))?;
            let flags_json = serde_json::to_string(&flags)
                .map_err(|e| AppError::db(format!("序列化伴生列标记失败：{e}")))?;

            conn.execute(
                "INSERT INTO sheets (sheet_id, dataset_id, name, ordinal, headers, column_profiles, companion_flags, pivot_col_meta, row_count, has_display, has_formulas) VALUES (?, ?, ?, ?, ?, ?, ?, NULL, ?, ?, ?)",
                duckdb::params![
                    sheet_id,
                    dataset_id,
                    sheet.name,
                    ordinal as i32,
                    headers_json,
                    profiles_json,
                    flags_json,
                    row_count as i64,
                    has_display,
                    has_formulas
                ],
            )?;

            sheet_metas.push(SheetMeta {
                sheet_id,
                name: sheet.name,
                headers: sheet.headers,
                row_count,
                column_profiles: profiles,
                has_display,
                has_formulas,
                edit_count: 0,
                step_count: 0,
                pivot_cols: None,
            });
        }

        conn.execute_batch("COMMIT;")?;
        Ok(())
    })();

    if let Err(err) = result {
        let _ = conn.execute_batch("ROLLBACK;");
        let tbl_guard = TempTableGuard::new(conn, created_tables);
        drop(tbl_guard);
        return Err(err);
    }

    emit_progress(
        &mut on_progress,
        &mut last_emit,
        task_id,
        "ingesting",
        processed_total,
        Some(total_rows_all),
        format!("导入完成（共 {processed_total} 行）"),
        true,
    );

    Ok(DatasetMeta {
        dataset_id,
        file_name: file_name.to_string(),
        file_type: file_type.to_string(),
        sheets: sheet_metas,
        import_notes: import_notes.to_vec(),
    })
}

/// Load full workspace metadata snapshot (used by `workspace_init` and after mutations).
pub fn load_workspace_snapshot(pool: &DbPool, conn: &Connection) -> AppResult<WorkspaceSnapshot> {
    let (active_ds, active_sh, last_export_dir): (i32, i32, Option<String>) = conn.query_row(
        "SELECT active_dataset_index, active_sheet_index, last_export_dir FROM workspace_meta LIMIT 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;

    let mut ds_stmt = conn.prepare(
        "SELECT dataset_id, file_name, file_type, CAST(import_notes AS VARCHAR) FROM datasets ORDER BY created_at ASC, dataset_id ASC",
    )?;
    let ds_rows: Vec<(String, String, String, String)> = ds_stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .filter_map(Result::ok)
        .collect();

    let mut datasets = Vec::with_capacity(ds_rows.len());
    for (dataset_id, file_name, file_type, notes_json) in ds_rows {
        let import_notes: Vec<String> = serde_json::from_str(&notes_json).unwrap_or_default();
        let mut sh_stmt = conn.prepare(
            "SELECT sheet_id, name, CAST(headers AS VARCHAR), CAST(column_profiles AS VARCHAR), CAST(pivot_col_meta AS VARCHAR), row_count, has_display, has_formulas FROM sheets WHERE dataset_id = ? ORDER BY ordinal ASC",
        )?;
        type SheetDbRow = (
            String,
            String,
            String,
            String,
            Option<String>,
            i64,
            bool,
            bool,
        );
        let sh_rows: Vec<SheetDbRow> = sh_stmt
            .query_map([&dataset_id], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            })?
            .filter_map(Result::ok)
            .collect();

        let mut sheets = Vec::with_capacity(sh_rows.len());
        for (sheet_id, name, h_json, p_json, pivot_json, row_count, has_display, has_formulas) in
            sh_rows
        {
            let headers: Vec<String> = serde_json::from_str(&h_json).unwrap_or_default();
            let column_profiles: Vec<ColumnProfile> =
                serde_json::from_str(&p_json).unwrap_or_default();
            let pivot_cols: Option<Vec<PivotColDescriptor>> = pivot_json
                .as_deref()
                .filter(|s| *s != "null")
                .and_then(|s| serde_json::from_str(s).ok());
            let edit_count = count_active_edits(conn, &sheet_id).unwrap_or(0);
            let step_count = count_sheet_steps(conn, &sheet_id).unwrap_or(0);
            sheets.push(SheetMeta {
                sheet_id,
                name,
                headers,
                row_count: row_count.max(0) as u64,
                column_profiles,
                has_display,
                has_formulas,
                edit_count,
                step_count,
                pivot_cols,
            });
        }

        datasets.push(DatasetMeta {
            dataset_id,
            file_name,
            file_type,
            sheets,
            import_notes,
        });
    }

    let clamped_ds = if datasets.is_empty() {
        0
    } else {
        (active_ds.max(0) as usize).min(datasets.len() - 1)
    };
    let clamped_sh = if let Some(ds) = datasets.get(clamped_ds) {
        if ds.sheets.is_empty() {
            0
        } else {
            (active_sh.max(0) as usize).min(ds.sheets.len() - 1)
        }
    } else {
        0
    };

    Ok(WorkspaceSnapshot {
        datasets,
        active_dataset_index: clamped_ds,
        active_sheet_index: clamped_sh,
        last_export_dir,
        workspace_bytes: pool.workspace_bytes(),
        recovered_from_corruption: pool.recovered_from_corruption(),
    })
}
