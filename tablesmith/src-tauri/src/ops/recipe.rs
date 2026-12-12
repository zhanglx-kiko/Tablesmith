use std::collections::HashSet;
use std::fs;
use std::path::Path;

use duckdb::Connection;

use crate::engine::schema::{
    MAX_COLUMNS, create_data_table_sql, create_meta_table_sql, resolve_sheet,
    resolve_step_snapshot, sheet_edits_table, sheet_meta_table, sheet_raw_table, table_exists,
    validate_physical_table_name,
};
use crate::error::{AppError, AppResult};
use crate::ops::clean_mask::{MaterializedSnapshot, describe_step_label, execute_non_pivot_step};
use crate::ops::expr_ast::validate_expression_against_headers;
use crate::ops::pivot::execute_pivot_step;
use crate::security::new_hex_id;
use crate::types::{
    CommitStepsResult, Recipe, RecipeStep, SaveResultSource, SheetMeta, SheetStepsState,
    StepSummary,
};

const MAX_RECIPE_BYTES: u64 = 5 * 1024 * 1024;

/// Read & strictly validate a `.tablesmith-steps.json` Recipe (`version: 1`, `<= 5 MB`).
pub fn read_and_validate_recipe_file(path: &Path) -> AppResult<Recipe> {
    let lower = path.to_string_lossy().to_ascii_lowercase();
    if !lower.ends_with(".tablesmith-steps.json") {
        return Err(AppError::invalid_input(
            "仅支持读取 .tablesmith-steps.json 步骤配方文件",
        ));
    }
    let meta = fs::metadata(path).map_err(|e| AppError::io(format!("无法读取步骤文件：{e}")))?;
    if meta.len() > MAX_RECIPE_BYTES {
        return Err(AppError::file_too_large("步骤配方文件超过 5 MB 大小上限"));
    }
    let raw =
        fs::read_to_string(path).map_err(|e| AppError::io(format!("读取步骤文件失败：{e}")))?;
    let recipe: Recipe = serde_json::from_str(&raw)
        .map_err(|e| AppError::invalid_input(format!("步骤配方 JSON 格式非法：{e}")))?;
    if recipe.version != 1 {
        return Err(AppError::invalid_input(format!(
            "不支持的步骤配方版本（{}），当前仅支持 version = 1",
            recipe.version
        )));
    }
    if recipe.steps.is_empty() {
        return Err(AppError::invalid_input("步骤配方不包含任何处理步骤"));
    }
    Ok(recipe)
}

