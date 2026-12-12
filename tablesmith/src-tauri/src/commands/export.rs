use std::path::Path;
use std::time::Instant;

use tauri::ipc::{Channel, InvokeBody, Request};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use crate::commands::AppState;
use crate::error::{AppError, AppErrorPayload, AppResult};
use crate::export::{export_dataset_to_file, export_report_to_pdf};
use crate::logging::{log_cmd_err, log_cmd_ok};
use crate::security::{
    atomic_write_to_unique_path, canonicalize_existing_dir, has_unsafe_path_components,
    is_path_within_roots, resolve_unique_path, strip_win_verbatim_prefix, validate_export_target,
};
use crate::types::{
    ExportDatasetResult, ExportFormat, ExportOptions, ExportPdfResult, PickDirResult,
    ReportDocumentSpec, SaveArtifactResult, TaskProgressPayload, ValueMode,
};

const MAX_TEXT_ARTIFACT_BYTES: usize = 20 * 1024 * 1024;
const MAX_PNG_BINARY_BYTES: usize = 50 * 1024 * 1024;
const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

#[tauri::command]
pub async fn pick_export_dir(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<PickDirResult, AppErrorPayload> {
    let pool = state.pool.clone();
    let res: AppResult<PickDirResult> = tauri::async_runtime::spawn_blocking(move || {
        let picked = app
            .dialog()
            .file()
            .set_title("选择导出保存目录")
            .blocking_pick_folder();

        let Some(fp) = picked else {
            return Ok(PickDirResult { dir_path: None });
        };
        let path_buf = fp
            .into_path()
            .map_err(|e| AppError::permission_denied(format!("无法读取所选目录路径：{e}")))?;
        let canon = canonicalize_existing_dir(&path_buf)?;
        let dir_str = strip_win_verbatim_prefix(&canon.to_string_lossy());

        let conn = pool.write_lock()?;
        let cur_json: String = conn
            .query_row(
                "SELECT CAST(authorized_export_dirs AS VARCHAR) FROM workspace_meta LIMIT 1",
                [],
                |r| r.get(0),
            )
            .unwrap_or_else(|_| "[]".to_string());
        let mut dirs: Vec<String> = serde_json::from_str(&cur_json).unwrap_or_default();
        if !dirs.iter().any(|d| d.eq_ignore_ascii_case(&dir_str)) {
            dirs.push(dir_str.clone());
        }
        let next_json = serde_json::to_string(&dirs)?;
        let now = chrono::Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE workspace_meta SET last_export_dir = ?, authorized_export_dirs = ?, updated_at = ?",
            duckdb::params![dir_str, next_json, now],
        )?;

        Ok(PickDirResult {
            dir_path: Some(dir_str),
        })
    })
    .await
    .map_err(|e| AppError::io(format!("目录选择器异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn export_dataset(
    state: State<'_, AppState>,
    sheet_ids: Vec<String>,
    format: ExportFormat,
    target_path: String,
    value_mode: ValueMode,
    options: ExportOptions,
    use_working_steps: Option<bool>,
    task_id: String,
    on_progress: Channel<TaskProgressPayload>,
) -> Result<ExportDatasetResult, AppErrorPayload> {
    let t0 = Instant::now();
    let pool = state.pool.clone();
    let tasks = state.tasks.clone();
    let tid_log = task_id.clone();

    let res: AppResult<ExportDatasetResult> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.read_conn()?;
        let guard = tasks.register_with_interrupt(&task_id, Some(conn.interrupt_handle()))?;
        let allowed_roots = pool.get_allowed_export_roots(&conn);
        export_dataset_to_file(
            &conn,
            &sheet_ids,
            format,
            &target_path,
            value_mode,
            &options,
            use_working_steps.unwrap_or(false),
            &allowed_roots,
            &task_id,
            &guard,
            |p| {
                let _ = on_progress.send(p);
            },
        )
    })
    .await
    .map_err(|e| AppError::io(format!("导出线程异常：{e}")))?;

    match res {
        Ok(v) => {
            log_cmd_ok(
                "export_dataset",
                &tid_log,
                v.bytes_written,
                t0.elapsed().as_millis(),
            );
            Ok(v)
        }
        Err(e) => {
            log_cmd_err(
                "export_dataset",
                &tid_log,
                e.code.as_str(),
                t0.elapsed().as_millis(),
            );
            Err(e.to_payload())
        }
    }
}

#[tauri::command]
pub async fn export_vector_pdf(
    state: State<'_, AppState>,
    report_spec: ReportDocumentSpec,
    target_path: Option<String>,
    print_preview: Option<bool>,
    task_id: String,
    on_progress: Channel<TaskProgressPayload>,
) -> Result<ExportPdfResult, AppErrorPayload> {
    let t0 = Instant::now();
    let pool = state.pool.clone();
    let tasks = state.tasks.clone();
    let tid_log = task_id.clone();

    let res: AppResult<ExportPdfResult> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.read_conn()?;
        let guard = tasks.register_with_interrupt(&task_id, Some(conn.interrupt_handle()))?;
        let allowed_roots = pool.get_allowed_export_roots(&conn);
        export_report_to_pdf(
            &conn,
            &report_spec,
            target_path.as_deref(),
            print_preview.unwrap_or(false),
            &pool.tmp_dir,
            &allowed_roots,
            &task_id,
            &guard,
            |p| {
                let _ = on_progress.send(p);
            },
        )
    })
    .await
    .map_err(|e| AppError::io(format!("PDF 编译线程异常：{e}")))?;

    match res {
        Ok(v) => {
            log_cmd_ok(
                "export_vector_pdf",
                &tid_log,
                v.page_count as u64,
                t0.elapsed().as_millis(),
            );
            Ok(v)
        }
        Err(e) => {
            log_cmd_err(
                "export_vector_pdf",
                &tid_log,
                e.code.as_str(),
                t0.elapsed().as_millis(),
            );
            Err(e.to_payload())
        }
    }
}

