use std::path::Path;
use std::time::Instant;

use tauri::State;
use tauri::ipc::Channel;

use crate::commands::AppState;
use crate::engine::ingest::emit_progress;
use crate::engine::schema::{resolve_sheet, resolve_step_snapshot, validate_physical_table_name};
use crate::error::{AppError, AppErrorPayload, AppResult};
use crate::logging::{log_cmd_err, log_cmd_ok};
use crate::ops::expr_ast::preview_expression_rows;
use crate::ops::pivot::materialize_pivot_drill_temp;
use crate::ops::recipe::{
    apply_step_to_sheet, commit_working_steps, get_sheet_steps_state,
    read_and_validate_recipe_file, replay_recipe_steps, reset_all_steps, save_source_as_sheet,
    undo_last_step,
};
use crate::security::is_valid_hex_id;
use crate::types::{
    CommitStepsResult, DrillColTarget, DrillRowTarget, PivotConfig, PivotDrillResult,
    PreviewExpressionResult, Recipe, RecipeStep, SaveResultAsSheetResponse, SaveResultSource,
    SheetStepsState, TaskProgressPayload,
};

#[tauri::command]
pub async fn get_sheet_steps(
    state: State<'_, AppState>,
    sheet_id: String,
) -> Result<SheetStepsState, AppErrorPayload> {
    let pool = state.pool.clone();
    let res: AppResult<SheetStepsState> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.read_conn()?;
        get_sheet_steps_state(&conn, &sheet_id)
    })
    .await
    .map_err(|e| AppError::db(format!("读取步骤链异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

#[tauri::command]
pub async fn preview_expression(
    state: State<'_, AppState>,
    sheet_id: String,
    expr: String,
    sample_size: Option<usize>,
    use_working_steps: Option<bool>,
) -> Result<PreviewExpressionResult, AppErrorPayload> {
    let pool = state.pool.clone();
    let res: AppResult<PreviewExpressionResult> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.read_conn()?;
        let sheet = resolve_sheet(&conn, &sheet_id, use_working_steps.unwrap_or(false))?;
        Ok(preview_expression_rows(
            &conn,
            &sheet,
            &expr,
            sample_size.unwrap_or(5),
        ))
    })
    .await
    .map_err(|e| AppError::db(format!("表达式预览异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

#[tauri::command]
pub async fn apply_step(
    state: State<'_, AppState>,
    sheet_id: String,
    step: RecipeStep,
    replace_last_pivot: Option<bool>,
    task_id: String,
    on_progress: Channel<TaskProgressPayload>,
) -> Result<SheetStepsState, AppErrorPayload> {
    let t0 = Instant::now();
    let pool = state.pool.clone();
    let tasks = state.tasks.clone();
    let tid_log = task_id.clone();

    let res: AppResult<SheetStepsState> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.write_lock()?;
        let guard = tasks.register_with_interrupt(&task_id, Some(conn.interrupt_handle()))?;
        let mut last_emit = Instant::now();
        let mut cb = |p: TaskProgressPayload| {
            let _ = on_progress.send(p);
        };
        emit_progress(
            &mut cb,
            &mut last_emit,
            &task_id,
            "computing",
            0,
            None,
            "正在向量化执行加工步骤…".to_string(),
            true,
        );
        guard.check_cancelled()?;
        apply_step_to_sheet(&conn, &sheet_id, &step, replace_last_pivot.unwrap_or(false))
    })
    .await
    .map_err(|e| AppError::db(format!("执行步骤线程异常：{e}")))?;

    match res {
        Ok(st) => {
            log_cmd_ok(
                "apply_step",
                &tid_log,
                st.working_sheet_meta.row_count,
                t0.elapsed().as_millis(),
            );
            Ok(st)
        }
        Err(e) => {
            log_cmd_err(
                "apply_step",
                &tid_log,
                e.code.as_str(),
                t0.elapsed().as_millis(),
            );
            Err(e.to_payload())
        }
    }
}

#[tauri::command]
pub async fn undo_step(
    state: State<'_, AppState>,
    sheet_id: String,
) -> Result<SheetStepsState, AppErrorPayload> {
    let pool = state.pool.clone();
    let res: AppResult<SheetStepsState> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.write_lock()?;
        undo_last_step(&conn, &sheet_id)
    })
    .await
    .map_err(|e| AppError::db(format!("撤销步骤异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

#[tauri::command]
pub async fn reset_steps(
    state: State<'_, AppState>,
    sheet_id: String,
) -> Result<SheetStepsState, AppErrorPayload> {
    let pool = state.pool.clone();
    let res: AppResult<SheetStepsState> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.write_lock()?;
        reset_all_steps(&conn, &sheet_id)
    })
    .await
    .map_err(|e| AppError::db(format!("重置步骤异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

#[tauri::command]
pub async fn commit_steps_to_sheet(
    state: State<'_, AppState>,
    sheet_id: String,
) -> Result<CommitStepsResult, AppErrorPayload> {
    let pool = state.pool.clone();
    let res: AppResult<CommitStepsResult> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.write_lock()?;
        commit_working_steps(&conn, &sheet_id)
    })
    .await
    .map_err(|e| AppError::db(format!("覆盖工作表异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

#[tauri::command]
pub async fn read_recipe_file(
    state: State<'_, AppState>,
    path: String,
) -> Result<Recipe, AppErrorPayload> {
    let auth = state.authorized_paths.clone();
    let res: AppResult<Recipe> = tauri::async_runtime::spawn_blocking(move || {
        let canon_path = auth.verify_read_allowed(Path::new(&path))?;
        read_and_validate_recipe_file(&canon_path)
    })
    .await
    .map_err(|e| AppError::io(format!("读取步骤文件异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

#[tauri::command]
pub async fn replay_recipe(
    state: State<'_, AppState>,
    sheet_id: String,
    steps: Vec<RecipeStep>,
    task_id: String,
    on_progress: Channel<TaskProgressPayload>,
) -> Result<SheetStepsState, AppErrorPayload> {
    let t0 = Instant::now();
    let pool = state.pool.clone();
    let tasks = state.tasks.clone();
    let tid_log = task_id.clone();

    let res: AppResult<SheetStepsState> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.write_lock()?;
        let guard = tasks.register_with_interrupt(&task_id, Some(conn.interrupt_handle()))?;
        let mut last_emit = Instant::now();
        let mut cb = |p: TaskProgressPayload| {
            let _ = on_progress.send(p);
        };
        emit_progress(
            &mut cb,
            &mut last_emit,
            &task_id,
            "computing",
            0,
            None,
            format!("正在校验并重放 {} 个处理步骤…", steps.len()),
            true,
        );
        guard.check_cancelled()?;
        replay_recipe_steps(&conn, &sheet_id, &steps)
    })
    .await
    .map_err(|e| AppError::db(format!("重放步骤线程异常：{e}")))?;

    match res {
        Ok(st) => {
            log_cmd_ok(
                "replay_recipe",
                &tid_log,
                st.working_sheet_meta.row_count,
                t0.elapsed().as_millis(),
            );
            Ok(st)
        }
        Err(e) => {
            log_cmd_err(
                "replay_recipe",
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
pub async fn pivot_drill_detail(
    state: State<'_, AppState>,
    source_sheet_id: String,
    source_step_index: Option<i64>,
    pivot_config: PivotConfig,
    row_target: DrillRowTarget,
    col_target: DrillColTarget,
    task_id: String,
) -> Result<PivotDrillResult, AppErrorPayload> {
    let t0 = Instant::now();
    let pool = state.pool.clone();
    let tasks = state.tasks.clone();
    let tid_log = task_id.clone();

    let res: AppResult<PivotDrillResult> = tauri::async_runtime::spawn_blocking(move || {
        // RW pattern (SDD §6.2): heavy drill materialization on cloned read conn, <2ms write-lock register
        let rconn = pool.read_conn()?;
        let guard = tasks.register_with_interrupt(&task_id, Some(rconn.interrupt_handle()))?;
        let source = resolve_step_snapshot(&rconn, &source_sheet_id, source_step_index)?;
        guard.check_cancelled()?;

        let (temp_id, label, result_sheet, tv_tbl, tv_meta) =
            materialize_pivot_drill_temp(&rconn, &source, &pivot_config, &row_target, &col_target)?;

        if guard.is_cancelled() {
            let _ = rconn.execute(&format!("DROP TABLE IF EXISTS {tv_tbl}"), []);
            return Err(AppError::cancelled());
        }

        let wconn = pool.write_lock()?;
        let headers_json = serde_json::to_string(&result_sheet.headers)?;
        let profiles_json = serde_json::to_string(&result_sheet.column_profiles)?;
        let flags_json = serde_json::to_string(&source.companion_flags)?;
        let now = chrono::Utc::now().timestamp_millis();

        wconn.execute(
            "INSERT INTO temp_views (temp_sheet_id, parent_sheet_id, kind, physical_table, physical_meta_table, headers, column_profiles, companion_flags, row_count, has_display, has_formulas, created_at)
             VALUES (?, ?, 'drill', ?, ?, ?, ?, ?, ?, FALSE, FALSE, ?)",
            duckdb::params![
                temp_id,
                source_sheet_id,
                tv_tbl,
                tv_meta,
                headers_json,
                profiles_json,
                flags_json,
                result_sheet.row_count as i64,
                now
            ],
        )?;

        Ok(PivotDrillResult {
            label,
            result_sheet,
        })
    })
    .await
    .map_err(|e| AppError::db(format!("透视下钻线程异常：{e}")))?;

    match res {
        Ok(v) => {
            log_cmd_ok(
                "pivot_drill_detail",
                &tid_log,
                v.result_sheet.row_count,
                t0.elapsed().as_millis(),
            );
            Ok(v)
        }
        Err(e) => {
            log_cmd_err(
                "pivot_drill_detail",
                &tid_log,
                e.code.as_str(),
                t0.elapsed().as_millis(),
            );
            Err(e.to_payload())
        }
    }
}

#[tauri::command]
pub async fn save_result_as_sheet(
    state: State<'_, AppState>,
    source: SaveResultSource,
    target_dataset_id: String,
    sheet_name: String,
) -> Result<SaveResultAsSheetResponse, AppErrorPayload> {
    let pool = state.pool.clone();
    let res: AppResult<SaveResultAsSheetResponse> =
        tauri::async_runtime::spawn_blocking(move || {
            if !is_valid_hex_id(&target_dataset_id) {
                return Err(AppError::invalid_input("无效的目标数据源 ID"));
            }
            let conn = pool.write_lock()?;
            let new_sheet_meta =
                save_source_as_sheet(&conn, &source, &target_dataset_id, &sheet_name)?;
            Ok(SaveResultAsSheetResponse { new_sheet_meta })
        })
        .await
        .map_err(|e| AppError::db(format!("另存为工作表异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

#[tauri::command]
pub async fn close_temp_sheet(
    state: State<'_, AppState>,
    temp_sheet_id: String,
) -> Result<(), AppErrorPayload> {
    let pool = state.pool.clone();
    let res: AppResult<()> = tauri::async_runtime::spawn_blocking(move || {
        if !is_valid_hex_id(&temp_sheet_id) {
            return Ok(());
        }
        let conn = pool.write_lock()?;
        let row: Option<(String, Option<String>)> = conn
            .query_row(
                "SELECT physical_table, physical_meta_table FROM temp_views WHERE temp_sheet_id = ?",
                [&temp_sheet_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok();
        if let Some((pt, pm)) = row {
            if validate_physical_table_name(&pt).is_ok() {
                let _ = conn.execute(&format!("DROP TABLE IF EXISTS {pt}"), []);
            }
            if let Some(m) = pm
                && validate_physical_table_name(&m).is_ok() {
                    let _ = conn.execute(&format!("DROP TABLE IF EXISTS {m}"), []);
                }
            conn.execute(
                "DELETE FROM temp_views WHERE temp_sheet_id = ?",
                [&temp_sheet_id],
            )?;
        }
        Ok(())
    })
    .await
    .map_err(|e| AppError::db(format!("关闭临时视图异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}