/// Static full-chain column evolution preflight check (SDD §3.2 #28 & SRS §5.5.4).
/// Runs BEFORE executing any step so missing columns or duplicate names abort with ZERO mutation!
pub fn preflight_recipe_columns(initial_headers: &[String], steps: &[RecipeStep]) -> AppResult<()> {
    let mut cur_headers: Vec<String> = initial_headers.to_vec();

    let require_col = |headers: &[String], step_no: usize, col: &str| -> AppResult<()> {
        if !headers.iter().any(|h| h == col) {
            return Err(AppError::missing_column(format!(
                "第 {step_no} 步缺少所需列「{col}」"
            )));
        }
        Ok(())
    };

    for (idx, step) in steps.iter().enumerate() {
        let step_no = idx + 1;
        match step {
            RecipeStep::Trim { cols } | RecipeStep::Dedupe { cols } => {
                if let Some(list) = cols {
                    for c in list {
                        require_col(&cur_headers, step_no, c)?;
                    }
                }
            }
            RecipeStep::RemoveEmptyRows => {}
            RecipeStep::NormalizeNumbers { cols } | RecipeStep::NormalizeDates { cols } => {
                for c in cols {
                    require_col(&cur_headers, step_no, c)?;
                }
            }
            RecipeStep::UnifyVariants { col, .. }
            | RecipeStep::ReplaceText { col, .. }
            | RecipeStep::FillMissing { col, .. }
            | RecipeStep::Mask { col, .. } => {
                require_col(&cur_headers, step_no, col)?;
            }
            RecipeStep::SplitColumn {
                col,
                delimiter,
                new_cols,
            } => {
                require_col(&cur_headers, step_no, col)?;
                if delimiter.is_empty() || new_cols.len() < 2 || new_cols.len() > 32 {
                    return Err(AppError::invalid_input(format!(
                        "第 {step_no} 步拆分列参数不合法"
                    )));
                }
                let mut seen: HashSet<&str> = cur_headers.iter().map(String::as_str).collect();
                for nc in new_cols {
                    let t = nc.trim();
                    if t.is_empty() || !seen.insert(t) {
                        return Err(AppError::invalid_input(format!(
                            "第 {step_no} 步拆分新列名「{t}」为空或与现有列重名"
                        )));
                    }
                }
                if cur_headers.len() + new_cols.len() > MAX_COLUMNS {
                    return Err(AppError::invalid_input(format!(
                        "第 {step_no} 步拆分后总列数超过 {MAX_COLUMNS} 列上限"
                    )));
                }
                cur_headers.extend(new_cols.iter().map(|s| s.trim().to_string()));
            }
            RecipeStep::Filter { conditions, .. } => {
                if conditions.is_empty() || conditions.len() > 20 {
                    return Err(AppError::invalid_input(format!(
                        "第 {step_no} 步筛选条件数量须在 1~20 条之间"
                    )));
                }
                for cond in conditions {
                    require_col(&cur_headers, step_no, &cond.col)?;
                }
            }
            RecipeStep::ComputeExpr { new_col, expr } => {
                let t = new_col.trim();
                if t.is_empty() {
                    return Err(AppError::invalid_input(format!(
                        "第 {step_no} 步计算列名不能为空"
                    )));
                }
                if cur_headers.iter().any(|h| h == t) {
                    return Err(AppError::invalid_input(format!(
                        "第 {step_no} 步计算列名「{t}」与现有列重名"
                    )));
                }
                validate_expression_against_headers(expr, &cur_headers).map_err(|e| {
                    if e.message.contains("未找到名为") {
                        AppError::missing_column(format!("第 {step_no} 步：{}", e.message))
                    } else {
                        AppError::expression_error(
                            format!("第 {step_no} 步：{}", e.message),
                            e.detail,
                        )
                    }
                })?;
                cur_headers.push(t.to_string());
            }
            RecipeStep::DeleteColumns { cols } => {
                for c in cols {
                    require_col(&cur_headers, step_no, c)?;
                }
                let drop: HashSet<&str> = cols.iter().map(String::as_str).collect();
                cur_headers.retain(|h| !drop.contains(h.as_str()));
                if cur_headers.is_empty() {
                    return Err(AppError::invalid_input(format!(
                        "第 {step_no} 步不能删除全部列"
                    )));
                }
            }
            RecipeStep::Pivot { config } => {
                for rf in &config.row_fields {
                    require_col(&cur_headers, step_no, rf)?;
                }
                if let Some(ref cf) = config.col_field
                    && !cf.is_empty()
                {
                    require_col(&cur_headers, step_no, cf)?;
                }
                for m in &config.metrics {
                    require_col(&cur_headers, step_no, &m.value_field)?;
                }
                if let Some(ref pfs) = config.pre_filters {
                    for pf in pfs {
                        require_col(&cur_headers, step_no, &pf.col)?;
                    }
                }
                // After pivot, downstream column names depend on data values, so stop column simulation if pivot is last
                cur_headers = config.row_fields.clone();
            }
        }
    }
    Ok(())
}

