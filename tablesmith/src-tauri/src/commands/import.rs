use std::io::Read;
use std::path::Path;
use std::time::Instant;

use tauri::ipc::Channel;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use crate::commands::{AppState, FallbackImportSession};
use crate::engine::ingest::ingest_normalized_sheets;
use crate::error::{AppError, AppErrorPayload, AppResult};
use crate::import::bounded_io::{
    check_ole2_encryption, open_shared_readonly, preflight_zip_file, validate_import_file,
};
use crate::import::detector::{is_ole_magic, is_spreadsheet_ext, is_zip_magic, validate_extension};
use crate::import::normalize::normalize_workbook;
use crate::import::{append_formulas_to_dataset, import_clipboard_into_db, import_file_into_db};
use crate::logging::{log_cmd_err, log_cmd_ok};
use crate::security::{new_hex_id, sha256_hex, strip_win_verbatim_prefix};
use crate::types::{
    AppendFormulasResult, ClipboardImportResult, FormulaSheetPatch, ImportOutcomePayload,
    OpenFilePurpose, PickFilesResult, RawWorkbook, RawWorkbookImportResult, TaskProgressPayload,
};

const SUPPORTED_IMPORT_EXTENSIONS: &[&str] = &[
    "xlsx", "xlsm", "xlsb", "xls", "ods", "csv", "tsv", "txt", "json", "jsonl", "ndjson", "yaml",
    "yml", "xml", "xsd",
];

