use tauri::State;

use crate::commands::AppState;
use crate::engine::query_builder::{
    copy_range, query_distinct_values, query_page, search_in_sheet,
};
use crate::engine::schema::resolve_sheet;
use crate::error::{AppError, AppErrorPayload, AppResult};
use crate::types::{
    CellRange, ColumnFilterSpec, CopyRangeResult, DistinctValuesResult, QueryPageResult,
    SearchResult, SortSpec, ValueMode,
};

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn query_sheet_page(
    state: State<'_, AppState>,
    sheet_id: String,
    start_row: u64,
    end_row: u64,
    sort_model: Vec<SortSpec>,
    filter_model: Vec<ColumnFilterSpec>,
    value_mode: ValueMode,
    use_working_steps: Option<bool>,
    task_id: String,
) -> Result<QueryPageResult, AppErrorPayload> {
    let pool = state.pool.clone();
    let tasks = state.tasks.clone();
    let res: AppResult<QueryPageResult> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.read_conn()?;
        let guard = tasks.register_with_interrupt(&task_id, Some(conn.interrupt_handle()))?;
        let sheet = resolve_sheet(&conn, &sheet_id, use_working_steps.unwrap_or(false))?;
        guard.check_cancelled()?;
        query_page(
            &conn,
            &sheet,
            start_row,
            end_row,
            &sort_model,
            &filter_model,
            value_mode,
        )
    })
    .await
    .map_err(|e| AppError::db(format!("分页查询线程异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn query_column_distinct_values(
    state: State<'_, AppState>,
    sheet_id: String,
    col_idx: usize,
    search: Option<String>,
    limit: usize,
    value_mode: ValueMode,
    use_working_steps: Option<bool>,
    task_id: String,
) -> Result<DistinctValuesResult, AppErrorPayload> {
    let pool = state.pool.clone();
    let tasks = state.tasks.clone();
    let res: AppResult<DistinctValuesResult> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.read_conn()?;
        let guard = tasks.register_with_interrupt(&task_id, Some(conn.interrupt_handle()))?;
        let sheet = resolve_sheet(&conn, &sheet_id, use_working_steps.unwrap_or(false))?;
        guard.check_cancelled()?;
        query_distinct_values(
            &conn,
            &sheet,
            col_idx,
            search.as_deref(),
            limit,
            value_mode,
        )
    })
    .await
    .map_err(|e| AppError::db(format!("列去重查询异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn search_sheet(
    state: State<'_, AppState>,
    sheet_id: String,
    query: String,
    col_idx: Option<usize>,
    case_sensitive: bool,
    exact: bool,
    sort_model: Vec<SortSpec>,
    filter_model: Vec<ColumnFilterSpec>,
    filter_value_mode: ValueMode,
    search_value_mode: ValueMode,
    use_working_steps: Option<bool>,
    limit: usize,
    task_id: String,
) -> Result<SearchResult, AppErrorPayload> {
    let pool = state.pool.clone();
    let tasks = state.tasks.clone();
    let res: AppResult<SearchResult> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.read_conn()?;
        let guard = tasks.register_with_interrupt(&task_id, Some(conn.interrupt_handle()))?;
        let sheet = resolve_sheet(&conn, &sheet_id, use_working_steps.unwrap_or(false))?;
        guard.check_cancelled()?;
        search_in_sheet(
            &conn,
            &sheet,
            &query,
            col_idx,
            case_sensitive,
            exact,
            &sort_model,
            &filter_model,
            filter_value_mode,
            search_value_mode,
            limit,
        )
    })
    .await
    .map_err(|e| AppError::db(format!("表内搜索线程异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn copy_sheet_range(
    state: State<'_, AppState>,
    sheet_id: String,
    range: CellRange,
    col_indices: Vec<usize>,
    sort_model: Vec<SortSpec>,
    filter_model: Vec<ColumnFilterSpec>,
    value_mode: ValueMode,
    include_headers: bool,
    stats_only: Option<bool>,
    use_working_steps: Option<bool>,
    task_id: String,
) -> Result<CopyRangeResult, AppErrorPayload> {
    let pool = state.pool.clone();
    let tasks = state.tasks.clone();
    let res: AppResult<CopyRangeResult> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.read_conn()?;
        let guard = tasks.register_with_interrupt(&task_id, Some(conn.interrupt_handle()))?;
        let sheet = resolve_sheet(&conn, &sheet_id, use_working_steps.unwrap_or(false))?;
        guard.check_cancelled()?;
        copy_range(
            &conn,
            &sheet,
            &range,
            &col_indices,
            &sort_model,
            &filter_model,
            value_mode,
            include_headers,
            stats_only.unwrap_or(false),
        )
    })
    .await
    .map_err(|e| AppError::db(format!("选区统计与复制异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}