pub fn get_sheet_steps_state(conn: &Connection, sheet_id: &str) -> AppResult<SheetStepsState> {
    let mut stmt = conn.prepare(
        "SELECT step_index, op_type, label, CAST(step_payload AS VARCHAR),
                CAST(headers AS VARCHAR), rows_before, rows_after
         FROM sheet_steps
         WHERE sheet_id = ?
         ORDER BY step_index ASC",
    )?;

    let mut steps = Vec::new();
    let base = resolve_sheet(conn, sheet_id, false)?;
    let mut prev_cols = base.headers.len();

    let rows_iter = stmt.query_map([sheet_id], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, i64>(5)?,
            r.get::<_, i64>(6)?,
        ))
    })?;

    for row in rows_iter {
        let (step_idx, op_type, label, payload_json, headers_json, rows_before, rows_after) = row?;
        let step: RecipeStep = serde_json::from_str(&payload_json)
            .map_err(|e| AppError::db(format!("反序列化步骤失败：{e}")))?;
        let headers: Vec<String> = serde_json::from_str(&headers_json).unwrap_or_default();
        let cols_after = headers.len();
        steps.push(StepSummary {
            step_index: step_idx.max(0) as usize,
            op_type,
            label,
            step,
            rows_before: rows_before.max(0) as u64,
            rows_after: rows_after.max(0) as u64,
            cols_before: prev_cols,
            cols_after,
        });
        prev_cols = cols_after;
    }

    let working = resolve_sheet(conn, sheet_id, !steps.is_empty())?;
    let pivot_source_step_index = if steps.last().is_some_and(|s| s.op_type == "pivot") {
        if steps.len() >= 2 {
            Some((steps.len() - 2) as i64)
        } else {
            None
        }
    } else {
        None
    };

    Ok(SheetStepsState {
        sheet_id: sheet_id.to_string(),
        steps,
        working_sheet_meta: working.to_sheet_meta(),
        pivot_source_step_index,
    })
}

fn drop_step_tables(conn: &Connection, snap_tbl: &str, snap_meta: Option<&str>) {
    if validate_physical_table_name(snap_tbl).is_ok() {
        let _ = conn.execute(&format!("DROP TABLE IF EXISTS {snap_tbl}"), []);
    }
    if let Some(mt) = snap_meta
        && validate_physical_table_name(mt).is_ok()
    {
        let _ = conn.execute(&format!("DROP TABLE IF EXISTS {mt}"), []);
    }
}

fn insert_step_row(
    conn: &Connection,
    sheet_id: &str,
    step_index: usize,
    step: &RecipeStep,
    rows_before: u64,
    snap: &MaterializedSnapshot,
) -> AppResult<()> {
    let (op_type, label) = describe_step_label(step);
    let step_payload =
        serde_json::to_string(step).map_err(|e| AppError::db(format!("序列化步骤失败：{e}")))?;
    let headers_json = serde_json::to_string(&snap.headers)
        .map_err(|e| AppError::db(format!("序列化步骤列名失败：{e}")))?;
    let profiles_json = serde_json::to_string(&snap.column_profiles)
        .map_err(|e| AppError::db(format!("序列化步骤列画像失败：{e}")))?;
    let flags_json = serde_json::to_string(&snap.companion_flags)
        .map_err(|e| AppError::db(format!("序列化步骤伴生标记失败：{e}")))?;
    let pivot_json = match &snap.pivot_col_meta {
        Some(p) => Some(
            serde_json::to_string(p)
                .map_err(|e| AppError::db(format!("序列化透视列元数据失败：{e}")))?,
        ),
        None => None,
    };

    conn.execute(
        "INSERT INTO sheet_steps (
            sheet_id, step_index, op_type, label, step_payload,
            snapshot_table, snapshot_meta_table, headers, column_profiles,
            companion_flags, pivot_col_meta, has_display, has_formulas,
            rows_before, rows_after
         ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        duckdb::params![
            sheet_id,
            step_index as i64,
            op_type,
            label,
            step_payload,
            snap.snapshot_table,
            snap.snapshot_meta_table,
            headers_json,
            profiles_json,
            flags_json,
            pivot_json,
            snap.has_display,
            snap.has_formulas,
            rows_before as i64,
            snap.rows_after as i64,
        ],
    )?;
    Ok(())
}

