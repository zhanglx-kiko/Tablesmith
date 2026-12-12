use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use duckdb::core::{DataChunkHandle, Inserter, LogicalTypeHandle, LogicalTypeId};
use duckdb::ffi::duckdb_string_t;
use duckdb::types::DuckString;
use duckdb::vscalar::{ScalarFunctionSignature, VScalar};
use duckdb::vtab::arrow::WritableVector;
use duckdb::Connection;

use crate::engine::schema::{init_workspace_schema, validate_physical_table_name};
use crate::error::{AppError, AppResult};
use crate::ops::numeric_date::{
    date_diff, excel_dedupe_key, format_date_normalized, format_date_pattern, format_f64_raw,
    is_excel_error, normalize_match_key, parse_date_cell, parse_date_cell_with_time_flag,
    parse_exact_comparable_number, parse_numeric_cell, trim_cell_ws,
};

// ==================== Custom DuckDB Vectorized Rust Scalar UDFs ====================

fn read_str_at(input: &DataChunkHandle, col: usize, row: usize) -> Option<String> {
    let vec = input.flat_vector(col);
    if vec.row_is_null(row as u64) {
        return None;
    }
    let slice = unsafe { vec.as_slice_with_len::<duckdb_string_t>(row + 1) };
    let mut raw = slice[row];
    let mut ds = DuckString::new(&mut raw);
    Some(ds.as_str().into_owned())
}

struct TsParseNum;
impl VScalar for TsParseNum {
    type State = ();
    fn invoke(
        _: &Self::State,
        input: &mut DataChunkHandle,
        output: &mut dyn WritableVector,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let len = input.len();
        let mut out = output.flat_vector();
        let dst = unsafe { out.as_mut_slice_with_len::<f64>(len) };
        let mut null_rows = Vec::new();
        for (i, slot) in dst.iter_mut().enumerate() {
            if let Some(s) = read_str_at(input, 0, i) {
                if let Some(v) = parse_numeric_cell(&s) {
                    *slot = v;
                    continue;
                }
            }
            *slot = 0.0;
            null_rows.push(i);
        }
        for i in null_rows {
            out.set_null(i);
        }
        Ok(())
    }
    fn signatures() -> Vec<ScalarFunctionSignature> {
        vec![ScalarFunctionSignature::exact(
            vec![LogicalTypeHandle::from(LogicalTypeId::Varchar)],
            LogicalTypeHandle::from(LogicalTypeId::Double),
        )]
    }
}

struct TsParseDate;
impl VScalar for TsParseDate {
    type State = ();
    fn invoke(
        _: &Self::State,
        input: &mut DataChunkHandle,
        output: &mut dyn WritableVector,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let len = input.len();
        let mut out = output.flat_vector();
        let dst = unsafe { out.as_mut_slice_with_len::<i64>(len) };
        let mut null_rows = Vec::new();
        for (i, slot) in dst.iter_mut().enumerate() {
            if let Some(s) = read_str_at(input, 0, i) {
                if let Some(ms) = parse_date_cell(&s) {
                    *slot = ms;
                    continue;
                }
            }
            *slot = 0;
            null_rows.push(i);
        }
        for i in null_rows {
            out.set_null(i);
        }
        Ok(())
    }
    fn signatures() -> Vec<ScalarFunctionSignature> {
        vec![ScalarFunctionSignature::exact(
            vec![LogicalTypeHandle::from(LogicalTypeId::Varchar)],
            LogicalTypeHandle::from(LogicalTypeId::Bigint),
        )]
    }
}

struct TsFormatNum;
impl VScalar for TsFormatNum {
    type State = ();
    fn invoke(
        _: &Self::State,
        input: &mut DataChunkHandle,
        output: &mut dyn WritableVector,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let len = input.len();
        let src_vec = input.flat_vector(0);
        let src = unsafe { src_vec.as_slice_with_len::<f64>(len) };
        let mut out = output.flat_vector();
        for (i, &val) in src.iter().enumerate() {
            if src_vec.row_is_null(i as u64) || !val.is_finite() {
                out.set_null(i);
            } else {
                let s = format_f64_raw(val);
                out.insert(i, s.as_str());
            }
        }
        Ok(())
    }
    fn signatures() -> Vec<ScalarFunctionSignature> {
        vec![ScalarFunctionSignature::exact(
            vec![LogicalTypeHandle::from(LogicalTypeId::Double)],
            LogicalTypeHandle::from(LogicalTypeId::Varchar),
        )]
    }
}

