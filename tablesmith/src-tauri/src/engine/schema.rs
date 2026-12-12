use duckdb::Connection;
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::security::is_valid_hex_id;
use crate::types::{ColumnProfile, CompanionFlags, PivotColDescriptor, SheetMeta};

pub const MAX_COLUMNS: usize = 1_024;
pub const MAX_ROWS: u64 = 5_000_000;
pub const MAX_CELL_BYTES: usize = 1024 * 1024;
pub const CURRENT_SCHEMA_VERSION: i32 = 1;

pub struct SchemaMigration {
    pub from_version: i32,
    pub to_version: i32,
    pub description: &'static str,
    pub apply: fn(&Connection) -> AppResult<()>,
}

/// Ordered workspace schema migration registry (V1.0 baseline = v1; future versions append v1->v2, v2->v3).
pub const WORKSPACE_MIGRATIONS: &[SchemaMigration] = &[];

#[derive(Debug, Clone)]
pub struct ResolvedSheet {
    pub sheet_id: String,
    pub name: String,
    pub physical_table: String,
    pub meta_table: Option<String>,
    pub edits_table: Option<String>,
    pub has_total_row_col: bool,
    pub headers: Vec<String>,
    pub column_profiles: Vec<ColumnProfile>,
    pub companion_flags: Vec<CompanionFlags>,
    pub row_count: u64,
    pub has_display: bool,
    pub has_formulas: bool,
    pub edit_count: u64,
    pub step_count: usize,
    pub pivot_cols: Option<Vec<PivotColDescriptor>>,
    pub is_temp: bool,
}

impl ResolvedSheet {
    pub fn to_sheet_meta(&self) -> SheetMeta {
        SheetMeta {
            sheet_id: self.sheet_id.clone(),
            name: self.name.clone(),
            headers: self.headers.clone(),
            row_count: self.row_count,
            column_profiles: self.column_profiles.clone(),
            has_display: self.has_display,
            has_formulas: self.has_formulas,
            edit_count: self.edit_count,
            step_count: self.step_count,
            pivot_cols: self.pivot_cols.clone(),
        }
    }
}

/// Validate physical table identifiers follow strict `<prefix>_<32hex>` pattern to eliminate SQL injection.
pub fn validate_physical_table_name(name: &str) -> AppResult<()> {
    let valid_prefix = ["s_", "m_", "e_", "st_", "stm_", "tv_", "tvm_"]
        .iter()
        .find_map(|p| name.strip_prefix(p));
    match valid_prefix {
        Some(hex) if is_valid_hex_id(hex) => Ok(()),
        _ => Err(AppError::invalid_input("非法物理表标识符")),
    }
}

pub fn sheet_raw_table(sheet_id: &str) -> AppResult<String> {
    if !is_valid_hex_id(sheet_id) {
        return Err(AppError::invalid_input("无效的工作表 ID"));
    }
    Ok(format!("s_{sheet_id}"))
}

pub fn sheet_meta_table(sheet_id: &str) -> AppResult<String> {
    if !is_valid_hex_id(sheet_id) {
        return Err(AppError::invalid_input("无效的工作表 ID"));
    }
    Ok(format!("m_{sheet_id}"))
}

pub fn sheet_edits_table(sheet_id: &str) -> AppResult<String> {
    if !is_valid_hex_id(sheet_id) {
        return Err(AppError::invalid_input("无效的工作表 ID"));
    }
    Ok(format!("e_{sheet_id}"))
}

pub fn init_workspace_schema(conn: &Connection) -> AppResult<()> {
    init_workspace_schema_at_version(conn, CURRENT_SCHEMA_VERSION)
}

