use std::time::Instant;

use tauri::State;

use crate::commands::AppState;
use crate::engine::ingest::load_workspace_snapshot;
use crate::engine::schema::{
    sheet_edits_table, sheet_meta_table, sheet_raw_table, validate_physical_table_name,
};
use crate::error::{AppError, AppErrorPayload, AppResult};
use crate::logging::{log_cmd_err, log_cmd_ok};
use crate::security::is_valid_hex_id;
use crate::types::{WorkspaceBytesResult, WorkspaceSnapshot};

#[tauri::command]
pub async fn workspace_init(
    state: State<'_, AppState>,
) -> Result<WorkspaceSnapshot, AppErrorPayload> {
    let t0 = Instant::now();
    let pool = state.pool.clone();
    let res: AppResult<WorkspaceSnapshot> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.write_lock()?;
        load_workspace_snapshot(&pool, &conn)
    })
    .await
    .map_err(|e| AppError::db(format!("初始化任务异常：{e}")))?;

    match res {
        Ok(snap) => {
            log_cmd_ok(
                "workspace_init",
                "-",
                snap.datasets.len() as u64,
                t0.elapsed().as_millis(),
            );
            Ok(snap)
        }
        Err(e) => {
            log_cmd_err(
                "workspace_init",
                "-",
                e.code.as_str(),
                t0.elapsed().as_millis(),
            );
            Err(e.to_payload())
        }
    }
}

#[tauri::command]
pub async fn workspace_set_active(
    state: State<'_, AppState>,
    active_dataset_index: usize,
    active_sheet_index: usize,
) -> Result<(), AppErrorPayload> {
    let pool = state.pool.clone();
    let res: AppResult<()> = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool.write_lock()?;
        let now = chrono::Utc::now().timestamp_millis();
        conn.execute(
            "UPDATE workspace_meta SET active_dataset_index = ?, active_sheet_index = ?, updated_at = ?",
            duckdb::params![active_dataset_index as i64, active_sheet_index as i64, now],
        )?;
        Ok(())
    })
    .await
    .map_err(|e| AppError::db(format!("更新激活状态异常：{e}")))?;

    res.map_err(|e| e.to_payload())
}

#[tauri::command]
pub async fn dataset_remove(
    state: State<'_, AppState>,
    dataset_id: String,
) -> Result<WorkspaceBytesResult, AppErrorPayload> {
    let t0 = Instant::now();
    let pool = state.pool.clone();
    let res: AppResult<WorkspaceBytesResult> = tauri::async_runtime::spawn_blocking(move || {
        if !is_valid_hex_id(&dataset_id) {
            return Err(AppError::invalid_input("无效的数据源 ID"));
        }
        let conn = pool.write_lock()?;

        let sheet_rows: Vec<(String, i64)> = {
            let mut stmt = conn.prepare("SELECT sheet_id, row_count FROM sheets WHERE dataset_id = ?")?;
            stmt.query_map([&dataset_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .filter_map(Result::ok)
                .collect()
        };

        let mut freed_rows = 0u64;
        for (sid, rcnt) in &sheet_rows {
            freed_rows += (*rcnt).max(0) as u64;

            // Drop all working step snapshot tables for this sheet
            let step_tbls: Vec<(String, Option<String>)> = {
                let mut stmt = conn.prepare(
                    "SELECT snapshot_table, snapshot_meta_table FROM sheet_steps WHERE sheet_id = ?",
                )?;
                stmt.query_map([sid], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .filter_map(Result::ok)
                    .collect()
            };
            conn.execute("DELETE FROM sheet_steps WHERE sheet_id = ?", [sid])?;
            for (st, sm) in step_tbls {
                if validate_physical_table_name(&st).is_ok() {
                    let _ = conn.execute(&format!("DROP TABLE IF EXISTS {st}"), []);
                }
                if let Some(m) = sm
                    && validate_physical_table_name(&m).is_ok() {
                        let _ = conn.execute(&format!("DROP TABLE IF EXISTS {m}"), []);
                    }
            }

            // Drop associated temp views
            let tv_rows: Vec<(String, String, Option<String>)> = {
                let mut stmt = conn.prepare(
                    "SELECT temp_sheet_id, physical_table, physical_meta_table FROM temp_views WHERE parent_sheet_id = ?",
                )?;
                stmt.query_map([sid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .filter_map(Result::ok)
                    .collect()
            };
            for (tid, pt, pm) in tv_rows {
                if validate_physical_table_name(&pt).is_ok() {
                    let _ = conn.execute(&format!("DROP TABLE IF EXISTS {pt}"), []);
                }
                if let Some(m) = pm
                    && validate_physical_table_name(&m).is_ok() {
                        let _ = conn.execute(&format!("DROP TABLE IF EXISTS {m}"), []);
                    }
                let _ = conn.execute("DELETE FROM temp_views WHERE temp_sheet_id = ?", [tid]);
            }

            if let Ok(rt) = sheet_raw_table(sid) {
                let _ = conn.execute(&format!("DROP TABLE IF EXISTS {rt}"), []);
            }
            if let Ok(mt) = sheet_meta_table(sid) {
                let _ = conn.execute(&format!("DROP TABLE IF EXISTS {mt}"), []);
            }
            if let Ok(et) = sheet_edits_table(sid) {
                let _ = conn.execute(&format!("DROP TABLE IF EXISTS {et}"), []);
            }
        }

        conn.execute("DELETE FROM sheets WHERE dataset_id = ?", [&dataset_id])?;
        conn.execute("DELETE FROM datasets WHERE dataset_id = ?", [&dataset_id])?;
        pool.record_freed_rows(&conn, freed_rows);

        Ok(WorkspaceBytesResult {
            workspace_bytes: pool.workspace_bytes(),
        })
    })
    .await
    .map_err(|e| AppError::db(format!("移除数据源任务异常：{e}")))?;

    match res {
        Ok(v) => {
            log_cmd_ok("dataset_remove", "-", 0, t0.elapsed().as_millis());
            Ok(v)
        }
        Err(e) => {
            log_cmd_err(
                "dataset_remove",
                "-",
                e.code.as_str(),
                t0.elapsed().as_millis(),
            );
            Err(e.to_payload())
        }
    }
}

#[tauri::command]
pub async fn workspace_vacuum(
    state: State<'_, AppState>,
) -> Result<WorkspaceBytesResult, AppErrorPayload> {
    let t0 = Instant::now();
    let pool = state.pool.clone();
    let res: AppResult<WorkspaceBytesResult> = tauri::async_runtime::spawn_blocking(move || {
        let bytes = pool.vacuum()?;
        Ok(WorkspaceBytesResult {
            workspace_bytes: bytes,
        })
    })
    .await
    .map_err(|e| AppError::db(format!("空间整理任务异常：{e}")))?;

    match res {
        Ok(v) => {
            log_cmd_ok("workspace_vacuum", "-", 0, t0.elapsed().as_millis());
            Ok(v)
        }
        Err(e) => {
            log_cmd_err(
                "workspace_vacuum",
                "-",
                e.code.as_str(),
                t0.elapsed().as_millis(),
            );
            Err(e.to_payload())
        }
    }
}