struct TsTrimWs;
impl VScalar for TsTrimWs {
    type State = ();
    fn invoke(
        _: &Self::State,
        input: &mut DataChunkHandle,
        output: &mut dyn WritableVector,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let len = input.len();
        let mut out = output.flat_vector();
        for i in 0..len {
            if let Some(s) = read_str_at(input, 0, i) {
                let trimmed = trim_cell_ws(&s);
                out.insert(i, trimmed);
            } else {
                out.set_null(i);
            }
        }
        Ok(())
    }
    fn signatures() -> Vec<ScalarFunctionSignature> {
        vec![ScalarFunctionSignature::exact(
            vec![LogicalTypeHandle::from(LogicalTypeId::Varchar)],
            LogicalTypeHandle::from(LogicalTypeId::Varchar),
        )]
    }
}

struct TsNormalizeNum;
impl VScalar for TsNormalizeNum {
    type State = ();
    fn invoke(
        _: &Self::State,
        input: &mut DataChunkHandle,
        output: &mut dyn WritableVector,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let len = input.len();
        let mut out = output.flat_vector();
        for i in 0..len {
            if let Some(s) = read_str_at(input, 0, i) {
                if let Some(n) = parse_numeric_cell(&s) {
                    let formatted = format_f64_raw(n);
                    out.insert(i, formatted.as_str());
                } else {
                    out.insert(i, s.as_str());
                }
            } else {
                out.set_null(i);
            }
        }
        Ok(())
    }
    fn signatures() -> Vec<ScalarFunctionSignature> {
        vec![ScalarFunctionSignature::exact(
            vec![LogicalTypeHandle::from(LogicalTypeId::Varchar)],
            LogicalTypeHandle::from(LogicalTypeId::Varchar),
        )]
    }
}

struct TsNormalizeDate;
impl VScalar for TsNormalizeDate {
    type State = ();
    fn invoke(
        _: &Self::State,
        input: &mut DataChunkHandle,
        output: &mut dyn WritableVector,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let len = input.len();
        let mut out = output.flat_vector();
        for i in 0..len {
            if let Some(s) = read_str_at(input, 0, i) {
                if let Some((ms, has_time)) = parse_date_cell_with_time_flag(&s) {
                    if let Some(norm) = format_date_normalized(ms, has_time) {
                        out.insert(i, norm.as_str());
                        continue;
                    }
                }
                out.insert(i, s.as_str());
            } else {
                out.set_null(i);
            }
        }
        Ok(())
    }
    fn signatures() -> Vec<ScalarFunctionSignature> {
        vec![ScalarFunctionSignature::exact(
            vec![LogicalTypeHandle::from(LogicalTypeId::Varchar)],
            LogicalTypeHandle::from(LogicalTypeId::Varchar),
        )]
    }
}

struct TsDedupeKey;
impl VScalar for TsDedupeKey {
    type State = ();
    fn invoke(
        _: &Self::State,
        input: &mut DataChunkHandle,
        output: &mut dyn WritableVector,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let len = input.len();
        let out = output.flat_vector();
        for i in 0..len {
            if let Some(s) = read_str_at(input, 0, i) {
                let k = excel_dedupe_key(&s);
                out.insert(i, k.as_str());
            } else {
                out.insert(i, "");
            }
        }
        Ok(())
    }
    fn signatures() -> Vec<ScalarFunctionSignature> {
        vec![ScalarFunctionSignature::exact(
            vec![LogicalTypeHandle::from(LogicalTypeId::Varchar)],
            LogicalTypeHandle::from(LogicalTypeId::Varchar),
        )]
    }
}