#[tauri::command]
pub async fn pick_open_files(
    app: AppHandle,
    state: State<'_, AppState>,
    purpose: OpenFilePurpose,
) -> Result<PickFilesResult, AppErrorPayload> {
    let auth = state.authorized_paths.clone();
    let res: AppResult<PickFilesResult> = tauri::async_runtime::spawn_blocking(move || {
        let picked_list = match purpose {
            OpenFilePurpose::Import => app
                .dialog()
                .file()
                .set_title("选择要导入的数据文件")
                .add_filter("支持的表格与结构化文件", SUPPORTED_IMPORT_EXTENSIONS)
                .blocking_pick_files()
                .unwrap_or_default(),
            OpenFilePurpose::Recipe => app
                .dialog()
                .file()
                .set_title("选择步骤配方文件")
                .add_filter("表匠步骤配方", &["json"])
                .blocking_pick_file()
                .into_iter()
                .collect(),
        };

        let mut registered = Vec::with_capacity(picked_list.len());
        for fp in picked_list {
            let path_buf = fp
                .into_path()
                .map_err(|e| AppError::permission_denied(format!("无法读取所选文件路径：{e}")))?;
            let canon = auth.register_trusted_file(&path_buf)?;
            registered.push(strip_win_verbatim_prefix(&canon.to_string_lossy()));
        }
        Ok(PickFilesResult { paths: registered })
    })
    .await
    .map_err(|e| AppError::io(format!("文件选择器异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

#[tauri::command]
pub async fn import_file_to_workspace(
    state: State<'_, AppState>,
    path: String,
    task_id: String,
    on_progress: Channel<TaskProgressPayload>,
) -> Result<ImportOutcomePayload, AppErrorPayload> {
    let t0 = Instant::now();
    let pool = state.pool.clone();
    let tasks = state.tasks.clone();
    let auth = state.authorized_paths.clone();
    let tid_log = task_id.clone();

    let res: AppResult<ImportOutcomePayload> = tauri::async_runtime::spawn_blocking(move || {
        let canon_path = auth.verify_read_allowed(Path::new(&path))?;
        let guard = tasks.register(&task_id)?;
        import_file_into_db(&pool, &canon_path, &task_id, &guard, |payload| {
            let _ = on_progress.send(payload);
        })
    })
    .await
    .map_err(|e| AppError::io(format!("导入线程异常：{e}")))?;

    match res {
        Ok(outcome) => {
            log_cmd_ok(
                "import_file_to_workspace",
                &tid_log,
                0,
                t0.elapsed().as_millis(),
            );
            Ok(outcome)
        }
        Err(e) => {
            log_cmd_err(
                "import_file_to_workspace",
                &tid_log,
                e.code.as_str(),
                t0.elapsed().as_millis(),
            );
            Err(e.to_payload())
        }
    }
}

#[tauri::command]
pub async fn import_clipboard_text(
    state: State<'_, AppState>,
    text: String,
    html: Option<String>,
    task_id: String,
    on_progress: Channel<TaskProgressPayload>,
) -> Result<ClipboardImportResult, AppErrorPayload> {
    let t0 = Instant::now();
    let pool = state.pool.clone();
    let tasks = state.tasks.clone();
    let tid_log = task_id.clone();

    let res: AppResult<ClipboardImportResult> = tauri::async_runtime::spawn_blocking(move || {
        let guard = tasks.register(&task_id)?;
        import_clipboard_into_db(&pool, &text, html.as_deref(), &task_id, &guard, |payload| {
            let _ = on_progress.send(payload);
        })
    })
    .await
    .map_err(|e| AppError::io(format!("剪贴板导入异常：{e}")))?;

    match res {
        Ok(v) => {
            log_cmd_ok(
                "import_clipboard_text",
                &tid_log,
                0,
                t0.elapsed().as_millis(),
            );
            Ok(v)
        }
        Err(e) => {
            log_cmd_err(
                "import_clipboard_text",
                &tid_log,
                e.code.as_str(),
                t0.elapsed().as_millis(),
            );
            Err(e.to_payload())
        }
    }
}

/// Strictly bounded binary read for fallback SheetJS Worker or `xls`/`xlsb` formula patch.
/// Enforces spreadsheet-only whitelist, `<= 200 MB`, and full ZIP bomb preflight before returning bytes!
#[tauri::command]
pub async fn read_file_bytes(
    state: State<'_, AppState>,
    path: String,
) -> Result<tauri::ipc::Response, AppErrorPayload> {
    let auth = state.authorized_paths.clone();
    let res: AppResult<Vec<u8>> = tauri::async_runtime::spawn_blocking(move || {
        let canon_path = auth.verify_read_allowed(Path::new(&path))?;
        let ext = validate_extension(&canon_path.to_string_lossy())?;
        if !is_spreadsheet_ext(&ext) {
            return Err(AppError::permission_denied(
                "仅电子表格白名单扩展名允许通过兜底通道读取字节流",
            ));
        }
        let len = validate_import_file(&canon_path)?;

        let mut head = [0u8; 16];
        let head_len = {
            let mut f = open_shared_readonly(&canon_path)?;
            f.read(&mut head)?
        };
        if is_zip_magic(&head[..head_len]) {
            preflight_zip_file(&canon_path)?;
        } else if is_ole_magic(&head[..head_len]) {
            check_ole2_encryption(&canon_path, &ext)?;
        }

        let mut buf = Vec::with_capacity(len as usize);
        let mut f = open_shared_readonly(&canon_path)?;
        f.read_to_end(&mut buf)?;
        Ok(buf)
    })
    .await
    .map_err(|e| AppError::io(format!("读取字节流线程异常：{e}")))?;

    res.map(tauri::ipc::Response::new)
        .map_err(|e| e.to_payload())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn import_raw_workbook(
    state: State<'_, AppState>,
    file_name: String,
    file_type: String,
    workbook: RawWorkbook,
    task_id: String,
    session_id: Option<String>,
    chunk_index: Option<usize>,
    is_last_chunk: Option<bool>,
) -> Result<RawWorkbookImportResult, AppErrorPayload> {
    let pool = state.pool.clone();
    let tasks = state.tasks.clone();
    let sessions = state.fallback_sessions.clone();

    let res: AppResult<RawWorkbookImportResult> = tauri::async_runtime::spawn_blocking(move || {
        let sid = session_id.unwrap_or_else(new_hex_id);
        let last = is_last_chunk.unwrap_or(true);
        let _chunk = chunk_index.unwrap_or(0);

        let completed_wb = {
            let mut map = sessions
                .lock()
                .map_err(|_| AppError::db("兜底导入会话锁异常"))?;
            let entry = map
                .entry(sid.clone())
                .or_insert_with(|| FallbackImportSession {
                    file_name: file_name.clone(),
                    file_type: file_type.clone(),
                    workbook: RawWorkbook {
                        sheets: Vec::new(),
                        notices: Vec::new(),
                        date1904: workbook.date1904,
                        formulas_pending: workbook.formulas_pending,
                        recalc_on_open: workbook.recalc_on_open,
                    },
                });
            for incoming_sheet in workbook.sheets {
                if let Some(existing) = entry
                    .workbook
                    .sheets
                    .iter_mut()
                    .find(|s| s.name == incoming_sheet.name)
                {
                    existing.cells.extend(incoming_sheet.cells);
                    existing.cell_formats.extend(incoming_sheet.cell_formats);
                    existing.formulas.extend(incoming_sheet.formulas);
                } else {
                    entry.workbook.sheets.push(incoming_sheet);
                }
            }
            entry.workbook.notices.extend(workbook.notices);
            if last { map.remove(&sid) } else { None }
        };

        let Some(final_session) = completed_wb else {
            return Ok(RawWorkbookImportResult {
                session_id: sid,
                dataset: None,
                workspace_bytes: None,
            });
        };

        let (sheets, notices) = normalize_workbook(&final_session.workbook, true)?;
        let conn = pool.write_lock()?;
        let guard = tasks.register_with_interrupt(&task_id, Some(conn.interrupt_handle()))?;
        let hash = sha256_hex(&format!("fallback:{}", final_session.file_name));
        let dataset = ingest_normalized_sheets(
            &conn,
            &final_session.file_name,
            &final_session.file_type,
            &hash,
            &notices,
            sheets,
            &task_id,
            &guard,
            |_| {},
        )?;

        Ok(RawWorkbookImportResult {
            session_id: sid,
            dataset: Some(dataset),
            workspace_bytes: Some(pool.workspace_bytes()),
        })
    })
    .await
    .map_err(|e| AppError::io(format!("兜底导入线程异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

#[tauri::command]
pub async fn append_sheet_formulas(
    state: State<'_, AppState>,
    dataset_id: String,
    patches: Vec<FormulaSheetPatch>,
) -> Result<AppendFormulasResult, AppErrorPayload> {
    let pool = state.pool.clone();
    let res: AppResult<AppendFormulasResult> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.write_lock()?;
        let coord_maps = pool.take_pending_formula_maps(&dataset_id);
        let updated_count =
            append_formulas_to_dataset(&conn, &dataset_id, &patches, coord_maps.as_deref())?;
        Ok(AppendFormulasResult { updated_count })
    })
    .await
    .map_err(|e| AppError::db(format!("公式补写线程异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}
