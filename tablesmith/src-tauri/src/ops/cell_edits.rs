use duckdb::Connection;

use crate::engine::schema::{
    MAX_CELL_BYTES, count_active_edits, ensure_edits_table, resolve_sheet, sheet_edits_table,
    sheet_raw_table, table_exists,
};
use crate::error::{AppError, AppResult};
use crate::ops::numeric_date::{parse_date_cell, parse_numeric_cell};
use crate::ops::recipe::refresh_steps_after_edit;
use crate::types::{
    ApplyCellEditResponse, CellEditActionResult, CellEditRecord, ClearEditsResponse,
    RedoCellEditResponse, RestoreCellResponse, UndoCellEditResponse,
};

fn next_edit_id(conn: &Connection, edits_tbl: &str) -> AppResult<i64> {
    let max_id: i64 = conn.query_row(
        &format!("SELECT COALESCE(MAX(edit_id), 0) FROM {edits_tbl}"),
        [],
        |r| r.get(0),
    )?;
    Ok(max_id + 1)
}

/// Apply a controlled cell edit with strict 3-state machine (`active` / `undone` / `discarded`)
/// and automatic step-replay refresh (SDD §3.2 #15).
pub fn apply_cell_edit_op(
    conn: &Connection,
    sheet_id: &str,
    row_id: i64,
    col_idx: usize,
    new_value: &str,
) -> AppResult<ApplyCellEditResponse> {
    if new_value.len() > MAX_CELL_BYTES {
        return Err(AppError::invalid_input("单元格文本超过 1 MB 安全上限"));
    }
    let sheet = resolve_sheet(conn, sheet_id, false)?;
    if sheet.is_temp {
        return Err(AppError::invalid_input("临时结果视图不支持直接单元格编辑"));
    }
    if col_idx >= sheet.headers.len() || row_id < 0 || (row_id as u64) >= sheet.row_count {
        return Err(AppError::invalid_input("编辑的单元格坐标越界"));
    }

    let raw_tbl = sheet_raw_table(sheet_id)?;
    let edits_tbl = ensure_edits_table(conn, sheet_id)?;

    let orig_val: String = conn.query_row(
        &format!("SELECT c_{col_idx} FROM {raw_tbl} WHERE __row_id = ?"),
        [row_id],
        |r| r.get(0),
    )?;

    let cur_val: String = conn
        .query_row(
            &format!(
                "SELECT new_value FROM {edits_tbl} WHERE status = 'active' AND row_id = ? AND col_idx = ? ORDER BY edit_id DESC LIMIT 1"
            ),
            duckdb::params![row_id, col_idx as i32],
            |r| r.get(0),
        )
        .unwrap_or_else(|_| orig_val.clone());

    if cur_val == new_value {
        let edit_count = count_active_edits(conn, sheet_id)?;
        return Ok(ApplyCellEditResponse {
            edit: None,
            edit_count,
            step_count: sheet.step_count,
            step_replay_warning: None,
        });
    }

    // Independent edit transaction: discard undone redo stack, insert new `active` edit
    let edit_id = next_edit_id(conn, &edits_tbl)?;
    let now = chrono::Utc::now().timestamp_millis();
    let new_num = parse_numeric_cell(new_value);
    let new_date = parse_date_cell(new_value);

    conn.execute_batch("BEGIN TRANSACTION;")?;
    let tx_res = (|| -> AppResult<()> {
        conn.execute(
            &format!("UPDATE {edits_tbl} SET status = 'discarded' WHERE status = 'undone'"),
            [],
        )?;
        conn.execute(
            &format!(
                "INSERT INTO {edits_tbl} (edit_id, row_id, col_idx, old_value, new_value, new_num, new_date, edited_at, status)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'active')"
            ),
            duckdb::params![
                edit_id,
                row_id,
                col_idx as i32,
                cur_val,
                new_value,
                new_num,
                new_date,
                now
            ],
        )?;
        Ok(())
    })();

    if let Err(e) = tx_res {
        let _ = conn.execute_batch("ROLLBACK;");
        return Err(e);
    }
    conn.execute_batch("COMMIT;")?;

    let edit_count = count_active_edits(conn, sheet_id)?;
    let (step_count, step_replay_warning) = refresh_steps_after_edit(conn, sheet_id)?;

    Ok(ApplyCellEditResponse {
        edit: Some(CellEditActionResult {
            edit_id,
            row_id,
            col_idx,
            old_value: cur_val,
            new_value: new_value.to_string(),
            edited_at: now,
        }),
        edit_count,
        step_count,
        step_replay_warning,
    })
}

