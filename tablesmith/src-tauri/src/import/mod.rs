pub mod bounded_io;
pub mod delimited;
pub mod detector;
pub mod excel;
pub mod json_stream;
pub mod normalize;
pub mod numfmt;
#[cfg(test)]
mod parity_tests;
pub mod xml_xsd;
pub mod yaml_safe;

use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::time::Instant;

use duckdb::Connection;

use crate::engine::ingest::{NormalizedSheet, emit_progress, ingest_normalized_sheets};
use crate::engine::pool::{DbPool, SheetFormulaCoordMap};
use crate::error::{AppError, AppResult};
use crate::import::bounded_io::{
    MAX_CLIPBOARD_BYTES, check_ole2_encryption, open_shared_readonly, preflight_zip_file,
    validate_import_file,
};
use crate::import::delimited::{parse_delimited_workbook, stream_large_delimited_to_db};
use crate::import::detector::{
    decode_text_bytes, is_ole_magic, is_spreadsheet_ext, is_zip_magic, looks_like_html_table,
    looks_like_spreadsheetml, validate_extension,
};
use crate::import::excel::{
    ExcelReadOutcome, parse_html_table_workbook, parse_spreadsheetml_workbook, read_binary_workbook,
};
use crate::import::json_stream::parse_json_or_jsonl;
use crate::import::normalize::{normalize_workbook, normalize_workbook_detailed};
use crate::import::xml_xsd::{parse_xml_sheets, parse_xsd_sheets};
use crate::import::yaml_safe::parse_yaml_safe;
use crate::security::sha256_hex;
use crate::tasks::TaskGuard;
use crate::types::{ClipboardImportResult, DatasetMeta, ImportOutcomePayload, TaskProgressPayload};

const STREAM_CSV_THRESHOLD_BYTES: u64 = 2 * 1024 * 1024; // >= 2 MB CSV/TSV/TXT uses zero-copy streaming path

#[derive(Debug)]
pub struct ParsedFileResult {
    pub file_name: String,
    pub file_type: String,
    pub sheets: Vec<NormalizedSheet>,
    pub notices: Vec<String>,
    pub formulas_pending: bool,
    pub formula_coord_maps: Vec<SheetFormulaCoordMap>,
}

fn build_coord_maps_and_sheets(
    detailed: Vec<crate::import::normalize::DetailedNormalizedTable>,
) -> (Vec<NormalizedSheet>, Vec<SheetFormulaCoordMap>) {
    let mut sheets = Vec::with_capacity(detailed.len());
    let mut maps = Vec::with_capacity(detailed.len());
    for tbl in detailed {
        let mut row_map = HashMap::with_capacity(tbl.source_rows.len());
        for (out_r, &src_r) in tbl.source_rows.iter().enumerate() {
            row_map.insert(tbl.origin[0].saturating_add(src_r as u32), out_r as i64);
        }
        let mut col_map = HashMap::with_capacity(tbl.source_cols.len());
        for (out_c, &src_c) in tbl.source_cols.iter().enumerate() {
            col_map.insert(tbl.origin[1].saturating_add(src_c as u32), out_c as i32);
        }
        sheets.push(tbl.sheet);
        maps.push(SheetFormulaCoordMap { row_map, col_map });
    }
    (sheets, maps)
}