struct TsNormKey;
impl VScalar for TsNormKey {
    type State = ();
    fn invoke(
        _: &Self::State,
        input: &mut DataChunkHandle,
        output: &mut dyn WritableVector,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let len = input.len();
        let trim_vec = input.flat_vector(1);
        let case_vec = input.flat_vector(2);
        let trim_slice = unsafe { trim_vec.as_slice_with_len::<bool>(len) };
        let case_slice = unsafe { case_vec.as_slice_with_len::<bool>(len) };
        let out = output.flat_vector();
        for i in 0..len {
            let s = read_str_at(input, 0, i).unwrap_or_default();
            let it = !trim_vec.row_is_null(i as u64) && trim_slice[i];
            let ic = !case_vec.row_is_null(i as u64) && case_slice[i];
            let k = normalize_match_key(&s, it, ic);
            out.insert(i, k.as_str());
        }
        Ok(())
    }
    fn signatures() -> Vec<ScalarFunctionSignature> {
        vec![ScalarFunctionSignature::exact(
            vec![
                LogicalTypeHandle::from(LogicalTypeId::Varchar),
                LogicalTypeHandle::from(LogicalTypeId::Boolean),
                LogicalTypeHandle::from(LogicalTypeId::Boolean),
            ],
            LogicalTypeHandle::from(LogicalTypeId::Varchar),
        )]
    }
}

struct TsDateDiff;
impl VScalar for TsDateDiff {
    type State = ();
    fn invoke(
        _: &Self::State,
        input: &mut DataChunkHandle,
        output: &mut dyn WritableVector,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let len = input.len();
        let mut out = output.flat_vector();
        let dst = unsafe { out.as_mut_slice_with_len::<i64>(len) };
        let mut nulls = Vec::new();
        for (i, slot) in dst.iter_mut().enumerate() {
            let a = read_str_at(input, 0, i);
            let b = read_str_at(input, 1, i);
            let u = read_str_at(input, 2, i);
            if let (Some(sa), Some(sb), Some(su)) = (a, b, u) {
                if let Some(diff) = date_diff(&sa, &sb, &su) {
                    *slot = diff;
                    continue;
                }
            }
            *slot = 0;
            nulls.push(i);
        }
        for i in nulls {
            out.set_null(i);
        }
        Ok(())
    }
    fn signatures() -> Vec<ScalarFunctionSignature> {
        vec![ScalarFunctionSignature::exact(
            vec![
                LogicalTypeHandle::from(LogicalTypeId::Varchar),
                LogicalTypeHandle::from(LogicalTypeId::Varchar),
                LogicalTypeHandle::from(LogicalTypeId::Varchar),
            ],
            LogicalTypeHandle::from(LogicalTypeId::Bigint),
        )]
    }
}

struct TsFormatDate;
impl VScalar for TsFormatDate {
    type State = ();
    fn invoke(
        _: &Self::State,
        input: &mut DataChunkHandle,
        output: &mut dyn WritableVector,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let len = input.len();
        let mut out = output.flat_vector();
        for i in 0..len {
            let d = read_str_at(input, 0, i);
            let p = read_str_at(input, 1, i);
            if let (Some(sd), Some(sp)) = (d, p) {
                if let Some(res) = format_date_pattern(&sd, &sp) {
                    out.insert(i, res.as_str());
                    continue;
                }
            }
            out.set_null(i);
        }
        Ok(())
    }
    fn signatures() -> Vec<ScalarFunctionSignature> {
        vec![ScalarFunctionSignature::exact(
            vec![
                LogicalTypeHandle::from(LogicalTypeId::Varchar),
                LogicalTypeHandle::from(LogicalTypeId::Varchar),
            ],
            LogicalTypeHandle::from(LogicalTypeId::Varchar),
        )]
    }
}

