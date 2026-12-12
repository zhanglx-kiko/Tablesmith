// `engine::pool` is the sole module permitted to use `unsafe`, strictly restricted to
// DuckDB C-API `VScalar` flat-vector slice accessors below (SDD Rust Coding Standards).
#![allow(unsafe_code)]

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use duckdb::Connection;
use duckdb::core::{DataChunkHandle, Inserter, LogicalTypeHandle, LogicalTypeId};
use duckdb::ffi::duckdb_string_t;
use duckdb::types::DuckString;
use duckdb::vscalar::{ScalarFunctionSignature, VScalar};
use duckdb::vtab::arrow::WritableVector;

use crate::engine::schema::{
    CURRENT_SCHEMA_VERSION, SchemaMigration, WORKSPACE_MIGRATIONS, init_workspace_schema,
    init_workspace_schema_at_version, table_exists, validate_physical_table_name,
};
use crate::error::{AppError, AppResult};
use crate::logging::log_event;
use crate::ops::numeric_date::{
    date_diff, excel_dedupe_key, format_date_normalized, format_date_pattern, format_f64_raw,
    is_excel_error, normalize_match_key, parse_date_cell, parse_date_cell_with_time_flag,
    parse_exact_comparable_number, parse_numeric_cell, trim_cell_ws,
};

// ==================== Custom DuckDB Vectorized Rust Scalar UDFs ====================