/// Pure file parsing entry point (used both by production import and unit/corpus tests).
pub fn parse_file_to_sheets(path: &Path) -> AppResult<Result<ParsedFileResult, String>> {
    let path_str = path.to_string_lossy();
    let ext = validate_extension(&path_str)?;
    let _len = validate_import_file(path)?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unnamed")
        .to_string();

    // Peek magic bytes using shared read-only handle
    let mut head = [0u8; 16];
    let head_len = {
        let mut f = open_shared_readonly(path)?;
        f.read(&mut head)?
    };
    let head_slice = &head[..head_len];

    if is_spreadsheet_ext(&ext) {
        if is_ole_magic(head_slice) {
            check_ole2_encryption(path, &ext)?;
            match read_binary_workbook(path)? {
                ExcelReadOutcome::Parsed(wb) => {
                    let formulas_pending = wb.formulas_pending == Some(true);
                    let (detailed, notices) = normalize_workbook_detailed(&wb, true)?;
                    let (sheets, formula_coord_maps) = if formulas_pending {
                        build_coord_maps_and_sheets(detailed)
                    } else {
                        (detailed.into_iter().map(|t| t.sheet).collect(), Vec::new())
                    };
                    return Ok(Ok(ParsedFileResult {
                        file_name,
                        file_type: ext,
                        sheets,
                        notices,
                        formulas_pending,
                        formula_coord_maps,
                    }));
                }
                ExcelReadOutcome::NeedsFallback(reason) => return Ok(Err(reason)),
            }
        }
        if is_zip_magic(head_slice) {
            // Mandatory ZIP bomb + encryption preflight BEFORE calamine or fallback Worker!
            preflight_zip_file(path)?;
            if ext == "ods" {
                // Try calamine first; fall back to isolated SheetJS Worker if calamine can't read non-standard ODS
                match read_binary_workbook(path)? {
                    ExcelReadOutcome::Parsed(wb) if !wb.sheets.is_empty() => {
                        let (sheets, notices) = normalize_workbook(&wb, true)?;
                        return Ok(Ok(ParsedFileResult {
                            file_name,
                            file_type: ext,
                            sheets,
                            notices,
                            formulas_pending: false,
                            formula_coord_maps: Vec::new(),
                        }));
                    }
                    ExcelReadOutcome::Parsed(_) => {
                        return Ok(Err("ODS 工作表为空，转交兜底解析".to_string()));
                    }
                    ExcelReadOutcome::NeedsFallback(reason) => return Ok(Err(reason)),
                }
            }
            match read_binary_workbook(path)? {
                ExcelReadOutcome::Parsed(wb) => {
                    let formulas_pending = wb.formulas_pending == Some(true);
                    let (detailed, notices) = normalize_workbook_detailed(&wb, true)?;
                    let (sheets, formula_coord_maps) = if formulas_pending {
                        build_coord_maps_and_sheets(detailed)
                    } else {
                        (detailed.into_iter().map(|t| t.sheet).collect(), Vec::new())
                    };
                    return Ok(Ok(ParsedFileResult {
                        file_name,
                        file_type: ext,
                        sheets,
                        notices,
                        formulas_pending,
                        formula_coord_maps,
                    }));
                }
                ExcelReadOutcome::NeedsFallback(reason) => return Ok(Err(reason)),
            }
        }
        // Spreadsheet extension whose actual content is HTML table / SpreadsheetML / CSV text
        let mut bytes = Vec::new();
        open_shared_readonly(path)?.read_to_end(&mut bytes)?;
        let (text, enc) = decode_text_bytes(&bytes);
        return Ok(Ok(parse_decoded_text(&file_name, &ext, &text, &enc)?));
    }

    // Text-based format
    let mut bytes = Vec::new();
    open_shared_readonly(path)?.read_to_end(&mut bytes)?;
    let (text, enc) = decode_text_bytes(&bytes);
    Ok(Ok(parse_decoded_text(&file_name, &ext, &text, &enc)?))
}