pub fn undo_cell_edit_op(conn: &Connection, sheet_id: &str) -> AppResult<UndoCellEditResponse> {
    let edits_tbl = sheet_edits_table(sheet_id)?;
    if !table_exists(conn, &edits_tbl)? {
        let sheet = resolve_sheet(conn, sheet_id, false)?;
        return Ok(UndoCellEditResponse {
            undone_edit: None,
            edit_count: 0,
            step_count: sheet.step_count,
            step_replay_warning: None,
        });
    }

    let latest: Option<(i64, i64, i32, String, String, i64)> = conn
        .query_row(
            &format!(
                "SELECT edit_id, row_id, col_idx, old_value, new_value, edited_at
                 FROM {edits_tbl} WHERE status = 'active' ORDER BY edit_id DESC LIMIT 1"
            ),
            [],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .ok();

    let Some((edit_id, row_id, col_idx, old_value, new_value, edited_at)) = latest else {
        let sheet = resolve_sheet(conn, sheet_id, false)?;
        return Ok(UndoCellEditResponse {
            undone_edit: None,
            edit_count: 0,
            step_count: sheet.step_count,
            step_replay_warning: None,
        });
    };

    conn.execute(
        &format!("UPDATE {edits_tbl} SET status = 'undone' WHERE edit_id = ?"),
        [edit_id],
    )?;

    let edit_count = count_active_edits(conn, sheet_id)?;
    let (step_count, step_replay_warning) = refresh_steps_after_edit(conn, sheet_id)?;

    Ok(UndoCellEditResponse {
        undone_edit: Some(CellEditActionResult {
            edit_id,
            row_id,
            col_idx: col_idx as usize,
            old_value,
            new_value,
            edited_at,
        }),
        edit_count,
        step_count,
        step_replay_warning,
    })
}

pub fn redo_cell_edit_op(conn: &Connection, sheet_id: &str) -> AppResult<RedoCellEditResponse> {
    let edits_tbl = sheet_edits_table(sheet_id)?;
    if !table_exists(conn, &edits_tbl)? {
        let sheet = resolve_sheet(conn, sheet_id, false)?;
        return Ok(RedoCellEditResponse {
            redone_edit: None,
            edit_count: 0,
            step_count: sheet.step_count,
            step_replay_warning: None,
        });
    }

    let earliest: Option<(i64, i64, i32, String, String, i64)> = conn
        .query_row(
            &format!(
                "SELECT edit_id, row_id, col_idx, old_value, new_value, edited_at
                 FROM {edits_tbl} WHERE status = 'undone' ORDER BY edit_id ASC LIMIT 1"
            ),
            [],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .ok();

    let Some((edit_id, row_id, col_idx, old_value, new_value, edited_at)) = earliest else {
        let edit_count = count_active_edits(conn, sheet_id)?;
        let sheet = resolve_sheet(conn, sheet_id, false)?;
        return Ok(RedoCellEditResponse {
            redone_edit: None,
            edit_count,
            step_count: sheet.step_count,
            step_replay_warning: None,
        });
    };

    conn.execute(
        &format!("UPDATE {edits_tbl} SET status = 'active' WHERE edit_id = ?"),
        [edit_id],
    )?;

    let edit_count = count_active_edits(conn, sheet_id)?;
    let (step_count, step_replay_warning) = refresh_steps_after_edit(conn, sheet_id)?;

    Ok(RedoCellEditResponse {
        redone_edit: Some(CellEditActionResult {
            edit_id,
            row_id,
            col_idx: col_idx as usize,
            old_value,
            new_value,
            edited_at,
        }),
        edit_count,
        step_count,
        step_replay_warning,
    })
}

pub fn restore_cell_original_op(
    conn: &Connection,
    sheet_id: &str,
    row_id: i64,
    col_idx: usize,
) -> AppResult<RestoreCellResponse> {
    let edits_tbl = sheet_edits_table(sheet_id)?;
    if !table_exists(conn, &edits_tbl)? {
        let sheet = resolve_sheet(conn, sheet_id, false)?;
        return Ok(RestoreCellResponse {
            restored_count: 0,
            edit_count: 0,
            step_count: sheet.step_count,
            step_replay_warning: None,
        });
    }

    let restored = conn.execute(
        &format!(
            "UPDATE {edits_tbl} SET status = 'discarded'
             WHERE status IN ('active', 'undone') AND row_id = ? AND col_idx = ?"
        ),
        duckdb::params![row_id, col_idx as i32],
    )?;

    let edit_count = count_active_edits(conn, sheet_id)?;
    let (step_count, step_replay_warning) = refresh_steps_after_edit(conn, sheet_id)?;

    Ok(RestoreCellResponse {
        restored_count: restored as u64,
        edit_count,
        step_count,
        step_replay_warning,
    })
}

pub fn clear_all_cell_edits_op(conn: &Connection, sheet_id: &str) -> AppResult<ClearEditsResponse> {
    let edits_tbl = sheet_edits_table(sheet_id)?;
    if !table_exists(conn, &edits_tbl)? {
        let sheet = resolve_sheet(conn, sheet_id, false)?;
        return Ok(ClearEditsResponse {
            cleared_count: 0,
            step_count: sheet.step_count,
            step_replay_warning: None,
        });
    }

    let cleared = count_active_edits(conn, sheet_id)?;
    conn.execute(
        &format!(
            "UPDATE {edits_tbl} SET status = 'discarded' WHERE status IN ('active', 'undone')"
        ),
        [],
    )?;

    let (step_count, step_replay_warning) = refresh_steps_after_edit(conn, sheet_id)?;

    Ok(ClearEditsResponse {
        cleared_count: cleared,
        step_count,
        step_replay_warning,
    })
}

pub fn list_cell_edits_op(conn: &Connection, sheet_id: &str) -> AppResult<Vec<CellEditRecord>> {
    let sheet = resolve_sheet(conn, sheet_id, false)?;
    let edits_tbl = sheet_edits_table(sheet_id)?;
    if !table_exists(conn, &edits_tbl)? {
        return Ok(Vec::new());
    }
    let raw_tbl = sheet_raw_table(sheet_id)?;

    let mut stmt = conn.prepare(&format!(
        "SELECT row_id, col_idx,
                arg_max(new_value, edit_id) AS cur_val,
                MAX(edit_id) AS last_edit_id,
                MAX(edited_at) AS edited_at
         FROM {edits_tbl}
         WHERE status = 'active'
         GROUP BY row_id, col_idx
         ORDER BY edited_at DESC, last_edit_id DESC"
    ))?;

    let rows: Vec<(i64, i32, String, i64, i64)> = stmt
        .query_map([], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .filter_map(Result::ok)
        .collect();

    let mut out = Vec::with_capacity(rows.len());
    for (row_id, col_idx_i32, current_value, last_edit_id, edited_at) in rows {
        let col_idx = col_idx_i32 as usize;
        let header = sheet
            .headers
            .get(col_idx)
            .cloned()
            .unwrap_or_else(|| format!("列{}", col_idx + 1));
        let original_value: String = conn
            .query_row(
                &format!("SELECT c_{col_idx} FROM {raw_tbl} WHERE __row_id = ?"),
                [row_id],
                |r| r.get(0),
            )
            .unwrap_or_default();
        out.push(CellEditRecord {
            row_id,
            col_idx,
            header,
            original_value,
            current_value,
            last_edit_id,
            edited_at,
        });
    }
    Ok(out)
}
