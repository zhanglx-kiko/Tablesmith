use std::collections::HashMap;
use std::time::Instant;

use duckdb::Connection;

use crate::engine::ingest::emit_progress;
use crate::engine::pool::compute_spelling_key;
use crate::engine::query_builder::build_query_parts;
use crate::engine::schema::ResolvedSheet;
use crate::error::AppResult;
use crate::tasks::TaskGuard;
use crate::types::{
    ColumnProfile, FillMissingStrategy, HealthFinding, HealthFindingType, HealthReport,
    HealthSeverity, RecipeStep, TaskProgressPayload, ValueMode, VariantCandidate,
};

const MAX_SAMPLES: usize = 20;

const DUCK_WS_CHARS: &str =
    "' ' || chr(9) || chr(10) || chr(13) || chr(160) || chr(12288) || chr(65279) || chr(8203)";

fn sql_trim(expr: &str) -> String {
    // Pure-ASCII strings (strlen == length) never contain Unicode spaces (\u00A0, \u3000, \uFEFF, \u200B);
    // fast-path already-trimmed ASCII cells with zero allocations and 1-arg C++ `trim()` otherwise.
    format!(
        "CASE WHEN {expr} = '' THEN '' WHEN strlen({expr}) = length({expr}) THEN CASE WHEN ascii({expr}) > 32 AND ascii(right({expr}, 1)) > 32 THEN {expr} ELSE trim({expr}) END ELSE trim({expr}, {DUCK_WS_CHARS}) END"
    )
}

fn sql_is_excel_error(expr: &str) -> String {
    format!(
        "(left({expr}, 1) = '#' AND {expr} IN ('#NULL!','#DIV/0!','#VALUE!','#REF!','#NAME?','#NUM!','#N/A','#GETTING_DATA','#SPILL!','#CALC!','#FIELD!','#CONNECT!','#BLOCKED!','#UNKNOWN!'))"
    )
}

/// Pure C++ DuckDB pre-filter before falling back to `ts_is_exact_num`:
/// When `n_c IS NOT NULL` (RL-01 already passed), a bare exact number never contains currency,
/// commas, parens, percent, spaces, leading/trailing dots, or multi-digit leading zeros.
fn sql_is_non_exact_num(trimmed_expr: &str) -> String {
    format!(
        "CASE WHEN contains({trimmed_expr}, ',') OR contains({trimmed_expr}, '%') OR contains({trimmed_expr}, '(') OR contains({trimmed_expr}, '$') OR contains({trimmed_expr}, '¥') OR contains({trimmed_expr}, '￥') OR contains({trimmed_expr}, '€') OR contains({trimmed_expr}, '£') OR contains({trimmed_expr}, '₩') OR contains({trimmed_expr}, '฿') OR contains({trimmed_expr}, ' ') OR left({trimmed_expr}, 1) = '.' OR right({trimmed_expr}, 1) = '.' OR left({trimmed_expr}, 2) IN ('00','01','02','03','04','05','06','07','08','09') OR left({trimmed_expr}, 3) IN ('+00','+01','+02','+03','+04','+05','+06','+07','+08','+09','-00','-01','-02','-03','-04','-05','-06','-07','-08','-09') THEN NOT ts_is_exact_num({trimmed_expr}) ELSE FALSE END"
    )
}

/// Pure C++ fast-path equivalent of `ts_dedupe_key(col)`:
/// Strings not starting with a digit/`+`/`-` can never parse as a number or numeric date,
/// so they bypass the Rust UDF completely with identical `'"' || lower(col)` output.
fn sql_dedupe_key_fast(raw: &str, has_num: bool, num: &str, has_date: bool, dt: &str) -> String {
    if has_num {
        let non_exact = sql_is_non_exact_num(raw);
        format!(
            "CASE WHEN {raw} = '' THEN '' WHEN ({num}) IS NOT NULL AND NOT ({non_exact}) THEN '#' || CAST({num} AS VARCHAR) WHEN left({raw}, 1) IN ('0','1','2','3','4','5','6','7','8','9','+','-') THEN ts_dedupe_key({raw}) ELSE '\"' || lower({raw}) END"
        )
    } else if has_date {
        format!(
            "CASE WHEN {raw} = '' THEN '' WHEN ({dt}) IS NOT NULL THEN '@' || CAST({dt} AS VARCHAR) WHEN left({raw}, 1) IN ('0','1','2','3','4','5','6','7','8','9','+','-') THEN ts_dedupe_key({raw}) ELSE '\"' || lower({raw}) END"
        )
    } else {
        format!(
            "CASE WHEN {raw} = '' THEN '' WHEN left({raw}, 1) IN ('0','1','2','3','4','5','6','7','8','9','+','-') THEN ts_dedupe_key({raw}) ELSE '\"' || lower({raw}) END"
        )
    }
}

/// Pure C++ fast-path equivalent of `ts_date_shape(col)` covering common ISO/slash/compact dates.
fn sql_date_shape_fast(raw: &str) -> String {
    let t = sql_trim(raw);
    format!(
        "CASE WHEN length({t}) = 10 AND substr({t}, 5, 1) = '-' AND substr({t}, 8, 1) = '-' AND TRY_CAST(substr({t}, 1, 4) AS INT) IS NOT NULL AND TRY_CAST(substr({t}, 6, 2) AS INT) IS NOT NULL AND TRY_CAST(substr({t}, 9, 2) AS INT) IS NOT NULL THEN '4-2-2' WHEN length({t}) = 19 AND substr({t}, 5, 1) = '-' AND substr({t}, 8, 1) = '-' AND substr({t}, 11, 1) = ' ' AND substr({t}, 14, 1) = ':' AND substr({t}, 17, 1) = ':' AND TRY_CAST(substr({t}, 1, 4) AS INT) IS NOT NULL THEN '4-2-2 2:2:2' WHEN length({t}) = 10 AND substr({t}, 5, 1) = '/' AND substr({t}, 8, 1) = '/' AND TRY_CAST(substr({t}, 1, 4) AS INT) IS NOT NULL AND TRY_CAST(substr({t}, 6, 2) AS INT) IS NOT NULL AND TRY_CAST(substr({t}, 9, 2) AS INT) IS NOT NULL THEN '4/2/2' WHEN length({t}) = 8 AND TRY_CAST({t} AS INT) IS NOT NULL THEN '8' ELSE ts_date_shape({raw}) END"
    )
}