pub fn parse_decoded_text(
    file_name: &str,
    ext: &str,
    text: &str,
    encoding: &str,
) -> AppResult<ParsedFileResult> {
    let mut notices = Vec::new();
    if encoding != "utf-8" {
        notices.push(format!(
            "已按 {} 编码读取文件",
            encoding.to_ascii_uppercase()
        ));
    }
    let body = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    if body.trim().is_empty() {
        return Err(AppError::invalid_input("文件内容为空，未检测到有效数据行"));
    }

    if is_spreadsheet_ext(ext) {
        if looks_like_html_table(body) {
            notices.push("该文件实际是网页 HTML 表格格式，已按纯文本保真读取".to_string());
            let wb = parse_html_table_workbook(body, "Sheet1")?;
            let (sheets, wb_notices) = normalize_workbook(&wb, false)?;
            notices.extend(wb_notices);
            return Ok(ParsedFileResult {
                file_name: file_name.to_string(),
                file_type: ext.to_string(),
                sheets,
                notices,
                formulas_pending: false,
                formula_coord_maps: Vec::new(),
            });
        }
        if looks_like_spreadsheetml(body) {
            notices.push("该文件实际是 Excel 2003 XML 表格格式，已按表格读取".to_string());
            let wb = parse_spreadsheetml_workbook(body)?;
            let (sheets, wb_notices) = normalize_workbook(&wb, true)?;
            notices.extend(wb_notices);
            return Ok(ParsedFileResult {
                file_name: file_name.to_string(),
                file_type: ext.to_string(),
                sheets,
                notices,
                formulas_pending: false,
                formula_coord_maps: Vec::new(),
            });
        }
        notices.push("该文件实际是纯文本内容，已按分隔符文本读取".to_string());
        let wb = parse_delimited_workbook(body, "Sheet1", None)?;
        let (sheets, wb_notices) = normalize_workbook(&wb, false)?;
        notices.extend(wb_notices);
        return Ok(ParsedFileResult {
            file_name: file_name.to_string(),
            file_type: ext.to_string(),
            sheets,
            notices,
            formulas_pending: false,
            formula_coord_maps: Vec::new(),
        });
    }

    match ext {
        "json" => {
            let sheets = parse_json_or_jsonl(body, "Sheet1", false)?;
            Ok(ParsedFileResult {
                file_name: file_name.to_string(),
                file_type: ext.to_string(),
                sheets,
                notices,
                formulas_pending: false,
                formula_coord_maps: Vec::new(),
            })
        }
        "jsonl" | "ndjson" => {
            let sheets = parse_json_or_jsonl(body, "Sheet1", true)?;
            Ok(ParsedFileResult {
                file_name: file_name.to_string(),
                file_type: ext.to_string(),
                sheets,
                notices,
                formulas_pending: false,
                formula_coord_maps: Vec::new(),
            })
        }
        "yaml" | "yml" => {
            let sheets = parse_yaml_safe(body, "Sheet1")?;
            Ok(ParsedFileResult {
                file_name: file_name.to_string(),
                file_type: ext.to_string(),
                sheets,
                notices,
                formulas_pending: false,
                formula_coord_maps: Vec::new(),
            })
        }
        "xsd" => {
            let sheets = parse_xsd_sheets(body)?;
            Ok(ParsedFileResult {
                file_name: file_name.to_string(),
                file_type: ext.to_string(),
                sheets,
                notices,
                formulas_pending: false,
                formula_coord_maps: Vec::new(),
            })
        }
        "xml" => {
            if looks_like_spreadsheetml(body) {
                let wb = parse_spreadsheetml_workbook(body)?;
                let (sheets, wb_notices) = normalize_workbook(&wb, true)?;
                notices.extend(wb_notices);
                return Ok(ParsedFileResult {
                    file_name: file_name.to_string(),
                    file_type: ext.to_string(),
                    sheets,
                    notices,
                    formulas_pending: false,
                    formula_coord_maps: Vec::new(),
                });
            }
            let sheets = parse_xml_sheets(body)?;
            Ok(ParsedFileResult {
                file_name: file_name.to_string(),
                file_type: ext.to_string(),
                sheets,
                notices,
                formulas_pending: false,
                formula_coord_maps: Vec::new(),
            })
        }
        "tsv" => {
            let wb = parse_delimited_workbook(body, "Sheet1", Some(b'\t'))?;
            let (sheets, wb_notices) = normalize_workbook(&wb, false)?;
            notices.extend(wb_notices);
            Ok(ParsedFileResult {
                file_name: file_name.to_string(),
                file_type: ext.to_string(),
                sheets,
                notices,
                formulas_pending: false,
                formula_coord_maps: Vec::new(),
            })
        }
        _ => {
            let wb = parse_delimited_workbook(body, "Sheet1", None)?;
            let (sheets, wb_notices) = normalize_workbook(&wb, false)?;
            notices.extend(wb_notices);
            Ok(ParsedFileResult {
                file_name: file_name.to_string(),
                file_type: ext.to_string(),
                sheets,
                notices,
                formulas_pending: false,
                formula_coord_maps: Vec::new(),
            })
        }
    }
}