pub fn init_workspace_schema_at_version(conn: &Connection, initial_version: i32) -> AppResult<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS workspace_meta (
            schema_version         INTEGER PRIMARY KEY,
            active_dataset_index   INTEGER NOT NULL DEFAULT 0,
            active_sheet_index     INTEGER NOT NULL DEFAULT 0,
            last_export_dir        VARCHAR,
            authorized_export_dirs JSON    NOT NULL DEFAULT '[]',
            updated_at             BIGINT  NOT NULL
        );

        CREATE TABLE IF NOT EXISTS datasets (
            dataset_id       VARCHAR PRIMARY KEY,
            file_name        VARCHAR NOT NULL,
            file_type        VARCHAR NOT NULL,
            source_path_hash VARCHAR NOT NULL,
            import_notes     JSON    NOT NULL DEFAULT '[]',
            created_at       BIGINT  NOT NULL
        );

        CREATE TABLE IF NOT EXISTS sheets (
            sheet_id        VARCHAR PRIMARY KEY,
            dataset_id      VARCHAR NOT NULL,
            name            VARCHAR NOT NULL,
            ordinal         INTEGER NOT NULL,
            headers         JSON    NOT NULL,
            column_profiles JSON    NOT NULL,
            companion_flags JSON    NOT NULL,
            pivot_col_meta  JSON,
            row_count       BIGINT  NOT NULL,
            has_display     BOOLEAN NOT NULL DEFAULT FALSE,
            has_formulas    BOOLEAN NOT NULL DEFAULT FALSE
        );

        CREATE TABLE IF NOT EXISTS sheet_steps (
            sheet_id            VARCHAR NOT NULL,
            step_index          INTEGER NOT NULL,
            op_type             VARCHAR NOT NULL,
            label               VARCHAR NOT NULL,
            step_payload        JSON    NOT NULL,
            snapshot_table      VARCHAR NOT NULL,
            snapshot_meta_table VARCHAR,
            headers             JSON    NOT NULL,
            column_profiles     JSON    NOT NULL,
            companion_flags     JSON    NOT NULL,
            pivot_col_meta      JSON,
            has_display         BOOLEAN NOT NULL DEFAULT FALSE,
            has_formulas        BOOLEAN NOT NULL DEFAULT FALSE,
            rows_before         BIGINT  NOT NULL,
            rows_after          BIGINT  NOT NULL,
            PRIMARY KEY (sheet_id, step_index)
        );

        CREATE TABLE IF NOT EXISTS temp_views (
            temp_sheet_id       VARCHAR PRIMARY KEY,
            parent_sheet_id     VARCHAR,
            kind                VARCHAR NOT NULL CHECK (kind IN ('drill', 'compare', 'join', 'union')),
            physical_table      VARCHAR NOT NULL,
            physical_meta_table VARCHAR,
            headers             JSON    NOT NULL,
            column_profiles     JSON    NOT NULL,
            companion_flags     JSON    NOT NULL,
            row_count           BIGINT  NOT NULL,
            has_display         BOOLEAN NOT NULL DEFAULT FALSE,
            has_formulas        BOOLEAN NOT NULL DEFAULT FALSE,
            created_at          BIGINT  NOT NULL
        );
        "#,
    )?;

    let count: i64 = conn.query_row("SELECT COUNT(*) FROM workspace_meta", [], |r| r.get(0))?;
    if count == 0 {
        let now = chrono::Utc::now().timestamp_millis();
        conn.execute(
            "INSERT INTO workspace_meta (schema_version, active_dataset_index, active_sheet_index, last_export_dir, authorized_export_dirs, updated_at) VALUES (?, 0, 0, NULL, '[]', ?)",
            duckdb::params![initial_version, now],
        )?;
    }

    Ok(())
}

pub fn create_data_table_sql(
    table_name: &str,
    companion_flags: &[CompanionFlags],
    include_total_row_col: bool,
) -> AppResult<String> {
    validate_physical_table_name(table_name)?;
    if companion_flags.is_empty() || companion_flags.len() > MAX_COLUMNS {
        return Err(AppError::invalid_input(format!(
            "工作表列数超出允许范围（1 ~ {MAX_COLUMNS} 列，当前 {} 列）",
            companion_flags.len()
        )));
    }
    let mut cols = Vec::with_capacity(companion_flags.len() * 3 + 2);
    cols.push("__row_id BIGINT PRIMARY KEY".to_string());
    if include_total_row_col {
        cols.push("__is_total_row BOOLEAN NOT NULL DEFAULT FALSE".to_string());
    }
    for (i, flag) in companion_flags.iter().enumerate() {
        cols.push(format!("c_{i} VARCHAR NOT NULL"));
        if flag.has_num {
            cols.push(format!("n_{i} DOUBLE"));
        }
        if flag.has_date {
            cols.push(format!("d_{i} BIGINT"));
        }
    }
    Ok(format!("CREATE TABLE {table_name} ({})", cols.join(", ")))
}