/// Apply one step onto a sheet's working step chain.
/// When `replace_last_pivot == true` and the last step is already a `pivot`, atomically replaces
/// the last step based on the pre-pivot snapshot (SRS §5.6.3 iterative pivot tuning!).
pub fn apply_step_to_sheet(
    conn: &Connection,
    sheet_id: &str,
    step: &RecipeStep,
    replace_last_pivot: bool,
) -> AppResult<SheetStepsState> {
    let existing = get_sheet_steps_state(conn, sheet_id)?;
    let replacing = replace_last_pivot
        && matches!(step, RecipeStep::Pivot { .. })
        && existing.steps.last().is_some_and(|s| s.op_type == "pivot");

    let (source_sheet, next_index, old_pivot_to_drop) = if replacing {
        let last_idx = existing.steps.len() - 1;
        let old_tbls: (String, Option<String>) = conn.query_row(
            "SELECT snapshot_table, snapshot_meta_table FROM sheet_steps WHERE sheet_id = ? AND step_index = ?",
            duckdb::params![sheet_id, last_idx as i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let prev_idx = if last_idx >= 1 {
            Some((last_idx - 1) as i64)
        } else {
            None
        };
        let src = resolve_step_snapshot(conn, sheet_id, prev_idx)?;
        (src, last_idx, Some(old_tbls))
    } else {
        let src = resolve_sheet(conn, sheet_id, !existing.steps.is_empty())?;
        (src, existing.steps.len(), None)
    };

    let rows_before = source_sheet.row_count;
    let snap = match step {
        RecipeStep::Pivot { config } => execute_pivot_step(conn, &source_sheet, config)?,
        other => execute_non_pivot_step(conn, &source_sheet, other)?,
    };

    if let Some((old_t, old_m)) = old_pivot_to_drop {
        conn.execute(
            "DELETE FROM sheet_steps WHERE sheet_id = ? AND step_index = ?",
            duckdb::params![sheet_id, next_index as i64],
        )?;
        drop_step_tables(conn, &old_t, old_m.as_deref());
    }

    if let Err(e) = insert_step_row(conn, sheet_id, next_index, step, rows_before, &snap) {
        drop_step_tables(
            conn,
            &snap.snapshot_table,
            snap.snapshot_meta_table.as_deref(),
        );
        return Err(e);
    }

    get_sheet_steps_state(conn, sheet_id)
}

pub fn undo_last_step(conn: &Connection, sheet_id: &str) -> AppResult<SheetStepsState> {
    let last: Option<(i64, String, Option<String>)> = conn
        .query_row(
            "SELECT step_index, snapshot_table, snapshot_meta_table FROM sheet_steps WHERE sheet_id = ? ORDER BY step_index DESC LIMIT 1",
            [sheet_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .ok();

    if let Some((idx, tbl, meta)) = last {
        conn.execute(
            "DELETE FROM sheet_steps WHERE sheet_id = ? AND step_index = ?",
            duckdb::params![sheet_id, idx],
        )?;
        drop_step_tables(conn, &tbl, meta.as_deref());
    }
    get_sheet_steps_state(conn, sheet_id)
}

pub fn reset_all_steps(conn: &Connection, sheet_id: &str) -> AppResult<SheetStepsState> {
    let mut stmt = conn.prepare(
        "SELECT snapshot_table, snapshot_meta_table FROM sheet_steps WHERE sheet_id = ?",
    )?;
    let list: Vec<(String, Option<String>)> = stmt
        .query_map([sheet_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .filter_map(Result::ok)
        .collect();
    conn.execute("DELETE FROM sheet_steps WHERE sheet_id = ?", [sheet_id])?;
    for (t, m) in list {
        drop_step_tables(conn, &t, m.as_deref());
    }
    get_sheet_steps_state(conn, sheet_id)
}

/// Overwrite base sheet with latest working step snapshot, clearing `e_` edits and `sheet_steps` (SDD §3.2 #26).
pub fn commit_working_steps(conn: &Connection, sheet_id: &str) -> AppResult<CommitStepsResult> {
    let working = resolve_sheet(conn, sheet_id, true)?;
    if working.step_count == 0 {
        return Err(AppError::invalid_input(
            "当前工作表没有可覆盖提交的处理步骤",
        ));
    }

    let raw_tbl = sheet_raw_table(sheet_id)?;
    let meta_tbl = sheet_meta_table(sheet_id)?;
    let edits_tbl = sheet_edits_table(sheet_id)?;

    // Gather all step snapshot tables to drop after copy
    let mut stmt = conn.prepare(
        "SELECT snapshot_table, snapshot_meta_table FROM sheet_steps WHERE sheet_id = ?",
    )?;
    let step_tables: Vec<(String, Option<String>)> = stmt
        .query_map([sheet_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .filter_map(Result::ok)
        .collect();

    let tmp_raw = format!("s_{}", new_hex_id());
    conn.execute_batch(&format!(
        "CREATE TABLE {tmp_raw} AS SELECT * FROM {};",
        working.physical_table
    ))?;

    let tmp_meta = if let Some(ref wm) = working.meta_table {
        let tm = format!("m_{}", new_hex_id());
        conn.execute_batch(&format!("CREATE TABLE {tm} AS SELECT * FROM {wm};"))?;
        Some(tm)
    } else {
        None
    };

    // Atomic replacement
    conn.execute_batch(&format!("DROP TABLE IF EXISTS {raw_tbl};"))?;
    conn.execute_batch(&format!("ALTER TABLE {tmp_raw} RENAME TO {raw_tbl};"))?;

    conn.execute_batch(&format!("DROP TABLE IF EXISTS {meta_tbl};"))?;
    if let Some(tm) = tmp_meta {
        conn.execute_batch(&format!("ALTER TABLE {tm} RENAME TO {meta_tbl};"))?;
    }

    // Clear old row-id based edits and step chain
    conn.execute_batch(&format!("DROP TABLE IF EXISTS {edits_tbl};"))?;
    conn.execute("DELETE FROM sheet_steps WHERE sheet_id = ?", [sheet_id])?;
    for (t, m) in step_tables {
        drop_step_tables(conn, &t, m.as_deref());
    }

    let headers_json = serde_json::to_string(&working.headers)?;
    let profiles_json = serde_json::to_string(&working.column_profiles)?;
    let flags_json = serde_json::to_string(&working.companion_flags)?;

    conn.execute(
        "UPDATE sheets SET headers = ?, column_profiles = ?, companion_flags = ?, pivot_col_meta = NULL, row_count = ?, has_display = ?, has_formulas = ? WHERE sheet_id = ?",
        duckdb::params![
            headers_json,
            profiles_json,
            flags_json,
            working.row_count as i64,
            working.has_display,
            working.has_formulas,
            sheet_id,
        ],
    )?;

    let committed = resolve_sheet(conn, sheet_id, false)?;
    Ok(CommitStepsResult {
        committed_sheet_meta: committed.to_sheet_meta(),
    })
}

/// Replay a recipe sequence onto `sheet_id` after zero-mutation static column preflight.
pub fn replay_recipe_steps(
    conn: &Connection,
    sheet_id: &str,
    steps: &[RecipeStep],
) -> AppResult<SheetStepsState> {
    if steps.is_empty() {
        return Err(AppError::invalid_input("重放步骤列表不能为空"));
    }
    let current = resolve_sheet(conn, sheet_id, true)?;
    preflight_recipe_columns(&current.headers, steps)?;

    for step in steps {
        apply_step_to_sheet(conn, sheet_id, step, false)?;
    }
    get_sheet_steps_state(conn, sheet_id)
}

/// Step-replay linkage after any base-sheet controlled cell edit / undo / redo / restore / clear (SDD §3.2 #15-19).
/// Replays existing `sheet_steps` sequentially from the updated base sheet.
/// If step `k` fails, retains `0..k`, drops `>= k` invalid snapshots, and returns `Some(warning)`
/// WITHOUT ever rolling back the base cell edit!
pub fn refresh_steps_after_edit(
    conn: &Connection,
    sheet_id: &str,
) -> AppResult<(usize, Option<String>)> {
    let existing = get_sheet_steps_state(conn, sheet_id)?;
    if existing.steps.is_empty() {
        return Ok((0, None));
    }
    let saved_steps: Vec<RecipeStep> = existing.steps.into_iter().map(|s| s.step).collect();
    reset_all_steps(conn, sheet_id)?;

    let mut applied_count = 0usize;
    for (idx, step) in saved_steps.iter().enumerate() {
        match apply_step_to_sheet(conn, sheet_id, step, false) {
            Ok(_) => applied_count += 1,
            Err(err) => {
                let warn = format!(
                    "受控纠错已保存，但自动刷新加工步骤链至第 {} 步时失效（{}），已保留前 {} 步有效快照并截断后续失效步骤",
                    idx + 1,
                    err.message,
                    applied_count
                );
                return Ok((applied_count, Some(warn)));
            }
        }
    }
    Ok((applied_count, None))
}

/// Deep-copy a temporary view or working steps snapshot into a permanent static sheet under `target_dataset_id`.
pub fn save_source_as_sheet(
    conn: &Connection,
    source: &SaveResultSource,
    target_dataset_id: &str,
    raw_sheet_name: &str,
) -> AppResult<SheetMeta> {
    let resolved = match source {
        SaveResultSource::Temp { temp_sheet_id } => resolve_sheet(conn, temp_sheet_id, false)?,
        SaveResultSource::WorkingSteps { sheet_id } => resolve_sheet(conn, sheet_id, true)?,
    };

    // Deduplicate sheet name inside target dataset
    let existing_names: HashSet<String> = {
        let mut stmt = conn.prepare("SELECT name FROM sheets WHERE dataset_id = ?")?;
        stmt.query_map([target_dataset_id], |r| r.get::<_, String>(0))?
            .filter_map(Result::ok)
            .collect()
    };
    let base_name = raw_sheet_name.trim();
    let base_name = if base_name.is_empty() {
        "新工作表"
    } else {
        base_name
    };
    let mut final_name = base_name.to_string();
    let mut n = 2usize;
    while existing_names.contains(&final_name) {
        final_name = format!("{base_name}_{n}");
        n += 1;
    }

    let max_ord: i32 = conn
        .query_row(
            "SELECT COALESCE(MAX(ordinal), -1) FROM sheets WHERE dataset_id = ?",
            [target_dataset_id],
            |r| r.get(0),
        )
        .unwrap_or(-1);

    let new_sheet_id = new_hex_id();
    let new_raw = sheet_raw_table(&new_sheet_id)?;
    let ddl = create_data_table_sql(
        &new_raw,
        &resolved.companion_flags,
        resolved.has_total_row_col,
    )?;
    conn.execute_batch(&ddl)?;
    conn.execute_batch(&format!(
        "INSERT INTO {new_raw} SELECT * FROM {};",
        resolved.physical_table
    ))?;

    let mut has_display = resolved.has_display;
    let mut has_formulas = resolved.has_formulas;
    if let Some(ref sm) = resolved.meta_table {
        if table_exists(conn, sm)? {
            let new_meta = sheet_meta_table(&new_sheet_id)?;
            conn.execute_batch(&create_meta_table_sql(&new_meta)?)?;
            conn.execute_batch(&format!("INSERT INTO {new_meta} SELECT * FROM {sm};"))?;
        } else {
            has_display = false;
            has_formulas = false;
        }
    } else {
        has_display = false;
        has_formulas = false;
    }

    let headers_json = serde_json::to_string(&resolved.headers)?;
    let profiles_json = serde_json::to_string(&resolved.column_profiles)?;
    let flags_json = serde_json::to_string(&resolved.companion_flags)?;

    // Note: saved static sheet intentionally clears `pivot_col_meta` to detach drill-down binding (SDD §3.2 #30)
    conn.execute(
        "INSERT INTO sheets (sheet_id, dataset_id, name, ordinal, headers, column_profiles, companion_flags, pivot_col_meta, row_count, has_display, has_formulas)
         VALUES (?, ?, ?, ?, ?, ?, ?, NULL, ?, ?, ?)",
        duckdb::params![
            new_sheet_id,
            target_dataset_id,
            final_name,
            max_ord + 1,
            headers_json,
            profiles_json,
            flags_json,
            resolved.row_count as i64,
            has_display,
            has_formulas,
        ],
    )?;

    Ok(SheetMeta {
        sheet_id: new_sheet_id,
        name: final_name,
        headers: resolved.headers,
        row_count: resolved.row_count,
        column_profiles: resolved.column_profiles,
        has_display,
        has_formulas,
        edit_count: 0,
        step_count: 0,
        pivot_cols: None,
    })
}