/// Full end-to-end import into DuckDB workspace with streaming fast-path for large CSV/TSV/TXT.
pub fn import_file_into_db<F>(
    pool: &DbPool,
    path: &Path,
    task_id: &str,
    guard: &TaskGuard,
    mut on_progress: F,
) -> AppResult<ImportOutcomePayload>
where
    F: FnMut(TaskProgressPayload),
{
    let path_str = path.to_string_lossy();
    let ext = validate_extension(&path_str)?;
    let file_len = validate_import_file(path)?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unnamed")
        .to_string();
    let source_hash = sha256_hex(&path_str);

    let mut last_emit = Instant::now();
    emit_progress(
        &mut on_progress,
        &mut last_emit,
        task_id,
        "reading",
        0,
        None,
        format!("正在读取「{file_name}」…"),
        true,
    );

    // High-throughput streaming path for large CSV / TSV / TXT files (>= 2 MB)
    if matches!(ext.as_str(), "csv" | "tsv" | "txt") && file_len >= STREAM_CSV_THRESHOLD_BYTES {
        let mut bytes = Vec::with_capacity(file_len as usize);
        open_shared_readonly(path)?.read_to_end(&mut bytes)?;
        guard.check_cancelled()?;
        let (text, enc) = decode_text_bytes(&bytes);
        drop(bytes);
        let mut extra_notices = Vec::new();
        if enc != "utf-8" {
            extra_notices.push(format!("已按 {} 编码读取文件", enc.to_ascii_uppercase()));
        }
        let body = text.strip_prefix('\u{FEFF}').unwrap_or(&text);
        let explicit = if ext == "tsv" { Some(b'\t') } else { None };
        let conn = pool.write_lock()?;
        guard.attach_interrupt(conn.interrupt_handle());
        let dataset = stream_large_delimited_to_db(
            &conn,
            body,
            &file_name,
            &ext,
            &source_hash,
            explicit,
            &extra_notices,
            task_id,
            guard,
            &mut on_progress,
        )?;
        return Ok(ImportOutcomePayload::Imported {
            dataset,
            workspace_bytes: pool.workspace_bytes(),
        });
    }

    match parse_file_to_sheets(path)? {
        Err(reason) => Ok(ImportOutcomePayload::NeedsFallback {
            file_name,
            file_type: ext,
            reason,
        }),
        Ok(parsed) => {
            guard.check_cancelled()?;
            let conn = pool.write_lock()?;
            guard.attach_interrupt(conn.interrupt_handle());
            let dataset = ingest_normalized_sheets(
                &conn,
                &parsed.file_name,
                &parsed.file_type,
                &source_hash,
                &parsed.notices,
                parsed.sheets,
                task_id,
                guard,
                &mut on_progress,
            )?;
            let workspace_bytes = pool.workspace_bytes();
            if parsed.formulas_pending {
                if !parsed.formula_coord_maps.is_empty() {
                    pool.store_pending_formula_maps(
                        dataset.dataset_id.clone(),
                        parsed.formula_coord_maps,
                    );
                }
                Ok(ImportOutcomePayload::NeedsFormulaBytes {
                    dataset,
                    workspace_bytes,
                })
            } else {
                Ok(ImportOutcomePayload::Imported {
                    dataset,
                    workspace_bytes,
                })
            }
        }
    }
}

/// Import clipboard text or HTML table into workspace (SRS §5.1.1 #3 & §5.1.5).
pub fn import_clipboard_into_db<F>(
    pool: &DbPool,
    text: &str,
    html: Option<&str>,
    task_id: &str,
    guard: &TaskGuard,
    mut on_progress: F,
) -> AppResult<ClipboardImportResult>
where
    F: FnMut(TaskProgressPayload),
{
    let total_len = text.len().saturating_add(html.map_or(0, str::len));
    if total_len > MAX_CLIPBOARD_BYTES {
        return Err(AppError::file_too_large(
            "剪贴板内容超过 20 MB 上限，请先保存为本地文件后通过文件导入",
        ));
    }
    if text.trim().is_empty() && html.is_none_or(|h| h.trim().is_empty()) {
        return Err(AppError::invalid_input(
            "剪贴板为空，请先在 Excel 或网页中复制表格内容",
        ));
    }

    let now = chrono::Local::now();
    let file_name = format!("剪贴板数据_{}", now.format("%Y%m%d_%H%M%S"));
    let (sheets, notices) = if let Some(h) = html.filter(|h| looks_like_html_table(h)) {
        match parse_html_table_workbook(h, "Sheet1") {
            Ok(wb) => normalize_workbook(&wb, false)?,
            Err(_) => {
                let delim = if text.contains('\t') {
                    Some(b'\t')
                } else {
                    None
                };
                let wb = parse_delimited_workbook(text, "Sheet1", delim)?;
                normalize_workbook(&wb, false)?
            }
        }
    } else {
        let delim = if text.contains('\t') {
            Some(b'\t')
        } else {
            None
        };
        let wb = parse_delimited_workbook(text, "Sheet1", delim)?;
        normalize_workbook(&wb, false)?
    };

    let conn = pool.write_lock()?;
    guard.attach_interrupt(conn.interrupt_handle());
    let dataset: DatasetMeta = ingest_normalized_sheets(
        &conn,
        &file_name,
        "csv",
        &sha256_hex(&file_name),
        &notices,
        sheets,
        task_id,
        guard,
        &mut on_progress,
    )?;

    Ok(ClipboardImportResult {
        dataset,
        workspace_bytes: pool.workspace_bytes(),
    })
}

