use std::time::Instant;

use tauri::State;
use tauri::ipc::Channel;

use crate::commands::AppState;
use crate::engine::ingest::emit_progress;
use crate::engine::schema::resolve_sheet;
use crate::error::{AppError, AppErrorPayload, AppResult};
use crate::export::compute_kpi_metrics;
use crate::logging::{log_cmd_err, log_cmd_ok};
use crate::ops::compare_join::{
    execute_compare_to_temp, execute_join_to_temp, execute_union_to_temp,
    query_chart_series_from_sheet,
};
use crate::types::{
    ChartQueryConfig, ChartSeriesPayload, CompareConfig, DiffOrJoinResponse, JoinOrUnionConfig,
    KpiMetricsResponse, ReportKpiItem, TaskProgressPayload,
};

#[tauri::command]
pub async fn compare_sheets(
    state: State<'_, AppState>,
    baseline_sheet_id: String,
    target_sheet_id: String,
    config: CompareConfig,
    task_id: String,
    on_progress: Channel<TaskProgressPayload>,
) -> Result<DiffOrJoinResponse, AppErrorPayload> {
    let t0 = Instant::now();
    let pool = state.pool.clone();
    let tasks = state.tasks.clone();
    let tid_log = task_id.clone();

    let res: AppResult<DiffOrJoinResponse> = tauri::async_runtime::spawn_blocking(move || {
        // RW isolation: heavy FULL OUTER JOIN on cloned read conn, quick write-lock register
        let rconn = pool.read_conn()?;
        let guard = tasks.register_with_interrupt(&task_id, Some(rconn.interrupt_handle()))?;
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
            "正在执行跨表基准/对比分析…".to_string(),
            true,
        );

        let base = resolve_sheet(&rconn, &baseline_sheet_id, false)?;
        let tgt = resolve_sheet(&rconn, &target_sheet_id, false)?;
        guard.check_cancelled()?;

        let (temp_id, tv_tbl, result_sheet, flags, summary) =
            execute_compare_to_temp(&rconn, &base, &tgt, &config)?;

        if guard.is_cancelled() {
            let _ = rconn.execute(&format!("DROP TABLE IF EXISTS {tv_tbl}"), []);
            return Err(AppError::cancelled());
        }

        let wconn = pool.write_lock()?;
        let headers_json = serde_json::to_string(&result_sheet.headers)?;
        let profiles_json = serde_json::to_string(&result_sheet.column_profiles)?;
        let flags_json = serde_json::to_string(&flags)?;
        let now = chrono::Utc::now().timestamp_millis();

        wconn.execute(
            "INSERT INTO temp_views (temp_sheet_id, parent_sheet_id, kind, physical_table, physical_meta_table, headers, column_profiles, companion_flags, row_count, has_display, has_formulas, created_at)
             VALUES (?, ?, 'compare', ?, NULL, ?, ?, ?, ?, FALSE, FALSE, ?)",
            duckdb::params![
                temp_id,
                baseline_sheet_id,
                tv_tbl,
                headers_json,
                profiles_json,
                flags_json,
                result_sheet.row_count as i64,
                now
            ],
        )?;

        Ok(DiffOrJoinResponse {
            summary,
            result_sheet,
        })
    })
    .await
    .map_err(|e| AppError::db(format!("跨表对比线程异常：{e}")))?;

    match res {
        Ok(v) => {
            log_cmd_ok(
                "compare_sheets",
                &tid_log,
                v.result_sheet.row_count,
                t0.elapsed().as_millis(),
            );
            Ok(v)
        }
        Err(e) => {
            log_cmd_err(
                "compare_sheets",
                &tid_log,
                e.code.as_str(),
                t0.elapsed().as_millis(),
            );
            Err(e.to_payload())
        }
    }
}