pub fn create_meta_table_sql(table_name: &str) -> AppResult<String> {
    validate_physical_table_name(table_name)?;
    Ok(format!(
        "CREATE TABLE {table_name} (row_id BIGINT NOT NULL, col_idx INTEGER NOT NULL, display_text VARCHAR, formula_text VARCHAR, PRIMARY KEY (row_id, col_idx))"
    ))
}

pub fn ensure_edits_table(conn: &Connection, sheet_id: &str) -> AppResult<String> {
    let table = sheet_edits_table(sheet_id)?;
    let idx = format!("idx_{table}_lookup");
    conn.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS {table} (
            edit_id    BIGINT  PRIMARY KEY,
            row_id     BIGINT  NOT NULL,
            col_idx    INTEGER NOT NULL,
            old_value  VARCHAR NOT NULL,
            new_value  VARCHAR NOT NULL,
            new_num    DOUBLE,
            new_date   BIGINT,
            edited_at  BIGINT  NOT NULL,
            status     VARCHAR NOT NULL CHECK (status IN ('active', 'undone', 'discarded'))
        );
        CREATE INDEX IF NOT EXISTS {idx} ON {table} (status, row_id, col_idx, edit_id DESC);"
    ))?;
    Ok(table)
}

pub fn table_exists(conn: &Connection, table_name: &str) -> AppResult<bool> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = 'main' AND table_name = ?",
        [table_name],
        |r| r.get(0),
    )?;
    Ok(count > 0)
}

pub fn count_active_edits(conn: &Connection, sheet_id: &str) -> AppResult<u64> {
    let table = sheet_edits_table(sheet_id)?;
    if !table_exists(conn, &table)? {
        return Ok(0);
    }
    let cnt: i64 = conn.query_row(
        &format!(
            "SELECT COUNT(*) FROM (SELECT DISTINCT row_id, col_idx FROM {table} WHERE status = 'active')"
        ),
        [],
        |r| r.get(0),
    )?;
    Ok(cnt.max(0) as u64)
}

pub fn count_sheet_steps(conn: &Connection, sheet_id: &str) -> AppResult<usize> {
    let cnt: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sheet_steps WHERE sheet_id = ?",
        [sheet_id],
        |r| r.get(0),
    )?;
    Ok(cnt.max(0) as usize)
}