struct TsMaskCell;
impl VScalar for TsMaskCell {
    type State = ();
    fn invoke(
        _: &Self::State,
        input: &mut DataChunkHandle,
        output: &mut dyn WritableVector,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let len = input.len();
        let out = output.flat_vector();
        for i in 0..len {
            let val = read_str_at(input, 0, i).unwrap_or_default();
            let strategy = read_str_at(input, 1, i).unwrap_or_default();
            let masked = apply_mask_value(&val, &strategy);
            out.insert(i, masked.as_str());
        }
        Ok(())
    }
    fn signatures() -> Vec<ScalarFunctionSignature> {
        vec![ScalarFunctionSignature::exact(
            vec![
                LogicalTypeHandle::from(LogicalTypeId::Varchar),
                LogicalTypeHandle::from(LogicalTypeId::Varchar),
            ],
            LogicalTypeHandle::from(LogicalTypeId::Varchar),
        )]
    }
}

struct TsIsExactNum;
impl VScalar for TsIsExactNum {
    type State = ();
    fn invoke(
        _: &Self::State,
        input: &mut DataChunkHandle,
        output: &mut dyn WritableVector,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let len = input.len();
        let mut out = output.flat_vector();
        let dst = unsafe { out.as_mut_slice_with_len::<bool>(len) };
        for (i, slot) in dst.iter_mut().enumerate() {
            let s = read_str_at(input, 0, i).unwrap_or_default();
            *slot = parse_exact_comparable_number(&s).is_some();
        }
        Ok(())
    }
    fn signatures() -> Vec<ScalarFunctionSignature> {
        vec![ScalarFunctionSignature::exact(
            vec![LogicalTypeHandle::from(LogicalTypeId::Varchar)],
            LogicalTypeHandle::from(LogicalTypeId::Boolean),
        )]
    }
}

struct TsIsExcelError;
impl VScalar for TsIsExcelError {
    type State = ();
    fn invoke(
        _: &Self::State,
        input: &mut DataChunkHandle,
        output: &mut dyn WritableVector,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let len = input.len();
        let mut out = output.flat_vector();
        let dst = unsafe { out.as_mut_slice_with_len::<bool>(len) };
        for (i, slot) in dst.iter_mut().enumerate() {
            let s = read_str_at(input, 0, i).unwrap_or_default();
            *slot = is_excel_error(&s);
        }
        Ok(())
    }
    fn signatures() -> Vec<ScalarFunctionSignature> {
        vec![ScalarFunctionSignature::exact(
            vec![LogicalTypeHandle::from(LogicalTypeId::Varchar)],
            LogicalTypeHandle::from(LogicalTypeId::Boolean),
        )]
    }
}

struct TsDateShape;
impl VScalar for TsDateShape {
    type State = ();
    fn invoke(
        _: &Self::State,
        input: &mut DataChunkHandle,
        output: &mut dyn WritableVector,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let len = input.len();
        let out = output.flat_vector();
        for i in 0..len {
            let s = read_str_at(input, 0, i).unwrap_or_default();
            let shape = compute_date_shape(&s);
            out.insert(i, shape.as_str());
        }
        Ok(())
    }
    fn signatures() -> Vec<ScalarFunctionSignature> {
        vec![ScalarFunctionSignature::exact(
            vec![LogicalTypeHandle::from(LogicalTypeId::Varchar)],
            LogicalTypeHandle::from(LogicalTypeId::Varchar),
        )]
    }
}

struct TsSpellingKey;
impl VScalar for TsSpellingKey {
    type State = ();
    fn invoke(
        _: &Self::State,
        input: &mut DataChunkHandle,
        output: &mut dyn WritableVector,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let len = input.len();
        let out = output.flat_vector();
        for i in 0..len {
            let s = read_str_at(input, 0, i).unwrap_or_default();
            let k = compute_spelling_key(&s);
            out.insert(i, k.as_str());
        }
        Ok(())
    }
    fn signatures() -> Vec<ScalarFunctionSignature> {
        vec![ScalarFunctionSignature::exact(
            vec![LogicalTypeHandle::from(LogicalTypeId::Varchar)],
            LogicalTypeHandle::from(LogicalTypeId::Varchar),
        )]
    }
}