/// Strictly restricted to `.tablesmith-steps.json` and `.svg` (`<= 20 MB`, SDD §3.2 #39).
#[tauri::command]
pub async fn save_text_artifact(
    state: State<'_, AppState>,
    target_path: String,
    content: String,
) -> Result<SaveArtifactResult, AppErrorPayload> {
    let pool = state.pool.clone();
    let res: AppResult<SaveArtifactResult> = tauri::async_runtime::spawn_blocking(move || {
        if content.len() > MAX_TEXT_ARTIFACT_BYTES {
            return Err(AppError::file_too_large("文本产物大小超过 20 MB 上限"));
        }
        let lower = target_path.to_ascii_lowercase();
        let expected_ext = if lower.ends_with(".tablesmith-steps.json") {
            "tablesmith-steps.json"
        } else if lower.ends_with(".svg") {
            "svg"
        } else {
            return Err(AppError::permission_denied(
                "仅允许写出 .tablesmith-steps.json 与 .svg 产物文件",
            ));
        };

        let conn = pool.read_conn()?;
        let allowed = pool.get_allowed_export_roots(&conn);
        let validated = validate_export_target(&target_path, Some(expected_ext), &allowed)?;
        let (saved, _) = atomic_write_to_unique_path(&validated, |f| {
            std::io::Write::write_all(f, content.as_bytes())?;
            Ok(())
        })?;
        Ok(SaveArtifactResult {
            saved_path: strip_win_verbatim_prefix(&saved.to_string_lossy()),
        })
    })
    .await
    .map_err(|e| AppError::io(format!("写出产物异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

/// Zero-bloat binary IPC upload (`Uint8Array` + `x-target-path` header), strictly `.png` (`<= 50 MB`) + PNG magic check!
#[tauri::command]
pub async fn save_binary_file(
    state: State<'_, AppState>,
    request: Request<'_>,
) -> Result<SaveArtifactResult, AppErrorPayload> {
    let raw_header = request
        .headers()
        .get("x-target-path")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| AppError::invalid_input("缺少目标路径请求头 x-target-path").to_payload())?;
    let target_path = percent_decode(raw_header);

    let bytes: Vec<u8> = match request.body() {
        InvokeBody::Raw(raw) => raw.clone(),
        InvokeBody::Json(_) => {
            return Err(
                AppError::invalid_input("二进制上传仅接受原始 Uint8Array 请求体").to_payload(),
            );
        }
    };

    let pool = state.pool.clone();
    let res: AppResult<SaveArtifactResult> = tauri::async_runtime::spawn_blocking(move || {
        if bytes.len() > MAX_PNG_BINARY_BYTES {
            return Err(AppError::file_too_large("PNG 图片大小超过 50 MB 上限"));
        }
        if bytes.len() < 8 || &bytes[..8] != PNG_MAGIC {
            return Err(AppError::malicious(
                "二进制内容未通过 PNG 文件魔数校验，已拦截写入",
            ));
        }
        if !target_path.to_ascii_lowercase().ends_with(".png") {
            return Err(AppError::permission_denied(
                "仅允许导出 .png 二进制图片文件",
            ));
        }

        let conn = pool.read_conn()?;
        let allowed = pool.get_allowed_export_roots(&conn);
        let validated = validate_export_target(&target_path, Some("png"), &allowed)?;
        let (saved, _) = atomic_write_to_unique_path(&validated, |f| {
            std::io::Write::write_all(f, &bytes)?;
            Ok(())
        })?;
        Ok(SaveArtifactResult {
            saved_path: strip_win_verbatim_prefix(&saved.to_string_lossy()),
        })
    })
    .await
    .map_err(|e| AppError::io(format!("写出 PNG 异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[tauri::command]
pub async fn get_unique_filepath(
    state: State<'_, AppState>,
    path: String,
) -> Result<String, AppErrorPayload> {
    let pool = state.pool.clone();
    let res: AppResult<String> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.read_conn()?;
        let allowed = pool.get_allowed_export_roots(&conn);
        let validated = validate_export_target(&path, None, &allowed)?;
        let unique = resolve_unique_path(&validated)?;
        Ok(strip_win_verbatim_prefix(&unique.to_string_lossy()))
    })
    .await
    .map_err(|e| AppError::io(format!("计算防覆盖路径异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

/// Safely reveal an existing file in OS file manager using isolated argument passing (never shell concat!),
/// restricted strictly to authorized export roots or user-authorized files.
#[tauri::command]
pub async fn show_in_folder(
    state: State<'_, AppState>,
    path: String,
) -> Result<(), AppErrorPayload> {
    let pool = state.pool.clone();
    let auth = state.authorized_paths.clone();
    let res: AppResult<()> = tauri::async_runtime::spawn_blocking(move || {
        let p = Path::new(&path);
        if p.as_os_str().is_empty() || !p.is_absolute() || has_unsafe_path_components(p) {
            return Err(AppError::permission_denied(
                "不允许定位非绝对路径或非法路径",
            ));
        }
        let canon = std::fs::canonicalize(p)
            .map_err(|_| AppError::permission_denied("目标文件未经授权或已被移动"))?;
        if !canon.is_file() {
            return Err(AppError::permission_denied("目标文件不存在或不是常规文件"));
        }
        let conn = pool.read_conn()?;
        let allowed_roots = pool.get_allowed_export_roots(&conn);
        if !is_path_within_roots(&canon, &allowed_roots) && auth.verify_read_allowed(p).is_err() {
            return Err(AppError::permission_denied(
                "仅允许在文件管理器中显示授权导出目录内的产物文件",
            ));
        }
        let clean = strip_win_verbatim_prefix(&canon.to_string_lossy());

        #[cfg(target_os = "windows")]
        {
            std::process::Command::new("explorer.exe")
                .arg(format!("/select,{clean}"))
                .spawn()
                .map_err(|e| AppError::io(format!("无法打开资源管理器：{e}")))?;
        }
        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("open")
                .args(["-R", &clean])
                .spawn()
                .map_err(|e| AppError::io(format!("无法打开 Finder：{e}")))?;
        }
        Ok(())
    })
    .await
    .map_err(|e| AppError::io(format!("打开文件夹异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

#[tauri::command]
pub async fn cancel_task(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<bool, AppErrorPayload> {
    Ok(state.tasks.cancel(&task_id))
}