/// Run all 11 read-only vectorized data health rules (SRS §5.3.2 & SDD §4.3 #2),
/// including embedded section-heading row exemption (`>= 3` numeric cols, `> 80%` non-numeric,
/// and at least 1 non-empty text cell).
/// Uses a single vectorized multi-column scan for per-column counts & ratios, plus early-exit
/// `LIMIT 20` sample probes only for triggered rules, keeping 1M-row health checks <= 4.0s.
pub fn run_health_check_on_sheet<F>(
    conn: &Connection,
    sheet: &ResolvedSheet,
    task_id: &str,
    guard: &TaskGuard,
    mut on_progress: F,
) -> AppResult<HealthReport>
where
    F: FnMut(TaskProgressPayload),
{
    let col_count = sheet.headers.len();
    let total_rows = sheet.row_count;
    let mut last_emit = Instant::now();

    emit_progress(
        &mut on_progress,
        &mut last_emit,
        task_id,
        "computing",
        0,
        Some(total_rows),
        "正在执行 11 类只读数据体检…".to_string(),
        true,
    );

    if total_rows == 0 || col_count == 0 {
        return Ok(HealthReport {
            sheet_id: sheet.sheet_id.clone(),
            total_rows: 0,
            error_count: 0,
            warn_count: 0,
            info_count: 0,
            findings: Vec::new(),
        });
    }

    let all_cols: Vec<usize> = (0..col_count).collect();
    let parts = build_query_parts(sheet, &[], &[], ValueMode::Raw, &all_cols, &[])?;

    // Embedded section-heading row exemption predicate (SRS §5.3.2):
    // When sheet has >= 3 numeric-profiled columns, any row where > 80% of numeric columns
    // are non-numeric AND at least 1 cell is non-empty text is exempted from
    // `missing`, `numberAsText`, `nonNumeric`, and `outlier`.
    let numeric_cols: Vec<usize> = sheet
        .column_profiles
        .iter()
        .enumerate()
        .filter(|(_, p)| **p == ColumnProfile::Number)
        .map(|(i, _)| i)
        .collect();

    let any_non_empty_sql: String = (0..col_count)
        .map(|i| format!("{} <> ''", sql_trim(&parts.eff_raw(sheet, i))))
        .collect::<Vec<_>>()
        .join(" OR ");

    let is_section_row_sql = if numeric_cols.len() >= 3 {
        let non_num_sum: Vec<String> = numeric_cols
            .iter()
            .map(|&i| {
                format!(
                    "(CASE WHEN ({}) IS NULL THEN 1 ELSE 0 END)",
                    parts.eff_num(sheet, i)
                )
            })
            .collect();
        let threshold = (numeric_cols.len() as f64) * 0.8;
        format!(
            "(({}) > {threshold} AND ({any_non_empty_sql}))",
            non_num_sum.join(" + ")
        )
    } else {
        "FALSE".to_string()
    };

    let mut findings: Vec<HealthFinding> = Vec::new();
    let mut seq = 0usize;
    let mut next_id = |kind: &str| {
        seq += 1;
        format!("hf_{kind}_{seq}")
    };

    // ==================== Pass 1: Single Vectorized Scan for Per-Column Counts & Ratios ====================
    // Computes each column's trimmed string `__t_c` and the row-level section-heading flag `__is_sec`
    // ONCE per row in an inner subquery (eliminating ~1,125 redundant Unicode trims per row!).
    // 8 slots per column + 1 trailing slot for total section rows:
    //   0: non_empty (non-section rows)
    //   1: num_ok    (non-section rows)
    //   2: date_ok   (non-section rows)
    //   3: formulaError
    //   4: whitespace
    //   5: numberAsText (non-section rows)
    //   6: nonNumeric   (non-section rows)
    //   7: missing      (non-section rows)
    guard.check_cancelled()?;
    let mut col_non_empty = vec![0u64; col_count];
    let mut col_num_ok = vec![0u64; col_count];
    let mut col_date_ok = vec![0u64; col_count];
    let section_row_count: u64;

    {
        const SLOTS: usize = 8;
        let mut inner_proj: Vec<String> = Vec::with_capacity(col_count * 4);
        for c in 0..col_count {
            let raw = parts.eff_raw(sheet, c);
            let flags = sheet.companion_flags.get(c).copied().unwrap_or_default();
            inner_proj.push(format!("{raw} AS __r_{c}"));
            inner_proj.push(format!("{} AS __t_{c}", sql_trim(&raw)));
            if flags.has_num || total_rows <= 1_000 {
                inner_proj.push(format!("{} AS __n_{c}", parts.eff_num(sheet, c)));
            }
            if flags.has_date || (total_rows <= 1_000 && !flags.has_num) {
                inner_proj.push(format!("{} AS __d_{c}", parts.eff_date(sheet, c)));
            }
        }

        let inner_sec_expr = if numeric_cols.len() >= 3 {
            let non_num_sum: Vec<String> = numeric_cols
                .iter()
                .map(|&i| format!("(CASE WHEN __n_{i} IS NULL THEN 1 ELSE 0 END)"))
                .collect();
            let threshold = (numeric_cols.len() as f64) * 0.8;
            let any_non_empty_t: String = (0..col_count)
                .map(|i| format!("__t_{i} <> ''"))
                .collect::<Vec<_>>()
                .join(" OR ");
            format!(
                "(({}) > {threshold} AND ({any_non_empty_t}))",
                non_num_sum.join(" + ")
            )
        } else {
            "FALSE".to_string()
        };

        let mut exprs: Vec<String> = Vec::with_capacity(col_count * SLOTS + 1);
        for c in 0..col_count {
            let r_col = format!("__r_{c}");
            let t_col = format!("__t_{c}");
            let n_col = format!("__n_{c}");
            let d_col = format!("__d_{c}");
            let excel_err = sql_is_excel_error(&r_col);
            let flags = sheet.companion_flags.get(c).copied().unwrap_or_default();

            // 0: non_empty
            exprs.push(format!(
                "COUNT(*) FILTER (WHERE NOT __is_sec AND {t_col} <> '')"
            ));
            // 1: num_ok
            if flags.has_num || total_rows <= 1_000 {
                exprs.push(format!(
                    "COUNT(*) FILTER (WHERE NOT __is_sec AND {n_col} IS NOT NULL)"
                ));
            } else {
                exprs.push("CAST(0 AS BIGINT)".to_string());
            }
            // 2: date_ok
            if flags.has_date || (total_rows <= 1_000 && !flags.has_num) {
                exprs.push(format!(
                    "COUNT(*) FILTER (WHERE NOT __is_sec AND {d_col} IS NOT NULL)"
                ));
            } else {
                exprs.push("CAST(0 AS BIGINT)".to_string());
            }
            // 3: formulaError
            exprs.push(format!("COUNT(*) FILTER (WHERE {excel_err})"));
            // 4: whitespace
            exprs.push(format!(
                "COUNT(*) FILTER (WHERE {r_col} <> '' AND {t_col} <> {r_col})"
            ));
            // 5: numberAsText (non-section rows)
            if flags.has_num || total_rows <= 1_000 {
                let non_exact = sql_is_non_exact_num(&t_col);
                exprs.push(format!(
                    "COUNT(*) FILTER (WHERE NOT __is_sec AND {r_col} <> '' AND {n_col} IS NOT NULL AND ({non_exact}))"
                ));
            } else {
                exprs.push("CAST(0 AS BIGINT)".to_string());
            }
            // 6: nonNumeric (non-section rows)
            if flags.has_num || total_rows <= 1_000 {
                exprs.push(format!(
                    "COUNT(*) FILTER (WHERE NOT __is_sec AND {t_col} <> '' AND NOT {excel_err} AND {n_col} IS NULL)"
                ));
            } else {
                exprs.push("CAST(0 AS BIGINT)".to_string());
            }
            // 7: missing (non-section rows)
            exprs.push(format!(
                "COUNT(*) FILTER (WHERE NOT __is_sec AND {t_col} = '')"
            ));
        }
        // Trailing slot: total section-heading rows (if 0, downstream outlier scan skips section predicate!)
        exprs.push("COUNT(*) FILTER (WHERE __is_sec)".to_string());

        let scan_sql = format!(
            "{}SELECT {} FROM (SELECT *, ({inner_sec_expr}) AS __is_sec FROM (SELECT {} {}) __p1_raw) __p1",
            parts.cte,
            exprs.join(", "),
            inner_proj.join(", "),
            parts.from_joins
        );
        let counts: Vec<u64> = conn.query_row(&scan_sql, [], |r| {
            let mut out = Vec::with_capacity(col_count * SLOTS + 1);
            for i in 0..(col_count * SLOTS + 1) {
                out.push(r.get::<_, i64>(i)?.max(0) as u64);
            }
            Ok(out)
        })?;
        section_row_count = counts[col_count * SLOTS];

        for c in 0..col_count {
            let base = c * SLOTS;
            let non_empty = counts[base];
            let num_ok = counts[base + 1];
            let date_ok = counts[base + 2];
            col_non_empty[c] = non_empty;
            col_num_ok[c] = num_ok;
            col_date_ok[c] = date_ok;

            let num_ratio = if non_empty > 0 {
                (num_ok as f64) / (non_empty as f64)
            } else {
                0.0
            };
            let fill_ratio = (non_empty as f64) / (total_rows as f64);

            let header = &sheet.headers[c];
            let raw = parts.eff_raw(sheet, c);
            let num = parts.eff_num(sheet, c);

            // Rule 2: formulaError
            let cnt_formula = counts[base + 3];
            if cnt_formula > 0 {
                let samples = query_first_row_samples(
                    conn,
                    &parts.cte,
                    &parts.from_joins,
                    &format!("ts_is_excel_error({raw})"),
                )?;
                findings.push(HealthFinding {
                    id: next_id("formulaError"),
                    kind: HealthFindingType::FormulaError,
                    severity: HealthSeverity::Error,
                    column: Some(header.clone()),
                    col_idx: Some(c),
                    count: cnt_formula,
                    message: format!(
                        "检测到 {cnt_formula} 个 Excel 公式错误值（如 #DIV/0!、#VALUE!、#N/A）"
                    ),
                    sample_rows: samples,
                    variant_candidates: None,
                    suggested_step: None,
                });
            }

            // Rule 4: whitespace
            let cnt_ws = counts[base + 4];
            if cnt_ws > 0 {
                let samples = query_first_row_samples(
                    conn,
                    &parts.cte,
                    &parts.from_joins,
                    &format!("{raw} <> '' AND ts_trim_ws({raw}) <> {raw}"),
                )?;
                findings.push(HealthFinding {
                    id: next_id("whitespace"),
                    kind: HealthFindingType::Whitespace,
                    severity: HealthSeverity::Warn,
                    column: Some(header.clone()),
                    col_idx: Some(c),
                    count: cnt_ws,
                    message: format!("存在 {cnt_ws} 个包含首尾空格、全角空格或不可见空白的单元格"),
                    sample_rows: samples,
                    variant_candidates: None,
                    suggested_step: Some(RecipeStep::Trim {
                        cols: Some(vec![header.clone()]),
                    }),
                });
            }

            // Rule 5: numberAsText (SRS §5.3.2 #5: >= 90% numeric column)
            let cnt_num_txt = counts[base + 5];
            if cnt_num_txt > 0 && num_ratio >= 0.90 {
                let samples = query_first_row_samples(
                    conn,
                    &parts.cte,
                    &parts.from_joins,
                    &format!(
                        "NOT ({is_section_row_sql}) AND {raw} <> '' AND ({num}) IS NOT NULL AND NOT ts_is_exact_num(ts_trim_ws({raw}))"
                    ),
                )?;
                findings.push(HealthFinding {
                    id: next_id("numberAsText"),
                    kind: HealthFindingType::NumberAsText,
                    severity: HealthSeverity::Warn,
                    column: Some(header.clone()),
                    col_idx: Some(c),
                    count: cnt_num_txt,
                    message: format!(
                        "发现 {cnt_num_txt} 个带千分位、货币符号、括号负号或百分号的文本型数字"
                    ),
                    sample_rows: samples,
                    variant_candidates: None,
                    suggested_step: Some(RecipeStep::NormalizeNumbers {
                        cols: vec![header.clone()],
                    }),
                });
            }

            // Rule 6: nonNumeric (SRS §5.3.2 #6: >= 90% numeric column & >= 5 non-empty rows)
            let cnt_non_num = counts[base + 6];
            if cnt_non_num > 0 && non_empty >= 5 && num_ratio >= 0.90 {
                let samples = query_first_row_samples(
                    conn,
                    &parts.cte,
                    &parts.from_joins,
                    &format!(
                        "NOT ({is_section_row_sql}) AND ts_trim_ws({raw}) <> '' AND NOT ts_is_excel_error({raw}) AND ({num}) IS NULL"
                    ),
                )?;
                findings.push(HealthFinding {
                    id: next_id("nonNumeric"),
                    kind: HealthFindingType::NonNumeric,
                    severity: HealthSeverity::Warn,
                    column: Some(header.clone()),
                    col_idx: Some(c),
                    count: cnt_non_num,
                    message: format!("数值列中混入 {cnt_non_num} 个无法解析为数字的文本值"),
                    sample_rows: samples,
                    variant_candidates: None,
                    suggested_step: None,
                });
            }

            // Rule 10: missing (SRS §5.3.2 #10: column non-empty fill rate >= 50%)
            let cnt_missing = counts[base + 7];
            if cnt_missing > 0 && cnt_missing < total_rows && fill_ratio >= 0.50 {
                let samples = query_first_row_samples(
                    conn,
                    &parts.cte,
                    &parts.from_joins,
                    &format!("NOT ({is_section_row_sql}) AND ts_trim_ws({raw}) = ''"),
                )?;
                findings.push(HealthFinding {
                    id: next_id("missing"),
                    kind: HealthFindingType::Missing,
                    severity: HealthSeverity::Info,
                    column: Some(header.clone()),
                    col_idx: Some(c),
                    count: cnt_missing,
                    message: format!(
                        "存在 {cnt_missing} 个空值单元格（占比 {:.1}%）",
                        (cnt_missing as f64 * 100.0) / (total_rows as f64)
                    ),
                    sample_rows: samples,
                    variant_candidates: None,
                    suggested_step: Some(RecipeStep::FillMissing {
                        col: header.clone(),
                        strategy: FillMissingStrategy::DefaultValue,
                        default_value: Some("0".to_string()),
                    }),
                });
            }
        }
    }

    emit_progress(
        &mut on_progress,
        &mut last_emit,
        task_id,
        "computing",
        total_rows / 3,
        Some(total_rows),
        "正在检查重复行与主键冲突…".to_string(),
        false,
    );

    // ==================== Rule 3: Whole-row Duplicates (`duplicateRow`, exclude all-empty rows) ====================
    // 64-bit hash pre-filter (`GROUP BY hash(...) HAVING COUNT(*) > 1`) checks 1M x 15-col rows
    // in ~150ms without building a multi-hundred-MB 15-column string hash table; if any hash bucket
    // has > 1 row, exact full-key confirmation runs ONLY on rows in colliding buckets (100% exact).
    guard.check_cancelled()?;
    {
        let key_exprs: Vec<String> = (0..col_count)
            .map(|i| {
                let fl = sheet.companion_flags.get(i).copied().unwrap_or_default();
                sql_dedupe_key_fast(
                    &parts.eff_raw(sheet, i),
                    fl.has_num,
                    &parts.eff_num(sheet, i),
                    fl.has_date,
                    &parts.eff_date(sheet, i),
                )
            })
            .collect();
        let keys_joined = key_exprs.join(", ");
        let hash_probe_sql = format!(
            "{}SELECT COUNT(*)
             FROM (
               SELECT hash({keys_joined}) AS __rh
               {}
               WHERE ({any_non_empty_sql})
               GROUP BY __rh
               HAVING COUNT(*) > 1
             ) h",
            parts.cte, parts.from_joins
        );
        let colliding_buckets: i64 = conn.query_row(&hash_probe_sql, [], |r| r.get(0))?;
        if colliding_buckets > 0 {
            let exact_sql = format!(
                "{}WITH cand_hashes AS (
                   SELECT hash({keys_joined}) AS __rh
                   {}
                   WHERE ({any_non_empty_sql})
                   GROUP BY __rh
                   HAVING COUNT(*) > 1
                 ),
                 dup_rows AS (
                   SELECT s.__row_id + 1 AS row_no,
                          ROW_NUMBER() OVER (PARTITION BY {keys_joined} ORDER BY s.__row_id ASC) AS rn
                   {}
                   WHERE ({any_non_empty_sql})
                     AND hash({keys_joined}) IN (SELECT __rh FROM cand_hashes)
                 )
                 SELECT COUNT(*), CAST(list(row_no ORDER BY row_no ASC)[:{MAX_SAMPLES}] AS VARCHAR)
                 FROM dup_rows
                 WHERE rn > 1",
                parts.cte, parts.from_joins, parts.from_joins
            );
            let (cnt_i, list_s): (i64, Option<String>) =
                conn.query_row(&exact_sql, [], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let cnt = cnt_i.max(0) as u64;
            if cnt > 0 {
                findings.push(HealthFinding {
                    id: next_id("duplicateRow"),
                    kind: HealthFindingType::DuplicateRow,
                    severity: HealthSeverity::Warn,
                    column: None,
                    col_idx: None,
                    count: cnt,
                    message: format!("发现 {cnt} 行与其他行完全重复的冗余记录"),
                    sample_rows: parse_duck_list_u64(list_s.as_deref()),
                    variant_candidates: None,
                    suggested_step: Some(RecipeStep::Dedupe { cols: None }),
                });
            }
        }
    }

    // ==================== Rule 1: Candidate Primary Key Duplicates (`duplicateKey`) ====================
    // Uses 64-bit `COUNT(DISTINCT hash(dkey))` in ONE single vectorized scan (5x faster on 1M-row
    // string ID columns). If `distinct_hash == non_empty`, mathematically 0 duplicates exist;
    // otherwise exact `COUNT(DISTINCT dkey)` confirms duplicate count and extracts sample rows.
    guard.check_cancelled()?;
    let mut text_or_key_cols: Vec<(usize, bool)> = Vec::new();
    for c in 0..col_count {
        let profile = sheet
            .column_profiles
            .get(c)
            .copied()
            .unwrap_or(ColumnProfile::Text);
        let looks_like_key = is_candidate_key_header(&sheet.headers[c]);
        if looks_like_key || profile == ColumnProfile::Text {
            text_or_key_cols.push((c, looks_like_key));
        }
    }

    let mut distinct_by_col: HashMap<usize, u64> = HashMap::new();
    if !text_or_key_cols.is_empty() {
        let mut dist_exprs: Vec<String> = Vec::with_capacity(text_or_key_cols.len() * 2);
        for &(c, _) in &text_or_key_cols {
            let raw = parts.eff_raw(sheet, c);
            let trimmed = sql_trim(&raw);
            let fl = sheet.companion_flags.get(c).copied().unwrap_or_default();
            let dkey = sql_dedupe_key_fast(
                &raw,
                fl.has_num,
                &parts.eff_num(sheet, c),
                fl.has_date,
                &parts.eff_date(sheet, c),
            );
            dist_exprs.push(format!("COUNT(CASE WHEN {trimmed} <> '' THEN 1 END)"));
            dist_exprs.push(format!(
                "COUNT(DISTINCT CASE WHEN {trimmed} <> '' THEN hash({dkey}) END)"
            ));
        }
        let multi_dist_sql = format!(
            "{}SELECT {} {}",
            parts.cte,
            dist_exprs.join(", "),
            parts.from_joins
        );
        let stats: Vec<(i64, i64)> = conn.query_row(&multi_dist_sql, [], |r| {
            let mut out = Vec::with_capacity(text_or_key_cols.len());
            for i in 0..text_or_key_cols.len() {
                out.push((r.get::<_, i64>(i * 2)?, r.get::<_, i64>(i * 2 + 1)?));
            }
            Ok(out)
        })?;

        for (idx, &(c, looks_like_key)) in text_or_key_cols.iter().enumerate() {
            let (non_empty, distinct_hash_cnt) = stats[idx];
            distinct_by_col.insert(c, distinct_hash_cnt.max(0) as u64);
            if non_empty < 2 || distinct_hash_cnt >= non_empty {
                continue;
            }
            let header = &sheet.headers[c];
            let profile = sheet
                .column_profiles
                .get(c)
                .copied()
                .unwrap_or(ColumnProfile::Text);
            let hash_ratio = (distinct_hash_cnt as f64) / (non_empty as f64);
            let qualifies_prelim = (looks_like_key && hash_ratio > 0.89)
                || (!looks_like_key
                    && profile == ColumnProfile::Text
                    && non_empty >= 20
                    && hash_ratio > 0.97);
            if !qualifies_prelim {
                continue;
            }
            let raw = parts.eff_raw(sheet, c);
            let trimmed = sql_trim(&raw);
            let fl = sheet.companion_flags.get(c).copied().unwrap_or_default();
            let dkey = sql_dedupe_key_fast(
                &raw,
                fl.has_num,
                &parts.eff_num(sheet, c),
                fl.has_date,
                &parts.eff_date(sheet, c),
            );
            let exact_distinct: i64 = conn.query_row(
                &format!(
                    "{}SELECT COUNT(DISTINCT {dkey}) {} WHERE {trimmed} <> ''",
                    parts.cte, parts.from_joins
                ),
                [],
                |r| r.get(0),
            )?;
            let unique_ratio = (exact_distinct as f64) / (non_empty as f64);
            let dup_rows = (non_empty - exact_distinct).max(0) as u64;
            let qualifies = (looks_like_key && unique_ratio > 0.90)
                || (!looks_like_key
                    && profile == ColumnProfile::Text
                    && non_empty >= 20
                    && unique_ratio > 0.98);
            if dup_rows > 0 && qualifies {
                // Collect ALL rows whose key appears >= 2 times (SRS §5.3.2 #1)
                let sample_sql = format!(
                    "{}WITH kcnt AS (
                       SELECT s.__row_id + 1 AS row_no,
                              COUNT(*) OVER (PARTITION BY {dkey}) AS k_cnt
                       {}
                       WHERE {trimmed} <> ''
                     )
                     SELECT CAST(list(row_no ORDER BY row_no ASC)[:{MAX_SAMPLES}] AS VARCHAR)
                     FROM kcnt
                     WHERE k_cnt >= 2",
                    parts.cte, parts.from_joins
                );
                let samples = query_samples_only(conn, &sample_sql)?;
                findings.push(HealthFinding {
                    id: next_id("duplicateKey"),
                    kind: HealthFindingType::DuplicateKey,
                    severity: HealthSeverity::Error,
                    column: Some(header.clone()),
                    col_idx: Some(c),
                    count: dup_rows,
                    message: format!("疑似唯一标识列「{header}」存在 {dup_rows} 条重复键值"),
                    sample_rows: samples,
                    variant_candidates: None,
                    suggested_step: Some(RecipeStep::Dedupe {
                        cols: Some(vec![header.clone()]),
                    }),
                });
            }
        }
    }

    // ==================== Rule 11: Magnitude Outliers (`outlier`) — Single Pass Discrete P99 ====================
    guard.check_cancelled()?;
    let outlier_cols: Vec<usize> = numeric_cols
        .iter()
        .copied()
        .filter(|&c| !is_outlier_excluded_header(&sheet.headers[c]))
        .collect();
    if !outlier_cols.is_empty() {
        let sec_where = if section_row_count > 0 {
            format!("NOT ({is_section_row_sql}) AND ")
        } else {
            String::new()
        };
        let mut p99_exprs = Vec::with_capacity(outlier_cols.len() * 3);
        for &c in &outlier_cols {
            let num = parts.eff_num(sheet, c);
            p99_exprs.push(format!(
                "COUNT(*) FILTER (WHERE {sec_where}({num}) IS NOT NULL AND abs({num}) > 0.0)"
            ));
            p99_exprs.push(format!(
                "quantile_disc(abs({num}), 0.99) FILTER (WHERE {sec_where}({num}) IS NOT NULL AND abs({num}) > 0.0)"
            ));
            p99_exprs.push(format!(
                "MAX(abs({num})) FILTER (WHERE {sec_where}({num}) IS NOT NULL AND abs({num}) > 0.0)"
            ));
        }
        let stats_sql = format!(
            "{}SELECT {} {}",
            parts.cte,
            p99_exprs.join(", "),
            parts.from_joins
        );
        let p99_stats: Vec<(u64, f64, f64)> = conn.query_row(&stats_sql, [], |r| {
            let mut out = Vec::with_capacity(outlier_cols.len());
            for i in 0..outlier_cols.len() {
                let nc: i64 = r.get(i * 3)?;
                let p99: Option<f64> = r.get(i * 3 + 1)?;
                let max_v: Option<f64> = r.get(i * 3 + 2)?;
                out.push((nc.max(0) as u64, p99.unwrap_or(0.0), max_v.unwrap_or(0.0)));
            }
            Ok(out)
        })?;

        let candidates: Vec<(usize, u64, f64)> = outlier_cols
            .iter()
            .zip(p99_stats.iter())
            .filter_map(|(&c, &(nc, p99, max_v))| {
                if nc >= 20 && p99 > 0.0 && p99.is_finite() && max_v > p99 * 10.0 {
                    Some((c, nc, p99))
                } else {
                    None
                }
            })
            .collect();

        if !candidates.is_empty() {
            let cnt_exprs: Vec<String> = candidates
                .iter()
                .map(|&(c, _, p99)| {
                    let num = parts.eff_num(sheet, c);
                    let thresh = p99 * 10.0;
                    format!(
                        "COUNT(*) FILTER (WHERE NOT ({is_section_row_sql}) AND ({num}) IS NOT NULL AND abs({num}) > {thresh})"
                    )
                })
                .collect();
            let cnt_sql = format!(
                "{}SELECT {} {}",
                parts.cte,
                cnt_exprs.join(", "),
                parts.from_joins
            );
            let out_counts: Vec<u64> = conn.query_row(&cnt_sql, [], |r| {
                let mut out = Vec::with_capacity(candidates.len());
                for i in 0..candidates.len() {
                    out.push(r.get::<_, i64>(i)?.max(0) as u64);
                }
                Ok(out)
            })?;

            for (idx, &(c, n_cnt, p99)) in candidates.iter().enumerate() {
                let out_cnt = out_counts[idx];
                if out_cnt > 0 && (out_cnt as f64) <= (n_cnt as f64) * 0.01 {
                    let num = parts.eff_num(sheet, c);
                    let thresh = p99 * 10.0;
                    let samples = query_first_row_samples(
                        conn,
                        &parts.cte,
                        &parts.from_joins,
                        &format!(
                            "NOT ({is_section_row_sql}) AND ({num}) IS NOT NULL AND abs({num}) > {thresh}"
                        ),
                    )?;
                    findings.push(HealthFinding {
                        id: next_id("outlier"),
                        kind: HealthFindingType::Outlier,
                        severity: HealthSeverity::Info,
                        column: Some(sheet.headers[c].clone()),
                        col_idx: Some(c),
                        count: out_cnt,
                        message: format!("检测到 {out_cnt} 个超过 P99 十倍以上的数量级极端离群值"),
                        sample_rows: samples,
                        variant_candidates: None,
                        suggested_step: None,
                    });
                }
            }
        }
    }

    emit_progress(
        &mut on_progress,
        &mut last_emit,
        task_id,
        "computing",
        (total_rows * 2) / 3,
        Some(total_rows),
        "正在检查日期混用、拼写变体与公式覆盖…".to_string(),
        false,
    );

    // ==================== Rules 7, 8, 9: Mixed Date Formats, Variant Spellings, Formula Overrides ====================
    for c in 0..col_count {
        guard.check_cancelled()?;
        let header = &sheet.headers[c];
        let profile = sheet
            .column_profiles
            .get(c)
            .copied()
            .unwrap_or(ColumnProfile::Text);
        let raw = parts.eff_raw(sheet, c);
        let non_empty = col_non_empty[c];
        let date_ratio = if non_empty > 0 {
            (col_date_ok[c] as f64) / (non_empty as f64)
        } else {
            0.0
        };

        // Rule 7: mixedDateFormat (SRS §5.3.2 #7: >= 80% valid dates and >= 5 non-empty)
        // Counts date shapes in pure C++ without materializing a 1M-element list(); only fetches
        // up to 20 minority sample rows when >= 2 distinct shapes are actually present.
        if non_empty >= 5 && date_ratio >= 0.80 {
            let shape_expr = sql_date_shape_fast(&raw);
            let shape_sql = format!(
                "{}SELECT {shape_expr} AS shp, COUNT(*) AS cnt
                 {} WHERE {raw} <> ''
                 GROUP BY shp
                 HAVING shp <> ''
                 ORDER BY cnt DESC",
                parts.cte, parts.from_joins
            );
            let mut stmt = conn.prepare(&shape_sql)?;
            let shapes: Vec<(String, u64)> = stmt
                .query_map([], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?.max(0) as u64))
                })?
                .filter_map(Result::ok)
                .collect();
            if shapes.len() >= 2 {
                let minor_count: u64 = shapes[1..].iter().map(|(_, n)| *n).sum();
                let major_escaped = shapes[0].0.replace('\'', "''");
                let samples = query_first_row_samples(
                    conn,
                    &parts.cte,
                    &parts.from_joins,
                    &format!("{raw} <> '' AND {shape_expr} NOT IN ('', '{major_escaped}')"),
                )?;
                findings.push(HealthFinding {
                    id: next_id("mixedDateFormat"),
                    kind: HealthFindingType::MixedDateFormat,
                    severity: HealthSeverity::Warn,
                    column: Some(header.clone()),
                    col_idx: Some(c),
                    count: minor_count,
                    message: format!(
                        "存在 {} 种日期写法混用（如 {}），共 {minor_count} 条非主格式记录",
                        shapes.len(),
                        shapes
                            .iter()
                            .take(3)
                            .map(|(s, _)| s.as_str())
                            .collect::<Vec<_>>()
                            .join(" / ")
                    ),
                    sample_rows: samples,
                    variant_candidates: None,
                    suggested_step: Some(RecipeStep::NormalizeDates {
                        cols: vec![header.clone()],
                    }),
                });
            }
        }

        // Rule 8: variantSpelling (SRS §5.3.2 #8: text col, >= 10 non-empty, 2..=100 distinct)
        // Reuses the distinct count from Rule 1 to skip high-cardinality ID columns completely,
        // aggregates trimmed strings in pure C++ DuckDB, and computes `compute_spelling_key` in Rust
        // on at most 100 distinct strings (0 UDF calls!).
        if profile == ColumnProfile::Text && non_empty >= 10 && date_ratio < 0.80 {
            let approx_distinct = distinct_by_col.get(&c).copied().unwrap_or(0);
            if (2..=150).contains(&approx_distinct) {
                let trimmed = sql_trim(&raw);
                let grp_sql = format!(
                    "{}SELECT {trimmed} AS val, COUNT(*) AS cnt, MIN(s.__row_id + 1) AS first_row
                     {} WHERE {trimmed} <> ''
                     GROUP BY val
                     LIMIT 105",
                    parts.cte, parts.from_joins
                );
                let mut stmt = conn.prepare(&grp_sql)?;
                let distinct_vals: Vec<(String, u64, u64)> = stmt
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, i64>(1)?.max(0) as u64,
                            r.get::<_, i64>(2)?.max(0) as u64,
                        ))
                    })?
                    .filter_map(Result::ok)
                    .collect();

                if (2..=100).contains(&distinct_vals.len()) {
                    let mut by_key: HashMap<String, Vec<(String, u64, u64)>> = HashMap::new();
                    for (val, cnt, rno) in distinct_vals {
                        let sk = compute_spelling_key(&val);
                        if !sk.is_empty() {
                            by_key.entry(sk).or_default().push((val, cnt, rno));
                        }
                    }
                    for (_sk, mut group) in by_key {
                        if group.len() < 2 {
                            continue;
                        }
                        group.sort_by_key(|a| std::cmp::Reverse(a.1));
                        let canonical = group[0].0.clone();
                        let variants: Vec<String> =
                            group[1..].iter().map(|g| g.0.clone()).collect();
                        let minor_cnt: u64 = group[1..].iter().map(|g| g.1).sum();
                        let samples: Vec<u64> =
                            group[1..].iter().map(|g| g.2).take(MAX_SAMPLES).collect();
                        let candidates: Vec<VariantCandidate> = group
                            .iter()
                            .map(|(v, cnt, _)| VariantCandidate {
                                value: v.clone(),
                                count: *cnt,
                            })
                            .collect();

                        findings.push(HealthFinding {
                            id: next_id("variantSpelling"),
                            kind: HealthFindingType::VariantSpelling,
                            severity: HealthSeverity::Warn,
                            column: Some(header.clone()),
                            col_idx: Some(c),
                            count: minor_cnt,
                            message: format!(
                                "分类拼写不统一：{}（建议统一为「{canonical}」）",
                                candidates
                                    .iter()
                                    .take(4)
                                    .map(|vc| format!("「{}」({})", vc.value, vc.count))
                                    .collect::<Vec<_>>()
                                    .join(" / ")
                            ),
                            sample_rows: samples,
                            variant_candidates: Some(candidates),
                            suggested_step: Some(RecipeStep::UnifyVariants {
                                col: header.clone(),
                                canonical,
                                variants,
                            }),
                        });
                    }
                }
            }
        }

        // Rule 9: typedInFormulaColumn (SRS §5.3.2 #9: >= 4 non-empty, >= 60% formula, exclude edits & footer total)
        if sheet.has_formulas
            && let Some(ref meta_tbl) = sheet.meta_table
        {
            let first_col_raw = parts.eff_raw(sheet, 0);
            let has_edit_cond = if let Some(ref etbl) = sheet.edits_table {
                format!(
                    "EXISTS (SELECT 1 FROM {etbl} e WHERE e.row_id = s.__row_id AND e.col_idx = {c} AND e.status = 'active')"
                )
            } else {
                "FALSE".to_string()
            };
            let footer_excl = format!(
                "(s.__row_id = {last_row} AND (contains(lower({first_col_raw}), '总计') OR contains(lower({first_col_raw}), 'total') OR contains(lower({first_col_raw}), '合计')))",
                last_row = total_rows.saturating_sub(1)
            );
            let form_sql = format!(
                    "{}SELECT
                       COUNT(CASE WHEN m.formula_text IS NOT NULL AND m.formula_text <> '' AND NOT ({has_edit_cond}) THEN 1 END) AS f_cnt,
                       COUNT(CASE WHEN NOT ({is_section_row_sql})
                                   AND ts_trim_ws({raw}) <> ''
                                   AND (m.formula_text IS NULL OR m.formula_text = '')
                                   AND NOT ({has_edit_cond})
                                   AND NOT ({footer_excl})
                             THEN 1 END) AS typed_cnt,
                       CAST(list(s.__row_id + 1 ORDER BY s.__row_id ASC) FILTER (
                         WHERE NOT ({is_section_row_sql})
                           AND ts_trim_ws({raw}) <> ''
                           AND (m.formula_text IS NULL OR m.formula_text = '')
                           AND NOT ({has_edit_cond})
                           AND NOT ({footer_excl})
                       )[:{MAX_SAMPLES}] AS VARCHAR)
                     {} LEFT JOIN {meta_tbl} m ON m.row_id = s.__row_id AND m.col_idx = {c}",
                    parts.cte, parts.from_joins
                );
            if let Ok((f_cnt, typed_cnt, list_s)) = conn.query_row(&form_sql, [], |r| {
                Ok((
                    r.get::<_, i64>(0)?.max(0) as u64,
                    r.get::<_, i64>(1)?.max(0) as u64,
                    r.get::<_, Option<String>>(2)?,
                ))
            }) {
                let denom = f_cnt + typed_cnt;
                if denom >= 4 && typed_cnt > 0 && (f_cnt as f64) / (denom as f64) >= 0.60 {
                    findings.push(HealthFinding {
                            id: next_id("typedInFormulaColumn"),
                            kind: HealthFindingType::TypedInFormulaColumn,
                            severity: HealthSeverity::Warn,
                            column: Some(header.clone()),
                            col_idx: Some(c),
                            count: typed_cnt,
                            message: format!(
                                "公式列中发现 {typed_cnt} 个被手填硬编码覆盖的单元格（其余 {f_cnt} 格为公式）"
                            ),
                            sample_rows: parse_duck_list_u64(list_s.as_deref()),
                            variant_candidates: None,
                            suggested_step: None,
                        });
                }
            }
        }
    }

    let _ = col_num_ok;
    let error_count = findings
        .iter()
        .filter(|f| f.severity == HealthSeverity::Error)
        .count();
    let warn_count = findings
        .iter()
        .filter(|f| f.severity == HealthSeverity::Warn)
        .count();
    let info_count = findings
        .iter()
        .filter(|f| f.severity == HealthSeverity::Info)
        .count();

    Ok(HealthReport {
        sheet_id: sheet.sheet_id.clone(),
        total_rows,
        error_count,
        warn_count,
        info_count,
        findings,
    })
}