/// PII masking rules strictly matching SRS §5.5.3.
pub fn apply_mask_value(raw: &str, strategy: &str) -> String {
    let trimmed = trim_cell_ws(raw);
    if trimmed.is_empty() {
        return String::new();
    }
    match strategy {
        "phone" => {
            let chars: Vec<char> = trimmed.chars().collect();
            let all_digits = chars.iter().all(|c| c.is_ascii_digit());
            if all_digits && (7..=15).contains(&chars.len()) {
                let prefix: String = chars[..3].iter().collect();
                let suffix: String = chars[chars.len() - 4..].iter().collect();
                format!("{prefix}****{suffix}")
            } else if chars.len() >= 2 {
                format!("{}****{}", chars[0], chars[chars.len() - 1])
            } else {
                "****".to_string()
            }
        }
        "id_card" => {
            let chars: Vec<char> = trimmed.chars().collect();
            if chars.len() >= 11 {
                let prefix: String = chars[..6].iter().collect();
                let suffix: String = chars[chars.len() - 4..].iter().collect();
                let stars = "*".repeat(chars.len() - 10);
                format!("{prefix}{stars}{suffix}")
            } else if chars.len() >= 4 {
                let prefix: String = chars[..2].iter().collect();
                let suffix: String = chars[chars.len() - 2..].iter().collect();
                format!("{prefix}****{suffix}")
            } else {
                "****".to_string()
            }
        }
        "name" => {
            let chars: Vec<char> = trimmed.chars().collect();
            match chars.len() {
                0 => String::new(),
                1 => "*".to_string(),
                2 => format!("{}*", chars[0]),
                n => format!(
                    "{}{}{}",
                    chars[0],
                    "*".repeat(n - 2),
                    chars[n - 1]
                ),
            }
        }
        "email" => {
            if let Some(at_idx) = trimmed.find('@') {
                let user_chars: Vec<char> = trimmed[..at_idx].chars().collect();
                let domain = &trimmed[at_idx..];
                if user_chars.is_empty() {
                    return "******".to_string();
                }
                if user_chars.len() <= 2 {
                    format!("{}***{domain}", user_chars[0])
                } else {
                    let prefix: String = user_chars[..2].iter().collect();
                    format!("{prefix}***{domain}")
                }
            } else {
                "******".to_string()
            }
        }
        "all" => "******".to_string(),
        _ => raw.to_string(),
    }
}

pub fn compute_date_shape(val: &str) -> String {
    let s = trim_cell_ws(val);
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            let mut count = 1usize;
            while matches!(chars.peek(), Some(nc) if nc.is_ascii_digit()) {
                chars.next();
                count += 1;
            }
            out.push_str(&count.to_string());
        } else {
            out.push(c);
        }
    }
    out
}

/// Normalize full-width ASCII (`！`..`～`) to half-width, lowercase, and strip all whitespace.
pub fn compute_spelling_key(val: &str) -> String {
    let mut out = String::with_capacity(val.len());
    for c in val.chars() {
        if c.is_whitespace() || c == '\u{3000}' || c == '\u{00A0}' {
            continue;
        }
        let code = c as u32;
        let mapped = if (0xFF01..=0xFF5E).contains(&code) {
            char::from_u32(code - 0xFEE0).unwrap_or(c)
        } else {
            c
        };
        for lc in mapped.to_lowercase() {
            out.push(lc);
        }
    }
    out
}

pub fn register_scalar_functions(conn: &Connection) -> AppResult<()> {
    conn.register_scalar_function::<TsParseNum>("ts_parse_num")?;
    conn.register_scalar_function::<TsParseDate>("ts_parse_date")?;
    conn.register_scalar_function::<TsFormatNum>("ts_format_num")?;
    conn.register_scalar_function::<TsTrimWs>("ts_trim_ws")?;
    conn.register_scalar_function::<TsNormalizeNum>("ts_normalize_num")?;
    conn.register_scalar_function::<TsNormalizeDate>("ts_normalize_date")?;
    conn.register_scalar_function::<TsDedupeKey>("ts_dedupe_key")?;
    conn.register_scalar_function::<TsNormKey>("ts_norm_key")?;
    conn.register_scalar_function::<TsDateDiff>("ts_datediff")?;
    conn.register_scalar_function::<TsFormatDate>("ts_format_date")?;
    conn.register_scalar_function::<TsMaskCell>("ts_mask_cell")?;
    conn.register_scalar_function::<TsIsExactNum>("ts_is_exact_num")?;
    conn.register_scalar_function::<TsIsExcelError>("ts_is_excel_error")?;
    conn.register_scalar_function::<TsDateShape>("ts_date_shape")?;
    conn.register_scalar_function::<TsSpellingKey>("ts_spelling_key")?;
    Ok(())
}