#[tauri::command]
pub async fn join_or_union_sheets(
    state: State<'_, AppState>,
    left_sheet_id: String,
    right_sheet_ids: Vec<String>,
    config: JoinOrUnionConfig,
    task_id: String,
    on_progress: Channel<TaskProgressPayload>,
) -> Result<DiffOrJoinResponse, AppErrorPayload> {
    let t0 = Instant::now();
    let pool = state.pool.clone();
    let tasks = state.tasks.clone();
    let tid_log = task_id.clone();

    let res: AppResult<DiffOrJoinResponse> = tauri::async_runtime::spawn_blocking(move || {
        let rconn = pool.read_conn()?;
        let guard = tasks.register_with_interrupt(&task_id, Some(rconn.interrupt_handle()))?;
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
            "正在执行多表关联/合并计算…".to_string(),
            true,
        );

        let left = resolve_sheet(&rconn, &left_sheet_id, false)?;
        guard.check_cancelled()?;

        let (kind_str, temp_id, tv_tbl, result_sheet, flags, summary) = match config {
            JoinOrUnionConfig::Join {
                join_type,
                key_pairs,
                duplicate_mode,
            } => {
                let right_id = right_sheet_ids
                    .first()
                    .ok_or_else(|| AppError::invalid_input("请指定关联右表"))?;
                let right = resolve_sheet(&rconn, right_id, false)?;
                let (tid, tbl, meta, fl, sum) = execute_join_to_temp(
                    &rconn,
                    &left,
                    &right,
                    join_type,
                    &key_pairs,
                    duplicate_mode,
                )?;
                ("join", tid, tbl, meta, fl, sum)
            }
            JoinOrUnionConfig::Union {
                include_source_column,
            } => {
                let mut all = vec![left];
                for rid in &right_sheet_ids {
                    all.push(resolve_sheet(&rconn, rid, false)?);
                }
                let (tid, tbl, meta, fl, sum) =
                    execute_union_to_temp(&rconn, &all, include_source_column)?;
                ("union", tid, tbl, meta, fl, sum)
            }
        };

        if guard.is_cancelled() {
            let _ = rconn.execute(&format!("DROP TABLE IF EXISTS {tv_tbl}"), []);
            return Err(AppError::cancelled());
        }

        let wconn = pool.write_lock()?;
        let headers_json = serde_json::to_string(&result_sheet.headers)?;
        let profiles_json = serde_json::to_string(&result_sheet.column_profiles)?;
        let flags_json = serde_json::to_string(&flags)?;
        let now = chrono::Utc::now().timestamp_millis();

        wconn.execute(
            "INSERT INTO temp_views (temp_sheet_id, parent_sheet_id, kind, physical_table, physical_meta_table, headers, column_profiles, companion_flags, row_count, has_display, has_formulas, created_at)
             VALUES (?, ?, ?, ?, NULL, ?, ?, ?, ?, FALSE, FALSE, ?)",
            duckdb::params![
                temp_id,
                left_sheet_id,
                kind_str,
                tv_tbl,
                headers_json,
                profiles_json,
                flags_json,
                result_sheet.row_count as i64,
                now
            ],
        )?;

        Ok(DiffOrJoinResponse {
            summary,
            result_sheet,
        })
    })
    .await
    .map_err(|e| AppError::db(format!("关联/合并线程异常：{e}")))?;

    match res {
        Ok(v) => {
            log_cmd_ok(
                "join_or_union_sheets",
                &tid_log,
                v.result_sheet.row_count,
                t0.elapsed().as_millis(),
            );
            Ok(v)
        }
        Err(e) => {
            log_cmd_err(
                "join_or_union_sheets",
                &tid_log,
                e.code.as_str(),
                t0.elapsed().as_millis(),
            );
            Err(e.to_payload())
        }
    }
}

#[tauri::command]
pub async fn query_chart_series(
    state: State<'_, AppState>,
    sheet_id: String,
    config: ChartQueryConfig,
    use_working_steps: Option<bool>,
    task_id: String,
) -> Result<ChartSeriesPayload, AppErrorPayload> {
    let pool = state.pool.clone();
    let tasks = state.tasks.clone();
    let res: AppResult<ChartSeriesPayload> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.read_conn()?;
        let guard = tasks.register_with_interrupt(&task_id, Some(conn.interrupt_handle()))?;
        let sheet = resolve_sheet(&conn, &sheet_id, use_working_steps.unwrap_or(false))?;
        guard.check_cancelled()?;
        query_chart_series_from_sheet(&conn, &sheet, &config)
    })
    .await
    .map_err(|e| AppError::db(format!("图表聚合线程异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

#[tauri::command]
pub async fn query_kpi_metrics(
    state: State<'_, AppState>,
    items: Vec<ReportKpiItem>,
    task_id: String,
) -> Result<KpiMetricsResponse, AppErrorPayload> {
    let pool = state.pool.clone();
    let tasks = state.tasks.clone();
    let res: AppResult<KpiMetricsResponse> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.read_conn()?;
        let guard = tasks.register_with_interrupt(&task_id, Some(conn.interrupt_handle()))?;
        let results = compute_kpi_metrics(&conn, &items, &guard)?;
        Ok(KpiMetricsResponse { results })
    })
    .await
    .map_err(|e| AppError::db(format!("KPI 计算线程异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}