/// Append sparse formulas extracted by the fallback SheetJS Worker for `.xls` / `.xlsb` files,
/// remapping raw 0-based worksheet coordinates through `coord_maps` (from `normalize_workbook_detailed`)
/// into exact normalized `(row_id, col_idx)` coordinates.
pub fn append_formulas_to_dataset(
    conn: &Connection,
    dataset_id: &str,
    patches: &[crate::types::FormulaSheetPatch],
    coord_maps: Option<&[SheetFormulaCoordMap]>,
) -> AppResult<usize> {
    if !crate::security::is_valid_hex_id(dataset_id) {
        return Err(AppError::invalid_input("无效的数据源 ID"));
    }
    let mut stmt = conn.prepare(
        "SELECT sheet_id, row_count, CAST(headers AS VARCHAR) FROM sheets WHERE dataset_id = ? ORDER BY ordinal ASC",
    )?;
    let sheet_rows: Vec<(String, i64, String)> = stmt
        .query_map([dataset_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .filter_map(Result::ok)
        .collect();

    let mut total_updated = 0usize;
    conn.execute_batch("BEGIN TRANSACTION;")?;
    let res: AppResult<()> = (|| {
        for patch in patches {
            let Some((sheet_id, row_count, h_json)) = sheet_rows.get(patch.sheet_index) else {
                continue;
            };
            let headers: Vec<String> = serde_json::from_str(h_json).unwrap_or_default();
            let col_count = headers.len() as i32;
            let max_r = (*row_count).max(0);
            let coord_map = coord_maps.and_then(|maps| maps.get(patch.sheet_index));

            let valid_formulas: Vec<(i64, i32, &str)> = patch
                .formulas
                .iter()
                .filter_map(|(r, c, f)| {
                    if f.trim() == "\"\"" || f.is_empty() {
                        return None;
                    }
                    let (out_r, out_c) = if let Some(cm) = coord_map {
                        (*cm.row_map.get(r)?, *cm.col_map.get(c)?)
                    } else {
                        (*r as i64, *c as i32)
                    };
                    if out_r >= 0 && out_r < max_r && out_c >= 0 && out_c < col_count {
                        Some((out_r, out_c, f.as_str()))
                    } else {
                        None
                    }
                })
                .collect();
            if valid_formulas.is_empty() {
                continue;
            }
            let meta_tbl = crate::engine::schema::sheet_meta_table(sheet_id)?;
            if !crate::engine::schema::table_exists(conn, &meta_tbl)? {
                conn.execute_batch(&crate::engine::schema::create_meta_table_sql(&meta_tbl)?)?;
            }
            for (r, c, f) in valid_formulas {
                conn.execute(
                    &format!(
                        "INSERT INTO {meta_tbl} (row_id, col_idx, display_text, formula_text) VALUES (?, ?, NULL, ?) ON CONFLICT (row_id, col_idx) DO UPDATE SET formula_text = EXCLUDED.formula_text"
                    ),
                    duckdb::params![r, c, f],
                )?;
                total_updated += 1;
            }
            conn.execute(
                "UPDATE sheets SET has_formulas = TRUE WHERE sheet_id = ?",
                [sheet_id],
            )?;
        }
        conn.execute_batch("COMMIT;")?;
        Ok(())
    })();

    if let Err(err) = res {
        let _ = conn.execute_batch("ROLLBACK;");
        return Err(err);
    }
    Ok(total_updated)
}