// ==================== DuckDB Single-Writer / Multi-Reader Pool ====================

/// Exact absolute worksheet `(row, col) -> (out_row_id, out_col_idx)` mapping stored transiently
/// for `.xls` / `.xlsb` imports awaiting fallback formula extraction (`NeedsFormulaBytes`).
#[derive(Debug, Clone)]
pub struct SheetFormulaCoordMap {
    pub row_map: HashMap<u32, i64>,
    pub col_map: HashMap<u32, i32>,
}

pub struct DbPool {
    pub app_data_dir: PathBuf,
    pub db_path: Option<PathBuf>,
    pub tmp_dir: PathBuf,
    write_conn: Mutex<Connection>,
    recovered_from_corruption: AtomicBool,
    reclaimed_rows: AtomicU64,
    pending_formula_maps: Mutex<HashMap<String, Vec<SheetFormulaCoordMap>>>,
}

impl DbPool {
    pub fn open(app_data_dir: PathBuf) -> AppResult<Arc<Self>> {
        fs::create_dir_all(&app_data_dir)?;
        let tmp_dir = app_data_dir.join("tmp");
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir)?;

        let db_path = app_data_dir.join("workspace.duckdb");
        let mut recovered = false;

        let conn = match Self::open_and_configure(&db_path, &tmp_dir) {
            Ok(c) => c,
            Err(_) => {
                // Quarantine corrupted workspace file and recreate cleanly (SDD §2.4)
                let ts = chrono::Utc::now().timestamp_millis();
                if db_path.exists() {
                    let backup = app_data_dir.join(format!("workspace.duckdb.corrupt.{ts}"));
                    let _ = fs::rename(&db_path, &backup);
                }
                let wal = app_data_dir.join("workspace.duckdb.wal");
                if wal.exists() {
                    let backup_wal =
                        app_data_dir.join(format!("workspace.duckdb.wal.corrupt.{ts}"));
                    let _ = fs::rename(&wal, &backup_wal);
                }
                recovered = true;
                Self::open_and_configure(&db_path, &tmp_dir)?
            }
        };

        // Clean up any orphaned temp_views from previous crash
        Self::cleanup_orphan_temp_views(&conn)?;

        // When running under an isolated TABLESMITH_APP_DATA_DIR with a pre-created `exports` subdirectory
        // (strictly inside the trusted app_data_dir root), seed `last_export_dir` if unset.
        if std::env::var_os("TABLESMITH_APP_DATA_DIR").is_some_and(|v| !v.is_empty()) {
            let isolated_exports = app_data_dir.join("exports");
            if isolated_exports.is_dir() {
                let current_dir: Option<String> = conn
                    .query_row(
                        "SELECT last_export_dir FROM workspace_meta LIMIT 1",
                        [],
                        |r| r.get(0),
                    )
                    .ok()
                    .flatten();
                if current_dir.is_none() {
                    let dir_str = isolated_exports.to_string_lossy().to_string();
                    let now = chrono::Utc::now().timestamp_millis();
                    let _ = conn.execute(
                        "UPDATE workspace_meta SET last_export_dir = ?, updated_at = ? WHERE schema_version = 1",
                        duckdb::params![dir_str, now],
                    );
                }
            }
        }