fn read_str_at(input: &DataChunkHandle, col: usize, row: usize) -> Option<String> {
    if row >= input.len() {
        return None;
    }
    let vec = input.flat_vector(col);
    if vec.row_is_null(row as u64) {
        return None;
    }
    // SAFETY: `col` is declared as `LogicalTypeId::Varchar` in every caller's `VScalar::signatures()`,
    // `row < input.len()` is verified above so `row + 1 <= input.len()`, and `!vec.row_is_null(row)`
    // guarantees the `duckdb_string_t` slot at `row` is initialized by DuckDB for this chunk.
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
        // SAFETY: `TsParseNum::signatures()` declares the output column as `LogicalTypeId::Double` (`f64`),
        // and DuckDB allocates at least `input.len()` (`<= STANDARD_VECTOR_SIZE`) writable `f64` elements in `out`.
        let dst = unsafe { out.as_mut_slice_with_len::<f64>(len) };
        let mut null_rows = Vec::new();
        for (i, slot) in dst.iter_mut().enumerate() {
            if let Some(s) = read_str_at(input, 0, i)
                && let Some(v) = parse_numeric_cell(&s)
            {
                *slot = v;
                continue;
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
        // SAFETY: `TsParseDate::signatures()` declares the output column as `LogicalTypeId::Bigint` (`i64`),
        // and DuckDB allocates at least `input.len()` writable `i64` slots in `out`.
        let dst = unsafe { out.as_mut_slice_with_len::<i64>(len) };
        let mut null_rows = Vec::new();
        for (i, slot) in dst.iter_mut().enumerate() {
            if let Some(s) = read_str_at(input, 0, i)
                && let Some(ms) = parse_date_cell(&s)
            {
                *slot = ms;
                continue;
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
        // SAFETY: `TsFormatNum::signatures()` declares input column 0 as `LogicalTypeId::Double` (`f64`),
        // and `src_vec` holds `len = input.len()` elements; null entries are skipped via `row_is_null` before reading.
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
                if let Some((ms, has_time)) = parse_date_cell_with_time_flag(&s)
                    && let Some(norm) = format_date_normalized(ms, has_time)
                {
                    out.insert(i, norm.as_str());
                    continue;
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
        // SAFETY: `TsNormKey::signatures()` declares input column 1 as `LogicalTypeId::Boolean` (`bool`),
        // `len = input.len()` matches the chunk length, and `row_is_null` is checked before reading `trim_slice[i]`.
        let trim_slice = unsafe { trim_vec.as_slice_with_len::<bool>(len) };
        // SAFETY: `TsNormKey::signatures()` declares input column 2 as `LogicalTypeId::Boolean` (`bool`),
        // `len = input.len()` matches the chunk length, and `row_is_null` is checked before reading `case_slice[i]`.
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
        // SAFETY: `TsDateDiff::signatures()` declares the output column as `LogicalTypeId::Bigint` (`i64`),
        // and DuckDB allocates at least `input.len()` writable `i64` elements in `out`.
        let dst = unsafe { out.as_mut_slice_with_len::<i64>(len) };
        let mut nulls = Vec::new();
        for (i, slot) in dst.iter_mut().enumerate() {
            let a = read_str_at(input, 0, i);
            let b = read_str_at(input, 1, i);
            let u = read_str_at(input, 2, i);
            if let (Some(sa), Some(sb), Some(su)) = (a, b, u)
                && let Some(diff) = date_diff(&sa, &sb, &su)
            {
                *slot = diff;
                continue;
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
            if let (Some(sd), Some(sp)) = (d, p)
                && let Some(res) = format_date_pattern(&sd, &sp)
            {
                out.insert(i, res.as_str());
                continue;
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
        // SAFETY: `TsIsExactNum::signatures()` declares the output column as `LogicalTypeId::Boolean` (`bool`),
        // and DuckDB allocates at least `input.len()` writable `bool` slots in `out`.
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
        // SAFETY: `TsIsExcelError::signatures()` declares the output column as `LogicalTypeId::Boolean` (`bool`),
        // and DuckDB allocates at least `input.len()` writable `bool` slots in `out`.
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
                n => format!("{}{}{}", chars[0], "*".repeat(n - 2), chars[n - 1]),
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

// ==================== Dynamic DuckDB Memory Limit & Open Classification ====================

/// Fraction of host physical RAM allocated to the embedded DuckDB buffer pool (W7: 40%, no fixed GB cap).
pub const DUCKDB_MEMORY_LIMIT_RATIO: f64 = 0.40;
/// Official DuckDB default `memory_limit` ratio of physical RAM on a fresh instance (80%).
pub const DUCKDB_DEFAULT_MEMORY_RATIO: f64 = 0.80;
/// Minimum defensive floor (256 MiB) if physical RAM detection ever encounters an anomalous value.
const MIN_DUCKDB_MEMORY_LIMIT_MIB: u64 = 256;

static DETECTED_MEMORY_LIMIT_MIB: OnceLock<u64> = OnceLock::new();

/// Parse DuckDB's human-readable byte setting (e.g. `"25.4 GiB"`, `"16.0 GB"`, `"3276.8 MiB"`, `"1048576 B"`).
pub fn parse_duckdb_byte_size(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let split_idx = trimmed
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(trimmed.len());
    let num_part = trimmed[..split_idx].trim();
    let unit_part = trimmed[split_idx..].trim().to_ascii_lowercase();
    let val: f64 = num_part.parse().ok()?;
    if !val.is_finite() || val <= 0.0 {
        return None;
    }
    let mult: f64 = match unit_part.as_str() {
        "" | "b" | "byte" | "bytes" => 1.0,
        "kib" => 1024.0,
        "kb" => 1_000.0,
        "mib" => 1024.0 * 1024.0,
        "mb" => 1_000_000.0,
        "gib" => 1024.0 * 1024.0 * 1024.0,
        "gb" => 1_000_000_000.0,
        "tib" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        "tb" => 1_000_000_000_000.0,
        _ => return None,
    };
    Some((val * mult).round() as u64)
}

/// Pure function computing `physical_ram_bytes * DUCKDB_MEMORY_LIMIT_RATIO` in MiB without any upper GB cap.
pub fn compute_memory_limit_mib(physical_ram_bytes: u64) -> u64 {
    let target_bytes = (physical_ram_bytes as f64) * DUCKDB_MEMORY_LIMIT_RATIO;
    let mib = (target_bytes / (1024.0 * 1024.0)).round() as u64;
    mib.max(MIN_DUCKDB_MEMORY_LIMIT_MIB)
}

fn resolve_duckdb_memory_limit_mib(fresh_conn: &Connection) -> u64 {
    *DETECTED_MEMORY_LIMIT_MIB.get_or_init(|| {
        let default_setting: Option<String> = fresh_conn
            .query_row("SELECT current_setting('memory_limit')", [], |r| r.get(0))
            .ok();
        let physical_bytes = default_setting
            .as_deref()
            .and_then(parse_duckdb_byte_size)
            .map(|def_bytes| ((def_bytes as f64) / DUCKDB_DEFAULT_MEMORY_RATIO).round() as u64)
            .unwrap_or(8 * 1024 * 1024 * 1024); // 8 GiB fallback only if setting string unparseable
        let limit_mib = compute_memory_limit_mib(physical_bytes);
        log_event(
            "INFO",
            "engine",
            "memory_limit_mib",
            "-",
            limit_mib,
            0,
            "ok",
        );
        limit_mib
    })
}

/// Structured classification of workspace open failures (W6: prevents silent data loss on lock/version mismatch).
#[derive(Debug, Clone)]
pub enum WorkspaceOpenError {
    /// (a) Database file is locked or held by another process. Never quarantine or rename.
    Locked { message: String },
    /// (b) Schema migration from an older workspace version failed and rolled back; backup is preserved.
    MigrationFailed {
        from_version: i32,
        to_version: i32,
        backup_path: PathBuf,
        reason: String,
    },
    /// (c) Workspace `schema_version` is newer than this program supports. Never touch files.
    NewerSchemaVersion {
        found_version: i32,
        supported_version: i32,
    },
    /// (c2) Underlying DuckDB storage/serialization/WAL format version is incompatible with this binary.
    /// Handled identically to `NewerSchemaVersion`: refuse to open, never rename or modify any file, prompt upgrade.
    IncompatibleStorageVersion { detail: String },
    /// Transient or OS-level filesystem permission / disk error (not corruption). Never quarantine.
    Io { message: String },
}

impl WorkspaceOpenError {
    pub fn log_code(&self) -> &'static str {
        match self {
            Self::Locked { .. } => "WORKSPACE_LOCKED",
            Self::MigrationFailed { .. } => "MIGRATION_FAILED",
            Self::NewerSchemaVersion { .. } => "NEWER_SCHEMA_VERSION",
            Self::IncompatibleStorageVersion { .. } => "INCOMPATIBLE_STORAGE_VERSION",
            Self::Io { .. } => "WORKSPACE_IO_ERROR",
        }
    }

    pub fn user_message(&self) -> String {
        match self {
            Self::Locked { message } => message.clone(),
            Self::MigrationFailed {
                from_version,
                to_version,
                backup_path,
                reason,
            } => format!(
                "工作区数据结构从 v{from_version} 迁移至 v{to_version} 时失败，已自动回滚事务并保留完整备份文件：\n{}\n\n失败原因：{reason}",
                backup_path.display()
            ),
            Self::NewerSchemaVersion {
                found_version,
                supported_version,
            } => format!(
                "当前工作区数据版本（v{found_version}）高于本程序支持的版本（v{supported_version}）。为保护已有数据，程序未修改任何文件，请升级表匠（Tablesmith）至最新版本后再打开。"
            ),
            Self::IncompatibleStorageVersion { detail } => format!(
                "当前工作区数据库由更高或不兼容的 DuckDB 存储格式版本创建，本程序无法直接打开。为保护已有数据，程序未重命名或修改任何文件，请升级表匠（Tablesmith）至最新版本后再打开。\n\n底层详情：{detail}"
            ),
            Self::Io { message } => message.clone(),
        }
    }

    pub fn into_app_error(self) -> AppError {
        match &self {
            Self::Locked { .. } => AppError::file_locked(self.user_message()),
            Self::MigrationFailed { .. }
            | Self::NewerSchemaVersion { .. }
            | Self::IncompatibleStorageVersion { .. } => AppError::db(self.user_message()),
            Self::Io { .. } => AppError::io(self.user_message()),
        }
    }
}

enum OpenProbeFailure {
    Locked(String),
    IncompatibleStorageVersion(String),
    Io(String),
    Corrupt,
}

/// Detect DuckDB storage / serialization / WAL format version incompatibility messages
/// so they are never mistaken for file corruption or quarantined.
pub fn is_duckdb_storage_version_incompatibility(err_msg: &str) -> bool {
    let lower = err_msg.to_ascii_lowercase();
    lower.contains("trying to read a database file with storage version number")
        || lower.contains("but we can only read storage versions")
        || lower.contains("unsupported storage version")
        || lower.contains("deprecated serialization version")
        || lower.contains("invalid storage version")
        || lower.contains("failed to read wal of version")
        || lower.contains("duckdb's compiled vector size is")
}

fn classify_duckdb_open_error(db_path: &Path, err: &duckdb::Error) -> OpenProbeFailure {
    let err_str = err.to_string();
    let msg_lower = err_str.to_lowercase();

    // 1. Explicit DuckDB storage / serialization / WAL version incompatibility -> refuse untouched & prompt upgrade
    if is_duckdb_storage_version_incompatibility(&err_str) {
        return OpenProbeFailure::IncompatibleStorageVersion(err_str);
    }

    // 2. Explicit DuckDB / OS lock contention phrases
    if msg_lower.contains("could not set lock")
        || msg_lower.contains("conflicting lock")
        || msg_lower.contains("database is locked")
        || msg_lower.contains("used by another process")
        || msg_lower.contains("sharing violation")
        || msg_lower.contains("resource temporarily unavailable")
        || msg_lower.contains("would block")
    {
        return OpenProbeFailure::Locked(
            "本地工作区数据库正在被另一个进程占用，无法同时写入。请关闭其他表匠进程或释放文件占用后重试。"
                .to_string(),
        );
    }

    // 2. Direct OS file probe to distinguish sharing/permission locks from true file corruption
    if db_path.exists() {
        let mut opts = OpenOptions::new();
        opts.read(true).write(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opts.share_mode(0); // probe exclusive access
        }
        if let Err(io_err) = opts.open(db_path) {
            #[cfg(windows)]
            if matches!(io_err.raw_os_error(), Some(32 | 33)) {
                return OpenProbeFailure::Locked(
                    "本地工作区数据库正在被另一个进程占用，无法同时打开。请关闭其他实例后重试。"
                        .to_string(),
                );
            }
            if io_err.kind() == std::io::ErrorKind::PermissionDenied
                || io_err.kind() == std::io::ErrorKind::WouldBlock
            {
                return OpenProbeFailure::Io(format!(
                    "无法读写本地工作区数据库文件，请检查目录读写权限：{io_err}"
                ));
            }
            return OpenProbeFailure::Io(format!("读取本地工作区文件失败：{io_err}"));
        }
    } else {
        return OpenProbeFailure::Io(format!("无法在应用数据目录创建工作区数据库：{err}"));
    }

    // 3. Explicit filesystem permission / disk space errors reported by DuckDB
    if msg_lower.contains("permission denied")
        || msg_lower.contains("access is denied")
        || msg_lower.contains("no space left")
        || msg_lower.contains("disk full")
        || msg_lower.contains("read-only file system")
    {
        return OpenProbeFailure::Io(format!("本地工作区磁盘访问受阻：{err}"));
    }

    // 4. File exists, is unlocked & read-writable, and DuckDB failed to mount header/WAL/checksum -> Confirmed Corrupt
    OpenProbeFailure::Corrupt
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
        Self::open_classified(app_data_dir).map_err(WorkspaceOpenError::into_app_error)
    }

    pub fn open_classified(app_data_dir: PathBuf) -> Result<Arc<Self>, WorkspaceOpenError> {
        Self::open_with_migrations(app_data_dir, CURRENT_SCHEMA_VERSION, WORKSPACE_MIGRATIONS)
    }

    pub fn open_with_migrations(
        app_data_dir: PathBuf,
        target_version: i32,
        migrations: &[SchemaMigration],
    ) -> Result<Arc<Self>, WorkspaceOpenError> {
        fs::create_dir_all(&app_data_dir).map_err(|e| WorkspaceOpenError::Io {
            message: format!("无法创建工作区数据目录：{e}"),
        })?;
        let tmp_dir = app_data_dir.join("tmp");
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).map_err(|e| WorkspaceOpenError::Io {
            message: format!("无法创建工作区临时溢出目录：{e}"),
        })?;

        let db_path = app_data_dir.join("workspace.duckdb");
        let wal_path = app_data_dir.join("workspace.duckdb.wal");
        let existed_before = db_path.exists();
        let mut recovered = false;

        let quarantine_and_recreate = |db_p: &Path,
                                       wal_p: &Path,
                                       app_dir: &Path,
                                       tmp_p: &Path|
         -> Result<Connection, WorkspaceOpenError> {
            let ts = chrono::Utc::now().timestamp_millis();
            if db_p.exists() {
                let backup = app_dir.join(format!("workspace.duckdb.corrupt.{ts}"));
                fs::rename(db_p, &backup).map_err(|e| WorkspaceOpenError::Io {
                    message: format!("检测到工作区文件损坏，但隔离损坏文件失败（可能被占用）：{e}"),
                })?;
            }
            if wal_p.exists() {
                let backup_wal = app_dir.join(format!("workspace.duckdb.wal.corrupt.{ts}"));
                let _ = fs::rename(wal_p, &backup_wal);
            }
            let fresh = Connection::open(db_p).map_err(|e| WorkspaceOpenError::Io {
                message: format!("重建工作区数据库失败：{e}"),
            })?;
            Self::configure_connection(&fresh, tmp_p)
                .map_err(|e| WorkspaceOpenError::Io { message: e.message })?;
            init_workspace_schema_at_version(&fresh, target_version)
                .map_err(|e| WorkspaceOpenError::Io { message: e.message })?;
            log_event(
                "WARN",
                "engine",
                "workspace_corrupt_recovered",
                "-",
                0,
                0,
                "RECOVERED",
            );
            Ok(fresh)
        };

        let mut conn = match Connection::open(&db_path) {
            Ok(c) => c,
            Err(err) => match classify_duckdb_open_error(&db_path, &err) {
                OpenProbeFailure::Locked(message) => {
                    return Err(WorkspaceOpenError::Locked { message });
                }
                OpenProbeFailure::IncompatibleStorageVersion(detail) => {
                    return Err(WorkspaceOpenError::IncompatibleStorageVersion { detail });
                }
                OpenProbeFailure::Io(message) => {
                    return Err(WorkspaceOpenError::Io { message });
                }
                OpenProbeFailure::Corrupt => {
                    recovered = true;
                    quarantine_and_recreate(&db_path, &wal_path, &app_data_dir, &tmp_dir)?
                }
            },
        };

        if !recovered {
            Self::configure_connection(&conn, &tmp_dir)
                .map_err(|e| WorkspaceOpenError::Io { message: e.message })?;

            if !existed_before {
                init_workspace_schema_at_version(&conn, target_version)
                    .map_err(|e| WorkspaceOpenError::Io { message: e.message })?;
            } else {
                // Inspect existing database metadata state
                let has_meta = table_exists(&conn, "workspace_meta").unwrap_or(false);
                if !has_meta {
                    let existing_tables: i64 = conn
                        .query_row(
                            "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = 'main'",
                            [],
                            |r| r.get(0),
                        )
                        .unwrap_or(-1);
                    if existing_tables == 0 {
                        init_workspace_schema_at_version(&conn, target_version)
                            .map_err(|e| WorkspaceOpenError::Io { message: e.message })?;
                    } else {
                        // Non-empty DuckDB file missing required `workspace_meta` catalog -> corrupt structure
                        drop(conn);
                        recovered = true;
                        conn =
                            quarantine_and_recreate(&db_path, &wal_path, &app_data_dir, &tmp_dir)?;
                    }
                }
            }
        }

        if !recovered {
            let found_ver_res: Result<i32, _> = conn.query_row(
                "SELECT schema_version FROM workspace_meta LIMIT 1",
                [],
                |r| r.get(0),
            );
            let found_version = match found_ver_res {
                Ok(v) => v,
                Err(_) => {
                    // `workspace_meta` exists but has 0 rows or corrupted non-integer schema_version
                    drop(conn);
                    recovered = true;
                    conn = quarantine_and_recreate(&db_path, &wal_path, &app_data_dir, &tmp_dir)?;
                    target_version
                }
            };

            if !recovered {
                if found_version > target_version {
                    // (c) Newer workspace opened by older program: refuse without modifying any file
                    drop(conn);
                    return Err(WorkspaceOpenError::NewerSchemaVersion {
                        found_version,
                        supported_version: target_version,
                    });
                }

                if found_version < target_version {
                    // (b) Older workspace schema: close handles, backup `.duckdb` (+ `.wal`), migrate in 1 transaction
                    drop(conn);
                    let ts = chrono::Utc::now().timestamp_millis();
                    let bak_db =
                        app_data_dir.join(format!("workspace.duckdb.bak-v{found_version}-{ts}"));
                    fs::copy(&db_path, &bak_db).map_err(|e| WorkspaceOpenError::Io {
                        message: format!("迁移前创建工作区备份文件失败：{e}"),
                    })?;
                    if wal_path.exists() {
                        let bak_wal = app_data_dir
                            .join(format!("workspace.duckdb.bak-v{found_version}-{ts}.wal"));
                        fs::copy(&wal_path, &bak_wal).map_err(|e| WorkspaceOpenError::Io {
                            message: format!("迁移前备份工作区 WAL 日志失败：{e}"),
                        })?;
                    }

                    conn = Connection::open(&db_path).map_err(|e| WorkspaceOpenError::Io {
                        message: format!("备份后重新挂载工作区数据库失败：{e}"),
                    })?;
                    Self::configure_connection(&conn, &tmp_dir)
                        .map_err(|e| WorkspaceOpenError::Io { message: e.message })?;

                    conn.execute_batch("BEGIN TRANSACTION;").map_err(|e| {
                        WorkspaceOpenError::MigrationFailed {
                            from_version: found_version,
                            to_version: target_version,
                            backup_path: bak_db.clone(),
                            reason: format!("启动迁移事务失败：{e}"),
                        }
                    })?;

                    let mig_res = (|| -> AppResult<()> {
                        let mut cur = found_version;
                        while cur < target_version {
                            let step = migrations
                                .iter()
                                .find(|m| m.from_version == cur && m.to_version == cur + 1)
                                .ok_or_else(|| {
                                    AppError::db(format!(
                                        "未注册从 v{cur} 升级至 v{} 的迁移脚本",
                                        cur + 1
                                    ))
                                })?;
                            (step.apply)(&conn)?;
                            cur = step.to_version;
                        }
                        let now = chrono::Utc::now().timestamp_millis();
                        conn.execute(
                            "UPDATE workspace_meta SET schema_version = ?, updated_at = ?",
                            duckdb::params![target_version, now],
                        )?;
                        Ok(())
                    })();

                    match mig_res {
                        Ok(()) => {
                            if let Err(commit_err) = conn.execute_batch("COMMIT;") {
                                let _ = conn.execute_batch("ROLLBACK;");
                                drop(conn);
                                return Err(WorkspaceOpenError::MigrationFailed {
                                    from_version: found_version,
                                    to_version: target_version,
                                    backup_path: bak_db,
                                    reason: format!("提交迁移事务失败：{commit_err}"),
                                });
                            }
                            log_event(
                                "INFO",
                                "engine",
                                "workspace_migrated",
                                "-",
                                target_version.max(0) as u64,
                                0,
                                "ok",
                            );
                        }
                        Err(err) => {
                            let _ = conn.execute_batch("ROLLBACK;");
                            drop(conn);
                            return Err(WorkspaceOpenError::MigrationFailed {
                                from_version: found_version,
                                to_version: target_version,
                                backup_path: bak_db,
                                reason: err.message,
                            });
                        }
                    }
                }

                // Ensure all baseline catalog tables exist idempotently
                init_workspace_schema_at_version(&conn, target_version)
                    .map_err(|e| WorkspaceOpenError::Io { message: e.message })?;
            }
        }

        // Clean up any orphaned temp_views from previous crash
        Self::cleanup_orphan_temp_views(&conn)
            .map_err(|e| WorkspaceOpenError::Io { message: e.message })?;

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
                        "UPDATE workspace_meta SET last_export_dir = ?, updated_at = ?",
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
        let tmp_dir =
            std::env::temp_dir().join(format!("tablesmith-mem-{}", crate::security::new_hex_id()));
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

    fn configure_connection(conn: &Connection, tmp_dir: &Path) -> AppResult<()> {
        let limit_mib = resolve_duckdb_memory_limit_mib(conn);
        let cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        let threads = cpus.clamp(2, 8);
        let tmp_escaped = tmp_dir.to_string_lossy().replace('\'', "''");

        conn.execute_batch(&format!(
            "SET autoinstall_known_extensions = false;
             SET autoload_known_extensions = false;
             SET memory_limit = '{limit_mib}MiB';
             SET temp_directory = '{tmp_escaped}';
             SET threads = {threads};
             SET preserve_insertion_order = true;
             SET enable_external_access = false;"
        ))?;
        register_scalar_functions(conn)?;
        Ok(())
    }

    fn cleanup_orphan_temp_views(conn: &Connection) -> AppResult<()> {
        let mut stmt = conn
            .prepare("SELECT temp_sheet_id, physical_table, physical_meta_table FROM temp_views")?;
        let rows: Vec<(String, String, Option<String>)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .filter_map(Result::ok)
            .collect();
        for (tid, phys, meta) in rows {
            if validate_physical_table_name(&phys).is_ok() {
                let _ = conn.execute(&format!("DROP TABLE IF EXISTS {phys}"), []);
            }
            if let Some(mt) = meta
                && validate_physical_table_name(&mt).is_ok()
            {
                let _ = conn.execute(&format!("DROP TABLE IF EXISTS {mt}"), []);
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
        ) && let Ok(list) = serde_json::from_str::<Vec<String>>(&json_str)
        {
            for p in list {
                roots.push(PathBuf::from(p));
            }
        }
        roots
    }

    pub fn cleanup_tmp_dir(&self) {
        let _ = fs::remove_dir_all(&self.tmp_dir);
    }

    pub fn store_pending_formula_maps(&self, dataset_id: String, maps: Vec<SheetFormulaCoordMap>) {
        if let Ok(mut guard) = self.pending_formula_maps.lock() {
            guard.insert(dataset_id, maps);
        }
    }

    pub fn take_pending_formula_maps(&self, dataset_id: &str) -> Option<Vec<SheetFormulaCoordMap>> {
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

    #[test]
    fn memory_limit_pure_calculation_scales_at_40_percent_without_fixed_cap() {
        assert_eq!(parse_duckdb_byte_size("25.6 GiB"), Some(27_487_790_694));
        assert_eq!(parse_duckdb_byte_size("1024 MiB"), Some(1_073_741_824));
        assert_eq!(parse_duckdb_byte_size("16 GB"), Some(16_000_000_000));
        assert_eq!(parse_duckdb_byte_size("invalid"), None);

        // 8 GiB -> 3276.8 MiB -> 3277 MiB
        assert_eq!(compute_memory_limit_mib(8 * 1024 * 1024 * 1024), 3277);
        // 16 GiB -> 6553.6 MiB -> 6554 MiB (exceeds old 4 GB cap!)
        assert_eq!(compute_memory_limit_mib(16 * 1024 * 1024 * 1024), 6554);
        // 32 GiB -> 13107.2 MiB -> 13107 MiB
        assert_eq!(compute_memory_limit_mib(32 * 1024 * 1024 * 1024), 13_107);
        // 64 GiB -> 26214.4 MiB -> 26214 MiB
        assert_eq!(compute_memory_limit_mib(64 * 1024 * 1024 * 1024), 26_214);
        // Tiny anomalous input -> 256 MiB defensive floor
        assert_eq!(compute_memory_limit_mib(10 * 1024 * 1024), 256);
    }

    fn mig_v1_to_v2_ok(conn: &Connection) -> AppResult<()> {
        conn.execute_batch(
            "CREATE TABLE migration_audit_v2 (note VARCHAR NOT NULL);
             INSERT INTO migration_audit_v2 VALUES ('upgraded_to_v2');",
        )?;
        Ok(())
    }

    fn mig_v2_to_v3_fail(_conn: &Connection) -> AppResult<()> {
        Err(AppError::db("模拟 v2->v3 迁移失败"))
    }

    #[test]
    fn workspace_open_classifies_lock_migration_rollback_newer_and_corruption() {
        // --- Setup a real v1 workspace with user data ---
        let dir_b =
            std::env::temp_dir().join(format!("ts-w6-mig-{}", crate::security::new_hex_id()));
        {
            let pool_v1 = DbPool::open_with_migrations(dir_b.clone(), 1, &[]).expect("open v1");
            assert!(!pool_v1.recovered_from_corruption());
            let conn = pool_v1.write_lock().expect("lock v1");
            conn.execute(
                "INSERT INTO datasets (dataset_id, file_name, file_type, source_path_hash, import_notes, created_at) VALUES ('0123456789abcdef0123456789abcdef', 'keep.csv', 'csv', 'hash', '[]', 1000)",
                [],
            )
            .expect("seed user dataset");
        }

        // --- (a) Locked / occupied database must NOT quarantine or rename ---
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let db_file = dir_b.join("workspace.duckdb");
            let exclusive_guard = OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(0)
                .open(&db_file)
                .expect("acquire exclusive Windows lock");
            let locked_res = DbPool::open_with_migrations(dir_b.clone(), 1, &[]);
            assert!(matches!(locked_res, Err(WorkspaceOpenError::Locked { .. })));
            // Verify zero `.corrupt.*` quarantine files were created
            let corrupt_cnt = fs::read_dir(&dir_b)
                .expect("read_dir")
                .filter_map(Result::ok)
                .filter(|e| e.file_name().to_string_lossy().contains("corrupt"))
                .count();
            assert_eq!(corrupt_cnt, 0);
            drop(exclusive_guard);
        }

        // --- (b1) Failed multi-step migration (v1 -> v2 ok, v2 -> v3 fails) rolls back & keeps backup ---
        let failing_chain = [
            SchemaMigration {
                from_version: 1,
                to_version: 2,
                description: "v1 to v2",
                apply: mig_v1_to_v2_ok,
            },
            SchemaMigration {
                from_version: 2,
                to_version: 3,
                description: "v2 to v3 fail",
                apply: mig_v2_to_v3_fail,
            },
        ];
        let fail_res = DbPool::open_with_migrations(dir_b.clone(), 3, &failing_chain);
        match fail_res {
            Err(WorkspaceOpenError::MigrationFailed {
                from_version,
                to_version,
                backup_path,
                ..
            }) => {
                assert_eq!(from_version, 1);
                assert_eq!(to_version, 3);
                assert!(backup_path.is_file());
                assert!(
                    backup_path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .starts_with("workspace.duckdb.bak-v1-")
                );
            }
            other => panic!("expected MigrationFailed, got {:?}", other.err()),
        }

        // Verify v1 database rolled back cleanly (`schema_version == 1`, `migration_audit_v2` NOT committed, user dataset intact!)
        {
            let pool_still_v1 = DbPool::open_with_migrations(dir_b.clone(), 1, &[])
                .expect("reopen v1 after rollback");
            assert!(!pool_still_v1.recovered_from_corruption());
            let conn = pool_still_v1.write_lock().expect("lock");
            assert!(!table_exists(&conn, "migration_audit_v2").expect("check rolled-back table"));
            let ds_cnt: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM datasets WHERE file_name = 'keep.csv'",
                    [],
                    |r| r.get(0),
                )
                .expect("dataset count");
            assert_eq!(ds_cnt, 1);
        }

        // --- (b2) Successful migration (v1 -> v2) updates schema_version, creates backup, preserves data ---
        let ok_chain = [SchemaMigration {
            from_version: 1,
            to_version: 2,
            description: "v1 to v2",
            apply: mig_v1_to_v2_ok,
        }];
        {
            let pool_v2 =
                DbPool::open_with_migrations(dir_b.clone(), 2, &ok_chain).expect("migrate v1->v2");
            assert!(!pool_v2.recovered_from_corruption());
            let conn = pool_v2.write_lock().expect("lock v2");
            let ver: i32 = conn
                .query_row(
                    "SELECT schema_version FROM workspace_meta LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .expect("ver");
            assert_eq!(ver, 2);
            let note: String = conn
                .query_row("SELECT note FROM migration_audit_v2 LIMIT 1", [], |r| {
                    r.get(0)
                })
                .expect("note");
            assert_eq!(note, "upgraded_to_v2");
        }

        // --- (c) Older program (target_version = 1) opening newer workspace (schema_version = 2) refuses cleanly ---
        let newer_res = DbPool::open_with_migrations(dir_b.clone(), 1, &[]);
        assert!(matches!(
            newer_res,
            Err(WorkspaceOpenError::NewerSchemaVersion {
                found_version: 2,
                supported_version: 1
            })
        ));
        // Still intact at v2 without any `.corrupt.*` file
        let corrupt_cnt = fs::read_dir(&dir_b)
            .expect("read_dir")
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains("corrupt"))
            .count();
        assert_eq!(corrupt_cnt, 0);
        let _ = fs::remove_dir_all(&dir_b);

        // --- (d) Confirmed file corruption quarantines `.corrupt.<ts>` and recreates fresh workspace ---
        let dir_d =
            std::env::temp_dir().join(format!("ts-w6-corrupt-{}", crate::security::new_hex_id()));
        fs::create_dir_all(&dir_d).expect("create dir_d");
        fs::write(
            dir_d.join("workspace.duckdb"),
            b"NOT_A_VALID_DUCKDB_HEADER_123456",
        )
        .expect("write corrupt db");
        let recovered_pool =
            DbPool::open_with_migrations(dir_d.clone(), 1, &[]).expect("recover corrupt db");
        assert!(recovered_pool.recovered_from_corruption());
        let quarantined = fs::read_dir(&dir_d)
            .expect("read_dir")
            .filter_map(Result::ok)
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("workspace.duckdb.corrupt.")
            })
            .count();
        assert_eq!(quarantined, 1);
        drop(recovered_pool);
        let _ = fs::remove_dir_all(&dir_d);
    }

    /// Recomputes DuckDB's 8-byte block checksum (`duckdb/src/common/checksum.cpp`) over a 4096-byte file header block.
    fn recompute_duckdb_header_block_checksum(block: &mut [u8]) {
        assert_eq!(block.len(), 4096);
        let mut result: u64 = 5381;
        for chunk in block[8..4096].as_chunks::<8>().0 {
            let word = u64::from_le_bytes(*chunk);
            result ^= word.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        }
        block[0..8].copy_from_slice(&result.to_le_bytes());
    }

    #[test]
    fn duckdb_incompatible_storage_version_refuses_open_without_touching_files() {
        // 1. Unit-check classifier patterns vs genuine corruption messages
        assert!(is_duckdb_storage_version_incompatibility(
            "IO Error: Trying to read a database file with storage version number 9999, but we can only read storage versions between 64 and 69."
        ));
        assert!(is_duckdb_storage_version_incompatibility(
            "Invalid Input Error: Unsupported Storage Version '2000' in the database header!"
        ));
        assert!(is_duckdb_storage_version_incompatibility(
            "Invalid Input Error: Deprecated Serialization Version '99' is not found!"
        ));
        assert!(is_duckdb_storage_version_incompatibility(
            "IO Error: Failed to read WAL of version 99 - can only read version 1, 2 and 3 (encrypted)"
        ));
        assert!(!is_duckdb_storage_version_incompatibility(
            "IO Error: The file \"workspace.duckdb\" exists, but it is not a valid DuckDB database file!"
        ));
        assert!(!is_duckdb_storage_version_incompatibility(
            "Corrupt database file: checksum mismatch in block"
        ));

        // 2. End-to-end test A: real `.duckdb` file with MainHeader `version_number` bumped to 9999
        let dir_m = std::env::temp_dir().join(format!(
            "ts-storage-ver-main-{}",
            crate::security::new_hex_id()
        ));
        {
            let pool = DbPool::open_with_migrations(dir_m.clone(), 1, &[]).expect("create db");
            drop(pool);
        }
        let db_file_m = dir_m.join("workspace.duckdb");
        let wal_file_m = dir_m.join("workspace.duckdb.wal");
        let mut raw_m = fs::read(&db_file_m).expect("read db_file_m");
        assert!(raw_m.len() >= 12_288 && &raw_m[8..12] == b"DUCK");
        raw_m[12..20].copy_from_slice(&9999_u64.to_le_bytes());
        recompute_duckdb_header_block_checksum(&mut raw_m[0..4096]);
        fs::write(&db_file_m, &raw_m).expect("write patched MainHeader db");
        let wal_sentinel = b"KEEP_WAL_UNTOUCHED";
        fs::write(&wal_file_m, wal_sentinel).expect("write wal sentinel");

        let res_m = DbPool::open_classified(dir_m.clone());
        match res_m {
            Err(err @ WorkspaceOpenError::IncompatibleStorageVersion { .. }) => {
                let msg = err.user_message();
                assert!(
                    msg.contains("升级") && msg.contains("未重命名或修改任何文件"),
                    "unexpected user message: {msg}"
                );
            }
            other => panic!(
                "expected IncompatibleStorageVersion for MainHeader 9999, got {:?}",
                other.err()
            ),
        }
        // Files must remain untouched byte-for-byte with zero `.corrupt.*` or `.bak-*` files
        assert_eq!(fs::read(&db_file_m).expect("db intact"), raw_m);
        assert_eq!(fs::read(&wal_file_m).expect("wal intact"), wal_sentinel);
        let extra_m = fs::read_dir(&dir_m)
            .expect("read_dir")
            .filter_map(Result::ok)
            .filter(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                n.contains("corrupt") || n.contains(".bak-")
            })
            .count();
        assert_eq!(extra_m, 0);
        let _ = fs::remove_dir_all(&dir_m);

        // 3. End-to-end test B: DuckDB 2.0+ layout (`MainHeader.version_number == 999` DEPRECATED,
        //    `DatabaseHeader.storage_compatibility` in blocks 1 & 2 bumped to future version 2000)
        let dir_dh = std::env::temp_dir().join(format!(
            "ts-storage-ver-dbh-{}",
            crate::security::new_hex_id()
        ));
        {
            let pool = DbPool::open_with_migrations(dir_dh.clone(), 1, &[]).expect("create db");
            drop(pool);
        }
        let db_file_dh = dir_dh.join("workspace.duckdb");
        let mut raw_dh = fs::read(&db_file_dh).expect("read db_file_dh");
        // Verify DuckDB 2.0 wrote 999 (`StorageVersion::DEPRECATED`) in MainHeader[12..20]
        assert_eq!(
            u64::from_le_bytes(raw_dh[12..20].try_into().expect("ver")),
            999
        );
        // DatabaseHeader layout after 8-byte block checksum:
        // iteration(8) + meta_block(8) + free_list(8) + block_count(8) + block_alloc_size(8) + vector_size(8) = 48 bytes -> storage_compatibility at +56
        for block_start in [4096usize, 8192usize] {
            let ver_off = block_start + 8 + 48;
            raw_dh[ver_off..ver_off + 8].copy_from_slice(&2000_u64.to_le_bytes());
            recompute_duckdb_header_block_checksum(&mut raw_dh[block_start..block_start + 4096]);
        }
        fs::write(&db_file_dh, &raw_dh).expect("write patched DatabaseHeader db");

        let res_dh = DbPool::open_classified(dir_dh.clone());
        assert!(
            matches!(
                res_dh,
                Err(WorkspaceOpenError::IncompatibleStorageVersion { .. })
            ),
            "expected IncompatibleStorageVersion for DatabaseHeader 2000, got {:?}",
            res_dh.err()
        );
        assert_eq!(fs::read(&db_file_dh).expect("db intact"), raw_dh);
        let extra_dh = fs::read_dir(&dir_dh)
            .expect("read_dir")
            .filter_map(Result::ok)
            .filter(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                n.contains("corrupt") || n.contains(".bak-")
            })
            .count();
        assert_eq!(extra_dh, 0);
        let _ = fs::remove_dir_all(&dir_dh);
    }
}
