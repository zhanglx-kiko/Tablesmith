use std::time::Instant;

use tauri::State;
use tauri::ipc::Channel;

use crate::commands::AppState;
use crate::engine::schema::resolve_sheet;
use crate::error::{AppError, AppErrorPayload, AppResult};
use crate::logging::{log_cmd_err, log_cmd_ok};
use crate::ops::cell_edits::{
    apply_cell_edit_op, clear_all_cell_edits_op, list_cell_edits_op, redo_cell_edit_op,
    restore_cell_original_op, undo_cell_edit_op,
};
use crate::ops::health::run_health_check_on_sheet;
use crate::types::{
    ApplyCellEditResponse, CellEditRecord, ClearEditsResponse, HealthReport, RedoCellEditResponse,
    RestoreCellResponse, TaskProgressPayload, UndoCellEditResponse,
};

#[tauri::command]
pub async fn run_health_check(
    state: State<'_, AppState>,
    sheet_id: String,
    task_id: String,
    on_progress: Channel<TaskProgressPayload>,
) -> Result<HealthReport, AppErrorPayload> {
    let t0 = Instant::now();
    let pool = state.pool.clone();
    let tasks = state.tasks.clone();
    let tid_log = task_id.clone();

    let res: AppResult<HealthReport> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.read_conn()?;
        let guard = tasks.register_with_interrupt(&task_id, Some(conn.interrupt_handle()))?;
        let sheet = resolve_sheet(&conn, &sheet_id, false)?;
        run_health_check_on_sheet(&conn, &sheet, &task_id, &guard, |p| {
            let _ = on_progress.send(p);
        })
    })
    .await
    .map_err(|e| AppError::db(format!("数据体检线程异常：{e}")))?;

    match res {
        Ok(r) => {
            log_cmd_ok(
                "run_health_check",
                &tid_log,
                r.total_rows,
                t0.elapsed().as_millis(),
            );
            Ok(r)
        }
        Err(e) => {
            log_cmd_err(
                "run_health_check",
                &tid_log,
                e.code.as_str(),
                t0.elapsed().as_millis(),
            );
            Err(e.to_payload())
        }
    }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn apply_cell_edit(
    state: State<'_, AppState>,
    sheet_id: String,
    row_id: i64,
    col_idx: usize,
    new_value: String,
    task_id: Option<String>,
    on_progress: Channel<TaskProgressPayload>,
) -> Result<ApplyCellEditResponse, AppErrorPayload> {
    let _ = (task_id, on_progress);
    let pool = state.pool.clone();
    let res: AppResult<ApplyCellEditResponse> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.write_lock()?;
        apply_cell_edit_op(&conn, &sheet_id, row_id, col_idx, &new_value)
    })
    .await
    .map_err(|e| AppError::db(format!("编辑单元格线程异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

#[tauri::command]
pub async fn undo_cell_edit(
    state: State<'_, AppState>,
    sheet_id: String,
    task_id: Option<String>,
    on_progress: Channel<TaskProgressPayload>,
) -> Result<UndoCellEditResponse, AppErrorPayload> {
    let _ = (task_id, on_progress);
    let pool = state.pool.clone();
    let res: AppResult<UndoCellEditResponse> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.write_lock()?;
        undo_cell_edit_op(&conn, &sheet_id)
    })
    .await
    .map_err(|e| AppError::db(format!("撤销编辑异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

#[tauri::command]
pub async fn redo_cell_edit(
    state: State<'_, AppState>,
    sheet_id: String,
    task_id: Option<String>,
    on_progress: Channel<TaskProgressPayload>,
) -> Result<RedoCellEditResponse, AppErrorPayload> {
    let _ = (task_id, on_progress);
    let pool = state.pool.clone();
    let res: AppResult<RedoCellEditResponse> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.write_lock()?;
        redo_cell_edit_op(&conn, &sheet_id)
    })
    .await
    .map_err(|e| AppError::db(format!("重做编辑异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

#[tauri::command]
pub async fn restore_cell_original(
    state: State<'_, AppState>,
    sheet_id: String,
    row_id: i64,
    col_idx: usize,
    task_id: Option<String>,
    on_progress: Channel<TaskProgressPayload>,
) -> Result<RestoreCellResponse, AppErrorPayload> {
    let _ = (task_id, on_progress);
    let pool = state.pool.clone();
    let res: AppResult<RestoreCellResponse> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.write_lock()?;
        restore_cell_original_op(&conn, &sheet_id, row_id, col_idx)
    })
    .await
    .map_err(|e| AppError::db(format!("还原单元格异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

#[tauri::command]
pub async fn clear_all_cell_edits(
    state: State<'_, AppState>,
    sheet_id: String,
    task_id: Option<String>,
    on_progress: Channel<TaskProgressPayload>,
) -> Result<ClearEditsResponse, AppErrorPayload> {
    let _ = (task_id, on_progress);
    let pool = state.pool.clone();
    let res: AppResult<ClearEditsResponse> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.write_lock()?;
        clear_all_cell_edits_op(&conn, &sheet_id)
    })
    .await
    .map_err(|e| AppError::db(format!("清空全部编辑异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

#[tauri::command]
pub async fn list_cell_edits(
    state: State<'_, AppState>,
    sheet_id: String,
) -> Result<Vec<CellEditRecord>, AppErrorPayload> {
    let pool = state.pool.clone();
    let res: AppResult<Vec<CellEditRecord>> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.read_conn()?;
        list_cell_edits_op(&conn, &sheet_id)
    })
    .await
    .map_err(|e| AppError::db(format!("列出修改记录异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}