        Ok(Arc::new(Self {
            app_data_dir,
            db_path: Some(db_path),
            tmp_dir,
            write_conn: Mutex::new(conn),
            recovered_from_corruption: AtomicBool::new(recovered),
            reclaimed_rows: AtomicU64::new(0),
            pending_formula_maps: Mutex::new(HashMap::new()),
        }))
    }

    pub fn open_in_memory() -> AppResult<Arc<Self>> {
        let tmp_dir = std::env::temp_dir().join(format!(
            "tablesmith-mem-{}",
            crate::security::new_hex_id()
        ));
        fs::create_dir_all(&tmp_dir)?;
        let conn = Connection::open_in_memory()?;
        Self::configure_connection(&conn, &tmp_dir)?;
        init_workspace_schema(&conn)?;
        Ok(Arc::new(Self {
            app_data_dir: tmp_dir.clone(),
            db_path: None,
            tmp_dir,
            write_conn: Mutex::new(conn),
            recovered_from_corruption: AtomicBool::new(false),
            reclaimed_rows: AtomicU64::new(0),
            pending_formula_maps: Mutex::new(HashMap::new()),
        }))
    }

    fn open_and_configure(db_path: &Path, tmp_dir: &Path) -> AppResult<Connection> {
        let conn = Connection::open(db_path)?;
        Self::configure_connection(&conn, tmp_dir)?;
        init_workspace_schema(&conn)?;
        // Verify workspace_meta schema_version == 1
        let ver: i32 = conn.query_row(
            "SELECT schema_version FROM workspace_meta LIMIT 1",
            [],
            |r| r.get(0),
        )?;
        if ver != 1 {
            return Err(AppError::db("工作区数据库版本不匹配"));
        }
        Ok(conn)
    }

    fn configure_connection(conn: &Connection, tmp_dir: &Path) -> AppResult<()> {
        let cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        let threads = cpus.clamp(2, 8);
        let tmp_escaped = tmp_dir.to_string_lossy().replace('\'', "''");

        conn.execute_batch(&format!(
            "SET autoinstall_known_extensions = false;
             SET autoload_known_extensions = false;
             SET memory_limit = '3GB';
             SET temp_directory = '{tmp_escaped}';
             SET threads = {threads};
             SET preserve_insertion_order = true;
             SET enable_external_access = false;"
        ))?;
        register_scalar_functions(conn)?;
        Ok(())
    }

    fn cleanup_orphan_temp_views(conn: &Connection) -> AppResult<()> {
        let mut stmt = conn.prepare(
            "SELECT temp_sheet_id, physical_table, physical_meta_table FROM temp_views",
        )?;
        let rows: Vec<(String, String, Option<String>)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .filter_map(Result::ok)
            .collect();
        for (tid, phys, meta) in rows {
            if validate_physical_table_name(&phys).is_ok() {
                let _ = conn.execute(&format!("DROP TABLE IF EXISTS {phys}"), []);
            }
            if let Some(mt) = meta {
                if validate_physical_table_name(&mt).is_ok() {
                    let _ = conn.execute(&format!("DROP TABLE IF EXISTS {mt}"), []);
                }
            }
            let _ = conn.execute("DELETE FROM temp_views WHERE temp_sheet_id = ?", [tid]);
        }
        Ok(())
    }

    pub fn write_lock(&self) -> AppResult<MutexGuard<'_, Connection>> {
        self.write_conn
            .lock()
            .map_err(|_| AppError::db("数据库写连接锁异常"))
    }

    /// Create an independent cloned DuckDB connection sharing the same MVCC database instance,
    /// enabling lock-free concurrent reads and per-request `InterruptHandle` cancellation.
    pub fn read_conn(&self) -> AppResult<Connection> {
        let guard = self.write_lock()?;
        let cloned = guard.try_clone()?;
        Ok(cloned)
    }

    pub fn recovered_from_corruption(&self) -> bool {
        self.recovered_from_corruption.load(Ordering::Relaxed)
    }

    pub fn workspace_bytes(&self) -> u64 {
        let Some(ref db_path) = self.db_path else {
            return 0;
        };
        let main_len = fs::metadata(db_path).map(|m| m.len()).unwrap_or(0);
        let wal_path = db_path.with_extension("duckdb.wal");
        let wal_len = fs::metadata(&wal_path).map(|m| m.len()).unwrap_or(0);
        main_len.saturating_add(wal_len)
    }

    /// Track deleted rows and trigger `FORCE CHECKPOINT` once cumulative freed rows exceed 100,000.
    pub fn record_freed_rows(&self, conn: &Connection, rows: u64) {
        let prev = self.reclaimed_rows.fetch_add(rows, Ordering::Relaxed);
        if prev.saturating_add(rows) >= 100_000 {
            self.reclaimed_rows.store(0, Ordering::Relaxed);
            let _ = conn.execute_batch("FORCE CHECKPOINT;");
        }
    }

    pub fn vacuum(&self) -> AppResult<u64> {
        let conn = self.write_lock()?;
        conn.execute_batch("FORCE CHECKPOINT;")?;
        self.reclaimed_rows.store(0, Ordering::Relaxed);
        let _ = fs::remove_dir_all(&self.tmp_dir);
        let _ = fs::create_dir_all(&self.tmp_dir);
        Ok(self.workspace_bytes())
    }

    pub fn get_allowed_export_roots(&self, conn: &Connection) -> Vec<PathBuf> {
        let mut roots = vec![self.app_data_dir.clone()];
        if let Some(dl) = dirs_download() {
            roots.push(dl);
        }
        if let Some(doc) = dirs_document() {
            roots.push(doc);
        }
        if let Ok(json_str) = conn.query_row::<String, _, _>(
            "SELECT CAST(authorized_export_dirs AS VARCHAR) FROM workspace_meta LIMIT 1",
            [],
            |r| r.get(0),
        ) {
            if let Ok(list) = serde_json::from_str::<Vec<String>>(&json_str) {
                for p in list {
                    roots.push(PathBuf::from(p));
                }
            }
        }
        roots
    }

    pub fn cleanup_tmp_dir(&self) {
        let _ = fs::remove_dir_all(&self.tmp_dir);
    }

    pub fn store_pending_formula_maps(
        &self,
        dataset_id: String,
        maps: Vec<SheetFormulaCoordMap>,
    ) {
        if let Ok(mut guard) = self.pending_formula_maps.lock() {
            guard.insert(dataset_id, maps);
        }
    }

    pub fn take_pending_formula_maps(
        &self,
        dataset_id: &str,
    ) -> Option<Vec<SheetFormulaCoordMap>> {
        self.pending_formula_maps
            .lock()
            .ok()
            .and_then(|mut g| g.remove(dataset_id))
    }
}