pub fn has_column(conn: &Connection, table_name: &str, col_name: &str) -> AppResult<bool> {
    let cnt: i64 = conn.query_row(
        "SELECT COUNT(*) FROM information_schema.columns WHERE table_schema = 'main' AND table_name = ? AND column_name = ?",
        [table_name, col_name],
        |r| r.get(0),
    )?;
    Ok(cnt > 0)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepRowInfo {
    pub step_index: usize,
    pub op_type: String,
    pub label: String,
    pub step_payload: String,
    pub snapshot_table: String,
    pub snapshot_meta_table: Option<String>,
    pub headers: Vec<String>,
    pub column_profiles: Vec<ColumnProfile>,
    pub companion_flags: Vec<CompanionFlags>,
    pub pivot_col_meta: Option<Vec<PivotColDescriptor>>,
    pub has_display: bool,
    pub has_formulas: bool,
    pub rows_before: u64,
    pub rows_after: u64,
}

/// Resolve a sheet ID (either a base sheet in `sheets`, optionally using its latest step snapshot,
/// or a temporary view in `temp_views`) into physical storage details.
pub fn resolve_sheet(
    conn: &Connection,
    sheet_id: &str,
    use_working_steps: bool,
) -> AppResult<ResolvedSheet> {
    if !is_valid_hex_id(sheet_id) {
        return Err(AppError::invalid_input("无效的工作表 ID"));
    }

    // Check temp_views first
    type TempViewRow = (
        String,
        Option<String>,
        String,
        String,
        String,
        i64,
        bool,
        bool,
    );
    let temp_row: Option<TempViewRow> = conn
        .query_row(
            "SELECT physical_table, physical_meta_table, CAST(headers AS VARCHAR), CAST(column_profiles AS VARCHAR), CAST(companion_flags AS VARCHAR), row_count, has_display, has_formulas FROM temp_views WHERE temp_sheet_id = ?",
            [sheet_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )
        .ok();

    if let Some((phys, meta, h_json, p_json, c_json, row_count, has_display, has_formulas)) =
        temp_row
    {
        validate_physical_table_name(&phys)?;
        if let Some(ref mt) = meta {
            validate_physical_table_name(mt)?;
        }
        let headers: Vec<String> = serde_json::from_str(&h_json)
            .map_err(|e| AppError::db(format!("解析临时表列名失败：{e}")))?;
        let column_profiles: Vec<ColumnProfile> = serde_json::from_str(&p_json)
            .map_err(|e| AppError::db(format!("解析临时表列画像失败：{e}")))?;
        let companion_flags: Vec<CompanionFlags> = serde_json::from_str(&c_json)
            .map_err(|e| AppError::db(format!("解析临时表伴生标记失败：{e}")))?;
        let has_total = has_column(conn, &phys, "__is_total_row")?;
        return Ok(ResolvedSheet {
            sheet_id: sheet_id.to_string(),
            name: "临时结果".to_string(),
            physical_table: phys,
            meta_table: meta,
            edits_table: None,
            has_total_row_col: has_total,
            headers,
            column_profiles,
            companion_flags,
            row_count: row_count.max(0) as u64,
            has_display,
            has_formulas,
            edit_count: 0,
            step_count: 0,
            pivot_cols: None,
            is_temp: true,
        });
    }

    // Look up base sheet
    type BaseSheetRow = (
        String,
        String,
        String,
        String,
        Option<String>,
        i64,
        bool,
        bool,
    );
    let base_row: Option<BaseSheetRow> = conn
        .query_row(
            "SELECT name, CAST(headers AS VARCHAR), CAST(column_profiles AS VARCHAR), CAST(companion_flags AS VARCHAR), CAST(pivot_col_meta AS VARCHAR), row_count, has_display, has_formulas FROM sheets WHERE sheet_id = ?",
            [sheet_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )
        .ok();

    let (name, h_json, p_json, c_json, pivot_json, row_count, has_display, has_formulas) =
        base_row.ok_or_else(|| AppError::invalid_input("指定的工作表不存在或已被关闭"))?;

    let step_count = count_sheet_steps(conn, sheet_id)?;
    let edit_count = count_active_edits(conn, sheet_id)?;

    if use_working_steps && step_count > 0 {
        let step_row: (
            String,
            Option<String>,
            String,
            String,
            String,
            Option<String>,
            bool,
            bool,
            i64,
        ) = conn.query_row(
            "SELECT snapshot_table, snapshot_meta_table, CAST(headers AS VARCHAR), CAST(column_profiles AS VARCHAR), CAST(companion_flags AS VARCHAR), CAST(pivot_col_meta AS VARCHAR), has_display, has_formulas, rows_after FROM sheet_steps WHERE sheet_id = ? ORDER BY step_index DESC LIMIT 1",
            [sheet_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                ))
            },
        )?;
        validate_physical_table_name(&step_row.0)?;
        if let Some(ref mt) = step_row.1 {
            validate_physical_table_name(mt)?;
        }
        let headers: Vec<String> = serde_json::from_str(&step_row.2)
            .map_err(|e| AppError::db(format!("解析步骤列名失败：{e}")))?;
        let column_profiles: Vec<ColumnProfile> = serde_json::from_str(&step_row.3)
            .map_err(|e| AppError::db(format!("解析步骤列画像失败：{e}")))?;
        let companion_flags: Vec<CompanionFlags> = serde_json::from_str(&step_row.4)
            .map_err(|e| AppError::db(format!("解析步骤伴生标记失败：{e}")))?;
        let pivot_cols: Option<Vec<PivotColDescriptor>> = step_row
            .5
            .as_deref()
            .filter(|s| *s != "null")
            .and_then(|s| serde_json::from_str(s).ok());
        let has_total = has_column(conn, &step_row.0, "__is_total_row")?;
        return Ok(ResolvedSheet {
            sheet_id: sheet_id.to_string(),
            name,
            physical_table: step_row.0,
            meta_table: step_row.1,
            edits_table: None, // step snapshots already materialize active edits
            has_total_row_col: has_total,
            headers,
            column_profiles,
            companion_flags,
            row_count: step_row.8.max(0) as u64,
            has_display: step_row.6,
            has_formulas: step_row.7,
            edit_count,
            step_count,
            pivot_cols,
            is_temp: false,
        });
    }

    let headers: Vec<String> = serde_json::from_str(&h_json)
        .map_err(|e| AppError::db(format!("解析工作表列名失败：{e}")))?;
    let column_profiles: Vec<ColumnProfile> = serde_json::from_str(&p_json)
        .map_err(|e| AppError::db(format!("解析工作表列画像失败：{e}")))?;
    let companion_flags: Vec<CompanionFlags> = serde_json::from_str(&c_json)
        .map_err(|e| AppError::db(format!("解析工作表伴生标记失败：{e}")))?;
    let pivot_cols: Option<Vec<PivotColDescriptor>> = pivot_json
        .as_deref()
        .filter(|s| *s != "null")
        .and_then(|s| serde_json::from_str(s).ok());

    let raw_tbl = sheet_raw_table(sheet_id)?;
    let meta_tbl = if has_display || has_formulas {
        let m = sheet_meta_table(sheet_id)?;
        if table_exists(conn, &m)? {
            Some(m)
        } else {
            None
        }
    } else {
        None
    };
    let edits_tbl = if edit_count > 0 {
        Some(sheet_edits_table(sheet_id)?)
    } else {
        None
    };
    let has_total = has_column(conn, &raw_tbl, "__is_total_row")?;

    Ok(ResolvedSheet {
        sheet_id: sheet_id.to_string(),
        name,
        physical_table: raw_tbl,
        meta_table: meta_tbl,
        edits_table: edits_tbl,
        has_total_row_col: has_total,
        headers,
        column_profiles,
        companion_flags,
        row_count: row_count.max(0) as u64,
        has_display,
        has_formulas,
        edit_count,
        step_count,
        pivot_cols,
        is_temp: false,
    })
}

/// Resolve the specific step snapshot table (or base table if `step_index` is None)
/// for deterministic pivot drill-down.
pub fn resolve_step_snapshot(
    conn: &Connection,
    sheet_id: &str,
    step_index: Option<i64>,
) -> AppResult<ResolvedSheet> {
    let Some(idx) = step_index else {
        return resolve_sheet(conn, sheet_id, false);
    };
    if idx < 0 {
        return resolve_sheet(conn, sheet_id, false);
    }
    let step_row: (
        String,
        Option<String>,
        String,
        String,
        String,
        Option<String>,
        bool,
        bool,
        i64,
    ) = conn
        .query_row(
            "SELECT snapshot_table, snapshot_meta_table, CAST(headers AS VARCHAR), CAST(column_profiles AS VARCHAR), CAST(companion_flags AS VARCHAR), CAST(pivot_col_meta AS VARCHAR), has_display, has_formulas, rows_after FROM sheet_steps WHERE sheet_id = ? AND step_index = ?",
            duckdb::params![sheet_id, idx],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                ))
            },
        )
        .map_err(|_| AppError::invalid_input("透视源步骤快照不存在，请重新生成透视表"))?;

    validate_physical_table_name(&step_row.0)?;
    if let Some(ref mt) = step_row.1 {
        validate_physical_table_name(mt)?;
    }
    let headers: Vec<String> = serde_json::from_str(&step_row.2)
        .map_err(|e| AppError::db(format!("解析快照列名失败：{e}")))?;
    let column_profiles: Vec<ColumnProfile> = serde_json::from_str(&step_row.3)
        .map_err(|e| AppError::db(format!("解析快照列画像失败：{e}")))?;
    let companion_flags: Vec<CompanionFlags> = serde_json::from_str(&step_row.4)
        .map_err(|e| AppError::db(format!("解析快照伴生标记失败：{e}")))?;
    let pivot_cols: Option<Vec<PivotColDescriptor>> = step_row
        .5
        .as_deref()
        .filter(|s| *s != "null")
        .and_then(|s| serde_json::from_str(s).ok());
    let has_total = has_column(conn, &step_row.0, "__is_total_row")?;
    let edit_count = count_active_edits(conn, sheet_id)?;
    let step_count = count_sheet_steps(conn, sheet_id)?;
    let name: String = conn
        .query_row(
            "SELECT name FROM sheets WHERE sheet_id = ?",
            [sheet_id],
            |r| r.get(0),
        )
        .unwrap_or_else(|_| "工作表".to_string());

    Ok(ResolvedSheet {
        sheet_id: sheet_id.to_string(),
        name,
        physical_table: step_row.0,
        meta_table: step_row.1,
        edits_table: None,
        has_total_row_col: has_total,
        headers,
        column_profiles,
        companion_flags,
        row_count: step_row.8.max(0) as u64,
        has_display: step_row.6,
        has_formulas: step_row.7,
        edit_count,
        step_count,
        pivot_cols,
        is_temp: false,
    })
}