fn is_candidate_key_header(header: &str) -> bool {
    let lower = header.to_ascii_lowercase();
    for excl in [
        "外键", "parent", "dept", "type", "category", "status", "金额", "数量", "amount", "price",
        "qty", "count",
    ] {
        if lower.contains(excl) {
            return false;
        }
    }
    lower == "id"
        || lower.ends_with("_id")
        || lower.ends_with("id")
        || lower.contains("编号")
        || lower.contains("单号")
        || lower.contains("编码")
        || lower.contains("工号")
        || lower.contains("学号")
        || lower.contains("流水号")
        || lower.contains("主键")
        || lower.contains("code")
        || lower.contains("sku")
        || lower.contains("key")
        || lower == "no"
        || lower.ends_with("_no")
}

fn is_outlier_excluded_header(header: &str) -> bool {
    let lower = header.to_ascii_lowercase();
    lower == "id"
        || lower.ends_with("_id")
        || lower.contains("编号")
        || lower.contains("单号")
        || lower.contains("编码")
        || lower.contains("年份")
        || lower == "year"
        || lower.contains("邮编")
        || lower.contains("zip")
        || lower.contains("电话")
        || lower.contains("手机")
        || lower.contains("phone")
}

fn query_first_row_samples(
    conn: &Connection,
    cte: &str,
    from_joins: &str,
    where_pred: &str,
) -> AppResult<Vec<u64>> {
    let sql = format!(
        "{cte}SELECT s.__row_id + 1 {from_joins} WHERE {where_pred} ORDER BY s.__row_id ASC LIMIT {MAX_SAMPLES}"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map([], |r| Ok(r.get::<_, i64>(0)?.max(0) as u64))?
        .filter_map(Result::ok)
        .collect();
    Ok(rows)
}

fn query_samples_only(conn: &Connection, sql: &str) -> AppResult<Vec<u64>> {
    let list_s: Option<String> = conn.query_row(sql, [], |r| r.get(0))?;
    Ok(parse_duck_list_u64(list_s.as_deref()))
}

fn parse_duck_list_u64(raw: Option<&str>) -> Vec<u64> {
    let Some(s) = raw else {
        return Vec::new();
    };
    let trimmed = s.trim().trim_start_matches('[').trim_end_matches(']');
    if trimmed.is_empty() {
        return Vec::new();
    }
    trimmed
        .split(',')
        .filter_map(|part| part.trim().parse::<u64>().ok())
        .collect()
}