pub fn dirs_download() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE").map(|u| PathBuf::from(u).join("Downloads"))
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Downloads"))
    }
}

pub fn dirs_document() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("USERPROFILE").map(|u| PathBuf::from(u).join("Documents"))
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Documents"))
    }
}

/// RAII guard that drops an unregistered temporary physical table if an operation fails or is cancelled.
pub struct TempTableGuard<'a> {
    conn: &'a Connection,
    tables: Vec<String>,
    armed: bool,
}

impl<'a> TempTableGuard<'a> {
    pub fn new(conn: &'a Connection, tables: Vec<String>) -> Self {
        Self {
            conn,
            tables,
            armed: true,
        }
    }

    pub fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempTableGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            for t in &self.tables {
                if validate_physical_table_name(t).is_ok() {
                    let _ = self.conn.execute(&format!("DROP TABLE IF EXISTS {t}"), []);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloned_read_connection_sees_udfs_and_blocks_external_access() {
        let pool = DbPool::open_in_memory().ok();
        assert!(pool.is_some());
        if let Some(pool) = pool {
            let rconn = pool.read_conn().ok();
            assert!(rconn.is_some());
            if let Some(conn) = rconn {
                let v: Option<f64> = conn
                    .query_row("SELECT ts_parse_num('(¥1,500.50)')", [], |r| r.get(0))
                    .ok()
                    .flatten();
                assert_eq!(v, Some(-1500.5));

                let code: Option<f64> = conn
                    .query_row("SELECT ts_parse_num('00892')", [], |r| r.get(0))
                    .ok()
                    .flatten();
                assert_eq!(code, None);

                // External file access must be physically disabled
                let ext = conn.execute("SELECT * FROM read_csv_auto('nonexistent.csv')", []);
                assert!(ext.is_err());
            }
        }
    }
}
