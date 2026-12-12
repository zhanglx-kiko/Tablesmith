use std::collections::{HashMap, HashSet};

use duckdb::Connection;
use duckdb::types::Value as DuckValue;

use crate::engine::ingest::profile_duckdb_table;
use crate::engine::query_builder::build_query_parts;
use crate::engine::schema::{MAX_COLUMNS, MAX_ROWS, ResolvedSheet, create_data_table_sql};
use crate::error::{AppError, AppResult};
use crate::security::new_hex_id;
use crate::types::{
    ChartAgg, ChartQueryConfig, ChartSeriesData, ChartSeriesPayload, ChartType, ColumnProfile,
    CompareConfig, DiffOrJoinSummary, JoinDuplicateMode, JoinKeyPair, JoinType, SheetMeta,
    ValueMode,
};

fn find_col(headers: &[String], col: &str) -> AppResult<usize> {
    headers
        .iter()
        .position(|h| h == col)
        .ok_or_else(|| AppError::missing_column(format!("缺少所需列「{col}」")))
}

const DUCK_WS_CHARS: &str =
    "' ' || chr(9) || chr(10) || chr(13) || chr(160) || chr(12288) || chr(65279) || chr(8203)";

fn sql_trim_ws(expr: &str) -> String {
    format!(
        "CASE WHEN {expr} = '' THEN '' WHEN strlen({expr}) = length({expr}) THEN CASE WHEN ascii({expr}) > 32 AND ascii(right({expr}, 1)) > 32 THEN {expr} ELSE trim({expr}) END ELSE trim({expr}, {DUCK_WS_CHARS}) END"
    )
}

/// Pure C++ DuckDB fast-path for `ts_norm_key(col, ignore_trim, ignore_case)`.
/// `parse_exact_comparable_number` can ONLY succeed when the first character is `0-9`, `+`, or `-`;
/// all other values (e.g. `"ORD-00000001"`, `"华东"`) skip the Rust UDF completely with 100% identical output.
fn sql_norm_key(expr: &str, ignore_trim: bool, ignore_case: bool) -> String {
    let it = if ignore_trim { "TRUE" } else { "FALSE" };
    let ic = if ignore_case { "TRUE" } else { "FALSE" };
    let base = if ignore_trim {
        sql_trim_ws(expr)
    } else {
        expr.to_string()
    };
    let text_key = if ignore_case {
        format!("'\"' || lower({base})")
    } else {
        format!("'\"' || {base}")
    };
    format!(
        "CASE WHEN left({base}, 1) IN ('0','1','2','3','4','5','6','7','8','9','+','-') THEN ts_norm_key({expr}, {it}, {ic}) ELSE {text_key} END"
    )
}

fn build_composite_key_expr(
    sheet: &ResolvedSheet,
    parts: &crate::engine::query_builder::SheetQueryParts,
    col_indices: &[usize],
    ignore_trim: bool,
    ignore_case: bool,
) -> (String, String) {
    let key_parts: Vec<String> = col_indices
        .iter()
        .map(|&ci| sql_norm_key(&parts.eff_raw(sheet, ci), ignore_trim, ignore_case))
        .collect();
    let any_empty: Vec<String> = col_indices
        .iter()
        .map(|&ci| format!("{} = ''", sql_trim_ws(&parts.eff_raw(sheet, ci))))
        .collect();
    let composite = if key_parts.len() == 1 {
        key_parts[0].clone()
    } else {
        format!("concat_ws(chr(31), {})", key_parts.join(", "))
    };
    (composite, format!("({})", any_empty.join(" OR ")))
}

fn materialize_staging_into_temp_view(
    conn: &Connection,
    staging_tbl: &str,
    headers: Vec<String>,
    title: &str,
) -> AppResult<(String, String, SheetMeta, Vec<crate::types::CompanionFlags>)> {
    let col_count = headers.len();
    if col_count == 0 || col_count > MAX_COLUMNS {
        return Err(AppError::invalid_input(format!(
            "结果表列数（{col_count}）超出 {MAX_COLUMNS} 列上限"
        )));
    }
    let (profiles, flags) = profile_duckdb_table(conn, staging_tbl, col_count)?;
    let temp_id = new_hex_id();
    let tv_tbl = format!("tv_{temp_id}");
    conn.execute_batch(&create_data_table_sql(&tv_tbl, &flags, false)?)?;

    let mut select_cols = Vec::with_capacity(col_count * 3 + 1);
    select_cols.push("__row_id".to_string());
    for (i, fl) in flags.iter().enumerate() {
        select_cols.push(format!("COALESCE(c_{i}, '')"));
        if fl.has_num {
            select_cols.push(format!("ts_parse_num(COALESCE(c_{i}, ''))"));
        }
        if fl.has_date {
            select_cols.push(format!("ts_parse_date(COALESCE(c_{i}, ''))"));
        }
    }

    conn.execute_batch(&format!(
        "INSERT INTO {tv_tbl} SELECT {} FROM {staging_tbl} ORDER BY __row_id ASC;",
        select_cols.join(", ")
    ))?;

    let row_count: i64 =
        conn.query_row(&format!("SELECT COUNT(*) FROM {tv_tbl}"), [], |r| r.get(0))?;
    let meta = SheetMeta {
        sheet_id: temp_id.clone(),
        name: title.to_string(),
        headers,
        row_count: row_count.max(0) as u64,
        column_profiles: profiles,
        has_display: false,
        has_formulas: false,
        edit_count: 0,
        step_count: 0,
        pivot_cols: None,
    };
    Ok((temp_id, tv_tbl, meta, flags))
}

/// Vectorized Baseline vs Target comparison (`compare_sheets` IPC #32, SRS §5.7.1 & SDD §4.4 #2).
pub fn execute_compare_to_temp(
    conn: &Connection,
    baseline: &ResolvedSheet,
    target: &ResolvedSheet,
    config: &CompareConfig,
) -> AppResult<(
    String,
    String,
    SheetMeta,
    Vec<crate::types::CompanionFlags>,
    DiffOrJoinSummary,
)> {
    if config.key_pairs.is_empty() {
        return Err(AppError::invalid_input("请至少指定一组对比主键列"));
    }

    let mut b_key_cols = Vec::new();
    let mut t_key_cols = Vec::new();
    for kp in &config.key_pairs {
        b_key_cols.push(find_col(&baseline.headers, &kp.baseline_col)?);
        t_key_cols.push(find_col(&target.headers, &kp.target_col)?);
    }

    let b_key_set: HashSet<usize> = b_key_cols.iter().copied().collect();
    let t_key_set: HashSet<usize> = t_key_cols.iter().copied().collect();

    // Match common non-key columns by header name
    let mut common_cols: Vec<(String, usize, usize)> = Vec::new();
    let mut only_baseline_cols = Vec::new();
    let mut matched_target: HashSet<usize> = HashSet::new();

    for (bi, bh) in baseline.headers.iter().enumerate() {
        if b_key_set.contains(&bi) {
            continue;
        }
        if let Some(ti) = target
            .headers
            .iter()
            .enumerate()
            .find(|(ti, th)| !t_key_set.contains(ti) && th.as_str() == bh.as_str())
            .map(|(ti, _)| ti)
        {
            common_cols.push((bh.clone(), bi, ti));
            matched_target.insert(ti);
        } else {
            only_baseline_cols.push(bh.clone());
        }
    }
    let only_target_cols: Vec<String> = target
        .headers
        .iter()
        .enumerate()
        .filter(|(ti, _)| !t_key_set.contains(ti) && !matched_target.contains(ti))
        .map(|(_, h)| h.clone())
        .collect();

    let b_all: Vec<usize> = (0..baseline.headers.len()).collect();
    let t_all: Vec<usize> = (0..target.headers.len()).collect();
    let b_parts = build_query_parts(baseline, &[], &[], ValueMode::Raw, &b_all, &[])?;
    let t_parts = build_query_parts(target, &[], &[], ValueMode::Raw, &t_all, &[])?;

    let (b_key_expr, b_empty_expr) = build_composite_key_expr(
        baseline,
        &b_parts,
        &b_key_cols,
        config.ignore_trim,
        config.ignore_case,
    );
    let (t_key_expr, t_empty_expr) = build_composite_key_expr(
        target,
        &t_parts,
        &t_key_cols,
        config.ignore_trim,
        config.ignore_case,
    );

    let tmp_id = new_hex_id();
    let b_dups_tbl = format!("_cmp_bdup_{tmp_id}");
    let t_dups_tbl = format!("_cmp_tdup_{tmp_id}");

    // Key & empty predicates phrased directly over `b` and `t` aliases (used in the single hash join)
    let build_alias_key = |alias: &str, col_indices: &[usize]| -> (String, String) {
        let key_parts: Vec<String> = col_indices
            .iter()
            .map(|&ci| {
                sql_norm_key(
                    &format!("{alias}.c_{ci}"),
                    config.ignore_trim,
                    config.ignore_case,
                )
            })
            .collect();
        let any_empty: Vec<String> = col_indices
            .iter()
            .map(|&ci| format!("{} = ''", sql_trim_ws(&format!("{alias}.c_{ci}"))))
            .collect();
        let composite = if key_parts.len() == 1 {
            key_parts[0].clone()
        } else {
            format!("concat_ws(chr(31), {})", key_parts.join(", "))
        };
        (composite, format!("({})", any_empty.join(" OR ")))
    };

    let (b_join_key, b_join_empty) = build_alias_key("b", &b_key_cols);
    let (t_join_key, t_join_empty) = build_alias_key("t", &t_key_cols);

    let res = (|| -> AppResult<_> {
        // Lightweight empty-key count & 64-bit hash duplicate probe (eliminates two 500k window
        // partition temp tables and two extra 500k LEFT JOINs!).
        let empty_b: i64 = conn.query_row(
            &format!(
                "{}SELECT COUNT(*) {} WHERE ({b_empty_expr})",
                b_parts.cte, b_parts.from_joins
            ),
            [],
            |r| r.get(0),
        )?;
        let empty_t: i64 = conn.query_row(
            &format!(
                "{}SELECT COUNT(*) {} WHERE ({t_empty_expr})",
                t_parts.cte, t_parts.from_joins
            ),
            [],
            |r| r.get(0),
        )?;

        let b_hash_dups: i64 = conn.query_row(
            &format!(
                "{}SELECT COUNT(*) FROM (SELECT hash({b_key_expr}) AS h {} WHERE NOT ({b_empty_expr}) GROUP BY h HAVING COUNT(*) > 1) d",
                b_parts.cte, b_parts.from_joins
            ),
            [],
            |r| r.get(0),
        )?;
        let dup_b: i64 = if b_hash_dups > 0 {
            conn.execute_batch(&format!(
                "CREATE TEMP TABLE {b_dups_tbl} AS
                 {}SELECT {b_key_expr} AS __k, COUNT(*) AS __cnt
                 {} WHERE NOT ({b_empty_expr})
                 GROUP BY __k HAVING COUNT(*) > 1;",
                b_parts.cte, b_parts.from_joins
            ))?;
            conn.query_row(
                &format!("SELECT COALESCE(SUM(__cnt), 0) FROM {b_dups_tbl}"),
                [],
                |r| r.get(0),
            )?
        } else {
            0
        };

        let t_hash_dups: i64 = conn.query_row(
            &format!(
                "{}SELECT COUNT(*) FROM (SELECT hash({t_key_expr}) AS h {} WHERE NOT ({t_empty_expr}) GROUP BY h HAVING COUNT(*) > 1) d",
                t_parts.cte, t_parts.from_joins
            ),
            [],
            |r| r.get(0),
        )?;
        let dup_t: i64 = if t_hash_dups > 0 {
            conn.execute_batch(&format!(
                "CREATE TEMP TABLE {t_dups_tbl} AS
                 {}SELECT {t_key_expr} AS __k, COUNT(*) AS __cnt
                 {} WHERE NOT ({t_empty_expr})
                 GROUP BY __k HAVING COUNT(*) > 1;",
                t_parts.cte, t_parts.from_joins
            ))?;
            conn.query_row(
                &format!("SELECT COALESCE(SUM(__cnt), 0) FROM {t_dups_tbl}"),
                [],
                |r| r.get(0),
            )?
        } else {
            0
        };
        let uniq_b = (baseline.row_count as i64 - empty_b - dup_b).max(0);

        // Build output headers, profiles, and companion flags directly from source metadata
        let mut out_headers = vec!["差异状态".to_string()];
        let mut out_profiles = vec![ColumnProfile::Text];
        let mut out_flags = vec![crate::types::CompanionFlags::default()];
        for (k_i, kp) in config.key_pairs.iter().enumerate() {
            out_headers.push(kp.baseline_col.clone());
            let bi = b_key_cols[k_i];
            let ti = t_key_cols[k_i];
            let b_fl = baseline.companion_flags[bi];
            let t_fl = target.companion_flags[ti];
            out_profiles.push(baseline.column_profiles[bi]);
            out_flags.push(crate::types::CompanionFlags {
                has_num: b_fl.has_num && t_fl.has_num,
                has_date: b_fl.has_date && t_fl.has_date,
            });
        }
        out_headers.push("变更字段清单".to_string());
        out_profiles.push(ColumnProfile::Text);
        out_flags.push(crate::types::CompanionFlags::default());

        for (name, bi, ti) in &common_cols {
            out_headers.push(format!("{name}（基准）"));
            out_profiles.push(baseline.column_profiles[*bi]);
            out_flags.push(baseline.companion_flags[*bi]);
            out_headers.push(format!("{name}（对比）"));
            out_profiles.push(target.column_profiles[*ti]);
            out_flags.push(target.companion_flags[*ti]);
        }

        if out_headers.len() > MAX_COLUMNS {
            return Err(AppError::invalid_input(format!(
                "对比结果列数（{}）超过 {MAX_COLUMNS} 列上限",
                out_headers.len()
            )));
        }

        // Source view expressions: direct physical table when no active edits, else edit-resolved CTE
        let b_src_cte = if baseline.edits_table.is_some() {
            let mut b_cols_sel = vec!["s.__row_id AS __row_id".to_string()];
            for (i, fl) in baseline.companion_flags.iter().enumerate() {
                b_cols_sel.push(format!(
                    "COALESCE({}, '') AS c_{i}",
                    b_parts.eff_raw(baseline, i)
                ));
                if fl.has_num {
                    b_cols_sel.push(format!("{} AS n_{i}", b_parts.eff_num(baseline, i)));
                }
                if fl.has_date {
                    b_cols_sel.push(format!("{} AS d_{i}", b_parts.eff_date(baseline, i)));
                }
            }
            format!(
                "__b_src AS ({}SELECT {} {})",
                b_parts.cte,
                b_cols_sel.join(", "),
                b_parts.from_joins
            )
        } else {
            String::new()
        };
        let t_src_cte = if target.edits_table.is_some() {
            let mut t_cols_sel = vec!["s.__row_id AS __row_id".to_string()];
            for (i, fl) in target.companion_flags.iter().enumerate() {
                t_cols_sel.push(format!(
                    "COALESCE({}, '') AS c_{i}",
                    t_parts.eff_raw(target, i)
                ));
                if fl.has_num {
                    t_cols_sel.push(format!("{} AS n_{i}", t_parts.eff_num(target, i)));
                }
                if fl.has_date {
                    t_cols_sel.push(format!("{} AS d_{i}", t_parts.eff_date(target, i)));
                }
            }
            format!(
                "__t_src AS ({}SELECT {} {})",
                t_parts.cte,
                t_cols_sel.join(", "),
                t_parts.from_joins
            )
        } else {
            String::new()
        };
        let b_table_ref = if baseline.edits_table.is_some() {
            "__b_src"
        } else {
            baseline.physical_table.as_str()
        };
        let t_table_ref = if target.edits_table.is_some() {
            "__t_src"
        } else {
            target.physical_table.as_str()
        };
        let with_prefix = match (b_src_cte.is_empty(), t_src_cte.is_empty()) {
            (true, true) => String::new(),
            (false, true) => format!("WITH {b_src_cte} "),
            (true, false) => format!("WITH {t_src_cte} "),
            (false, false) => format!("WITH {b_src_cte}, {t_src_cte} "),
        };

        // Vectorized short-circuit diff check evaluated ONCE (via inner subquery, not repeated in WHERE!)
        let diff_col_exprs: Vec<String> = common_cols
            .iter()
            .map(|(name, bi, ti)| {
                let escaped = name.replace('\'', "''");
                let b_norm = sql_norm_key(&format!("b.c_{bi}"), config.ignore_trim, config.ignore_case);
                let t_norm = sql_norm_key(&format!("t.c_{ti}"), config.ignore_trim, config.ignore_case);
                let both_num = baseline.companion_flags[*bi].has_num && target.companion_flags[*ti].has_num;
                if both_num {
                    format!(
                        "CASE WHEN b.c_{bi} = t.c_{ti} THEN NULL WHEN b.n_{bi} IS NOT NULL AND t.n_{ti} IS NOT NULL AND b.n_{bi} <> t.n_{ti} THEN '{escaped}' WHEN {b_norm} <> {t_norm} THEN '{escaped}' ELSE NULL END"
                    )
                } else {
                    format!(
                        "CASE WHEN b.c_{bi} = t.c_{ti} THEN NULL WHEN {b_norm} <> {t_norm} THEN '{escaped}' ELSE NULL END"
                    )
                }
            })
            .collect();
        let changed_list_expr = if diff_col_exprs.is_empty() {
            "''".to_string()
        } else {
            format!("concat_ws(', ', {})", diff_col_exprs.join(", "))
        };

        // Build direct `tv_<hex>` column projections (including carried `n_i` / `d_i` companions)
        let mut key_proj_both = Vec::new();
        let mut key_proj_b = Vec::new();
        let mut key_proj_t = Vec::new();
        for (k, (&bi, &ti)) in b_key_cols.iter().zip(t_key_cols.iter()).enumerate() {
            let out_c = 1 + k;
            let fl = out_flags[out_c];
            key_proj_both.push(format!("COALESCE(b.c_{bi}, t.c_{ti}, '') AS __k_c_{k}"));
            key_proj_b.push(format!("b.c_{bi}"));
            key_proj_t.push(format!("t.c_{ti}"));
            if fl.has_num {
                key_proj_both.push(format!("COALESCE(b.n_{bi}, t.n_{ti}) AS __k_n_{k}"));
                key_proj_b.push(format!("b.n_{bi}"));
                key_proj_t.push(format!("t.n_{ti}"));
            }
            if fl.has_date {
                key_proj_both.push(format!("COALESCE(b.d_{bi}, t.d_{ti}) AS __k_d_{k}"));
                key_proj_b.push(format!("b.d_{bi}"));
                key_proj_t.push(format!("t.d_{ti}"));
            }
        }

        let mut pair_both = Vec::new();
        let mut pair_b = Vec::new();
        let mut pair_t = Vec::new();
        for (pi, (_, bi, ti)) in common_cols.iter().enumerate() {
            let b_fl = baseline.companion_flags[*bi];
            let t_fl = target.companion_flags[*ti];

            pair_both.push(format!("COALESCE(b.c_{bi}, '') AS __pb_c_{pi}"));
            pair_b.push(format!("b.c_{bi}"));
            pair_t.push("''".to_string());
            if b_fl.has_num {
                pair_both.push(format!("b.n_{bi} AS __pb_n_{pi}"));
                pair_b.push(format!("b.n_{bi}"));
                pair_t.push("CAST(NULL AS DOUBLE)".to_string());
            }
            if b_fl.has_date {
                pair_both.push(format!("b.d_{bi} AS __pb_d_{pi}"));
                pair_b.push(format!("b.d_{bi}"));
                pair_t.push("CAST(NULL AS BIGINT)".to_string());
            }

            pair_both.push(format!("COALESCE(t.c_{ti}, '') AS __pt_c_{pi}"));
            pair_b.push("''".to_string());
            pair_t.push(format!("t.c_{ti}"));
            if t_fl.has_num {
                pair_both.push(format!("t.n_{ti} AS __pt_n_{pi}"));
                pair_b.push("CAST(NULL AS DOUBLE)".to_string());
                pair_t.push(format!("t.n_{ti}"));
            }
            if t_fl.has_date {
                pair_both.push(format!("t.d_{ti} AS __pt_d_{pi}"));
                pair_b.push("CAST(NULL AS BIGINT)".to_string());
                pair_t.push(format!("t.d_{ti}"));
            }
        }

        let extra_both = if pair_both.is_empty() {
            String::new()
        } else {
            format!(", {}", pair_both.join(", "))
        };
        let extra_b = if pair_b.is_empty() {
            String::new()
        } else {
            format!(", {}", pair_b.join(", "))
        };
        let extra_t = if pair_t.is_empty() {
            String::new()
        } else {
            format!(", {}", pair_t.join(", "))
        };

        // Direct single FULL OUTER JOIN into `tv_<hex>` (zero intermediate 500k temp tables!)
        let temp_id = new_hex_id();
        let tv_tbl = format!("tv_{temp_id}");
        conn.execute_batch(&create_data_table_sql(&tv_tbl, &out_flags, false)?)?;

        let b_uniq_filter = match (empty_b > 0, dup_b > 0) {
            (false, false) => String::new(),
            (true, false) => format!(" WHERE NOT ({b_join_empty})"),
            (false, true) => format!(" WHERE ({b_join_key}) NOT IN (SELECT __k FROM {b_dups_tbl})"),
            (true, true) => format!(
                " WHERE NOT ({b_join_empty}) AND ({b_join_key}) NOT IN (SELECT __k FROM {b_dups_tbl})"
            ),
        };
        let t_uniq_filter = match (empty_t > 0, dup_t > 0) {
            (false, false) => String::new(),
            (true, false) => format!(" WHERE NOT ({t_join_empty})"),
            (false, true) => format!(" WHERE ({t_join_key}) NOT IN (SELECT __k FROM {t_dups_tbl})"),
            (true, true) => format!(
                " WHERE NOT ({t_join_empty}) AND ({t_join_key}) NOT IN (SELECT __k FROM {t_dups_tbl})"
            ),
        };

        let mut branches: Vec<String> = Vec::with_capacity(5);
        branches.push(format!(
            "SELECT * EXCLUDE (__keep_row) FROM (
               SELECT
                 CASE
                   WHEN b.__row_id IS NULL THEN '新增'
                   WHEN t.__row_id IS NULL THEN '删除'
                   ELSE '修改'
                 END AS __st,
                 {},
                 CASE
                   WHEN b.__row_id IS NOT NULL AND t.__row_id IS NOT NULL THEN ({changed_list_expr})
                   ELSE ''
                 END AS __chg
                 {extra_both},
                 (b.__row_id IS NULL OR t.__row_id IS NULL) AS __keep_row
               FROM (SELECT b.*, ({b_join_key}) AS __jk FROM {b_table_ref} b{b_uniq_filter}) b
               FULL OUTER JOIN (SELECT t.*, ({t_join_key}) AS __jk FROM {t_table_ref} t{t_uniq_filter}) t
                 ON b.__jk = t.__jk
             ) m
             WHERE m.__keep_row OR m.__chg <> ''",
            key_proj_both.join(", ")
        ));
        if dup_b > 0 {
            branches.push(format!(
                "SELECT '重复键（基准表）', {}, ''{extra_b} FROM {b_table_ref} b WHERE NOT ({b_join_empty}) AND ({b_join_key}) IN (SELECT __k FROM {b_dups_tbl})",
                key_proj_b.join(", ")
            ));
        }
        if dup_t > 0 {
            branches.push(format!(
                "SELECT '重复键（对比表）', {}, ''{extra_t} FROM {t_table_ref} t WHERE NOT ({t_join_empty}) AND ({t_join_key}) IN (SELECT __k FROM {t_dups_tbl})",
                key_proj_t.join(", ")
            ));
        }
        if empty_b > 0 {
            branches.push(format!(
                "SELECT '空键（基准表）', {}, ''{extra_b} FROM {b_table_ref} b WHERE ({b_join_empty})",
                key_proj_b.join(", ")
            ));
        }
        if empty_t > 0 {
            branches.push(format!(
                "SELECT '空键（对比表）', {}, ''{extra_t} FROM {t_table_ref} t WHERE ({t_join_empty})",
                key_proj_t.join(", ")
            ));
        }

        let insert_tv_sql = format!(
            "INSERT INTO {tv_tbl}
             {with_prefix}SELECT (ROW_NUMBER() OVER () - 1), diff_all.*
             FROM ({}) diff_all;",
            branches.join(" UNION ALL ")
        );
        conn.execute_batch(&insert_tv_sql)?;

        // Compute modified / added / removed / total in one tiny grouped pass on `tv_<hex>`,
        // and derive `unchanged = uniq_b - removed - modified` exactly (mathematical partition).
        let mut modified: i64 = 0;
        let mut added: i64 = 0;
        let mut removed: i64 = 0;
        let mut total_result_rows: i64 = 0;
        {
            let mut stmt =
                conn.prepare(&format!("SELECT c_0, COUNT(*) FROM {tv_tbl} GROUP BY c_0"))?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            for item in rows {
                let (status, cnt) = item?;
                total_result_rows += cnt;
                match status.as_str() {
                    "修改" => modified = cnt,
                    "新增" => added = cnt,
                    "删除" => removed = cnt,
                    _ => {}
                }
            }
        }
        let unchanged = (uniq_b - removed - modified).max(0);

        let meta = SheetMeta {
            sheet_id: temp_id.clone(),
            name: "差异对比结果".to_string(),
            headers: out_headers,
            row_count: total_result_rows.max(0) as u64,
            column_profiles: out_profiles,
            has_display: false,
            has_formulas: false,
            edit_count: 0,
            step_count: 0,
            pivot_cols: None,
        };

        let summary = DiffOrJoinSummary {
            baseline_rows: baseline.row_count,
            target_rows: target.row_count,
            result_rows: meta.row_count,
            unchanged: Some(unchanged as u64),
            modified: Some(modified.max(0) as u64),
            added: Some(added.max(0) as u64),
            removed: Some(removed.max(0) as u64),
            dup_baseline_keys: Some(dup_b.max(0) as u64),
            dup_target_keys: Some(dup_t.max(0) as u64),
            empty_keys: Some((empty_b + empty_t).max(0) as u64),
            only_baseline_cols: Some(only_baseline_cols),
            only_target_cols: Some(only_target_cols),
            duplicate_right_samples: None,
        };

        Ok((temp_id, tv_tbl, meta, out_flags, summary))
    })();

    let _ = conn.execute(&format!("DROP TABLE IF EXISTS {b_dups_tbl}"), []);
    let _ = conn.execute(&format!("DROP TABLE IF EXISTS {t_dups_tbl}"), []);
    res
}

/// Vectorized 4-way JOIN (`INNER`/`LEFT`/`RIGHT`/`FULL`) with VLOOKUP `first_match` & 5M Cartesian explosion guard.
pub fn execute_join_to_temp(
    conn: &Connection,
    left: &ResolvedSheet,
    right: &ResolvedSheet,
    join_type: JoinType,
    key_pairs: &[JoinKeyPair],
    duplicate_mode: JoinDuplicateMode,
) -> AppResult<(
    String,
    String,
    SheetMeta,
    Vec<crate::types::CompanionFlags>,
    DiffOrJoinSummary,
)> {
    if key_pairs.is_empty() {
        return Err(AppError::invalid_input("请至少指定一组关联主键列"));
    }
    let mut l_keys = Vec::new();
    let mut r_keys = Vec::new();
    for kp in key_pairs {
        l_keys.push(find_col(&left.headers, &kp.left_col)?);
        r_keys.push(find_col(&right.headers, &kp.right_col)?);
    }

    let l_all: Vec<usize> = (0..left.headers.len()).collect();
    let r_all: Vec<usize> = (0..right.headers.len()).collect();
    let l_parts = build_query_parts(left, &[], &[], ValueMode::Raw, &l_all, &[])?;
    let r_parts = build_query_parts(right, &[], &[], ValueMode::Raw, &r_all, &[])?;

    let (l_key_expr, l_empty_expr) = build_composite_key_expr(left, &l_parts, &l_keys, true, true);
    let (r_key_expr, r_empty_expr) = build_composite_key_expr(right, &r_parts, &r_keys, true, true);

    let tmp_id = new_hex_id();
    let l_tmp = format!("_jn_l_{tmp_id}");
    let r_tmp = format!("_jn_r_{tmp_id}");
    let stage_tmp = format!("_jn_out_{tmp_id}");

    let res = (|| -> AppResult<_> {
        let l_sel: Vec<String> = (0..left.headers.len())
            .map(|i| format!("{} AS l_{i}", l_parts.eff_raw(left, i)))
            .collect();
        conn.execute_batch(&format!(
            "CREATE TEMP TABLE {l_tmp} AS
             {}SELECT s.__row_id AS __lrid,
                    CASE WHEN ({l_empty_expr}) THEN NULL ELSE {l_key_expr} END AS __k,
                    {}
             {};",
            l_parts.cte,
            l_sel.join(", "),
            l_parts.from_joins
        ))?;

        let r_sel: Vec<String> = (0..right.headers.len())
            .map(|i| format!("{} AS r_{i}", r_parts.eff_raw(right, i)))
            .collect();
        conn.execute_batch(&format!(
            "CREATE TEMP TABLE {r_tmp} AS
             {}SELECT s.__row_id AS __rrid,
                    CASE WHEN ({r_empty_expr}) THEN NULL ELSE {r_key_expr} END AS __k,
                    ROW_NUMBER() OVER (PARTITION BY {r_key_expr} ORDER BY s.__row_id ASC) AS __rn,
                    {}
             {};",
            r_parts.cte,
            r_sel.join(", "),
            r_parts.from_joins
        ))?;

        // Collect up to 5 duplicate right-key samples for user transparency
        let dup_samples: Vec<String> = {
            let mut stmt = conn.prepare(&format!(
                "SELECT __k FROM {r_tmp} WHERE __k IS NOT NULL GROUP BY __k HAVING COUNT(*) > 1 LIMIT 5"
            ))?;
            stmt.query_map([], |r| r.get::<_, String>(0))?
                .filter_map(Result::ok)
                .collect()
        };

        // Pre-block > 5,000,000 Cartesian explosion in `all_matches` mode (SDD §4.4 #2)
        if duplicate_mode == JoinDuplicateMode::AllMatches {
            let est: i64 = conn.query_row(
                &format!(
                    "SELECT CAST(COALESCE(SUM(lc.cnt * rc.cnt), 0) AS BIGINT)
                     FROM (SELECT __k, COUNT(*) AS cnt FROM {l_tmp} WHERE __k IS NOT NULL GROUP BY __k) lc
                     INNER JOIN (SELECT __k, COUNT(*) AS cnt FROM {r_tmp} WHERE __k IS NOT NULL GROUP BY __k) rc
                       ON lc.__k = rc.__k"
                ),
                [],
                |r| r.get(0),
            )?;
            if est as u64 > MAX_ROWS {
                return Err(AppError::invalid_input(format!(
                    "多对多关联预估产生 {est} 行（超过 {MAX_ROWS} 行安全上限），建议先对右表去重或切换为「首条匹配」模式"
                )));
            }
        }

        // Disambiguate colliding right column names as `{col}_({right.name})`
        let left_set: HashSet<&str> = left.headers.iter().map(String::as_str).collect();
        let mut out_headers = left.headers.clone();
        let mut used: HashSet<String> = out_headers.iter().cloned().collect();
        for rh in &right.headers {
            let mut name = if left_set.contains(rh.as_str()) {
                format!("{rh}_({})", right.name)
            } else {
                rh.clone()
            };
            let mut n = 2;
            while !used.insert(name.clone()) {
                name = format!("{rh}_({})_{n}", right.name);
                n += 1;
            }
            out_headers.push(name);
        }

        if out_headers.len() > MAX_COLUMNS {
            return Err(AppError::invalid_input(format!(
                "关联结果列数（{}）超过 {MAX_COLUMNS} 列安全上限",
                out_headers.len()
            )));
        }

        let r_source = if duplicate_mode == JoinDuplicateMode::FirstMatch {
            format!("(SELECT * FROM {r_tmp} WHERE __k IS NULL OR __rn = 1)")
        } else {
            r_tmp.clone()
        };

        let (join_kw, join_label) = match join_type {
            JoinType::Inner => ("INNER JOIN", "inner"),
            JoinType::Left => ("LEFT JOIN", "left"),
            JoinType::Right => ("RIGHT JOIN", "right"),
            JoinType::Full => ("FULL OUTER JOIN", "full"),
        };

        let mut projs = Vec::with_capacity(out_headers.len());
        for i in 0..left.headers.len() {
            projs.push(format!("COALESCE(l.l_{i}, '') AS c_{i}"));
        }
        for j in 0..right.headers.len() {
            let out_i = left.headers.len() + j;
            projs.push(format!("COALESCE(r.r_{j}, '') AS c_{out_i}"));
        }

        // Note: SQL `l.__k = r.__k` automatically guarantees NULL keys never match each other!
        conn.execute_batch(&format!(
            "CREATE TEMP TABLE {stage_tmp} AS
             SELECT (ROW_NUMBER() OVER (ORDER BY COALESCE(l.__lrid, 9223372036854775807) ASC, COALESCE(r.__rrid, 9223372036854775807) ASC) - 1) AS __row_id,
                    {}
             FROM {l_tmp} l
             {join_kw} {r_source} r ON l.__k = r.__k;",
            projs.join(", ")
        ))?;

        let (temp_id, tv_tbl, meta, flags) = materialize_staging_into_temp_view(
            conn,
            &stage_tmp,
            out_headers,
            &format!("关联_{join_label}"),
        )?;

        let summary = DiffOrJoinSummary {
            baseline_rows: left.row_count,
            target_rows: right.row_count,
            result_rows: meta.row_count,
            unchanged: None,
            modified: None,
            added: None,
            removed: None,
            dup_baseline_keys: None,
            dup_target_keys: None,
            empty_keys: None,
            only_baseline_cols: None,
            only_target_cols: None,
            duplicate_right_samples: if dup_samples.is_empty() {
                None
            } else {
                Some(dup_samples)
            },
        };

        Ok((temp_id, tv_tbl, meta, flags, summary))
    })();

    let _ = conn.execute(&format!("DROP TABLE IF EXISTS {l_tmp}"), []);
    let _ = conn.execute(&format!("DROP TABLE IF EXISTS {r_tmp}"), []);
    let _ = conn.execute(&format!("DROP TABLE IF EXISTS {stage_tmp}"), []);
    res
}

/// Multi-sheet vertical Union (`2..=50` sheets) with column-name alignment and optional `数据来源表`.
pub fn execute_union_to_temp(
    conn: &Connection,
    sheets: &[ResolvedSheet],
    include_source_column: bool,
) -> AppResult<(
    String,
    String,
    SheetMeta,
    Vec<crate::types::CompanionFlags>,
    DiffOrJoinSummary,
)> {
    if sheets.len() < 2 || sheets.len() > 50 {
        return Err(AppError::invalid_input(
            "纵向合并工作表数量必须在 2 ~ 50 张之间",
        ));
    }

    let mut out_headers: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for sh in sheets {
        for h in &sh.headers {
            if seen.insert(h.clone()) {
                out_headers.push(h.clone());
            }
        }
    }
    if include_source_column {
        let mut src_name = "数据来源表".to_string();
        let mut n = 2;
        while !seen.insert(src_name.clone()) {
            src_name = format!("数据来源表_{n}");
            n += 1;
        }
        out_headers.push(src_name);
    }

    if out_headers.len() > MAX_COLUMNS {
        return Err(AppError::invalid_input(format!(
            "纵向合并后列数（{}）超过 {MAX_COLUMNS} 列上限",
            out_headers.len()
        )));
    }

    let total_in_rows: u64 = sheets.iter().map(|s| s.row_count).sum();
    if total_in_rows > MAX_ROWS {
        return Err(AppError::invalid_input(format!(
            "纵向合并后总行数（{total_in_rows}）超过 {MAX_ROWS} 行上限"
        )));
    }

    let tmp_id = new_hex_id();
    let stage_tmp = format!("_uni_out_{tmp_id}");
    let res = (|| -> AppResult<_> {
        let mut union_branches = Vec::with_capacity(sheets.len());
        let mut params: Vec<DuckValue> = Vec::new();

        for (sh_ord, sh) in sheets.iter().enumerate() {
            let all_cols: Vec<usize> = (0..sh.headers.len()).collect();
            let parts = build_query_parts(sh, &[], &[], ValueMode::Raw, &all_cols, &[])?;
            let header_pos: HashMap<&str, usize> = sh
                .headers
                .iter()
                .enumerate()
                .map(|(i, h)| (h.as_str(), i))
                .collect();

            let mut projs = Vec::with_capacity(out_headers.len() + 2);
            projs.push(format!("{sh_ord} AS __sh_ord"));
            projs.push("s.__row_id AS __src_rid".to_string());
            for (oi, oh) in out_headers.iter().enumerate() {
                if include_source_column && oi + 1 == out_headers.len() {
                    params.push(DuckValue::Text(sh.name.clone()));
                    projs.push(format!("CAST(? AS VARCHAR) AS c_{oi}"));
                } else if let Some(&ci) = header_pos.get(oh.as_str()) {
                    projs.push(format!("{} AS c_{oi}", parts.eff_raw(sh, ci)));
                } else {
                    projs.push(format!("'' AS c_{oi}"));
                }
            }
            // Wrap per-sheet query cleanly (note: active_edits CTE can't nest inside UNION ALL directly,
            // so inline subquery if edits exist)
            if parts.cte.is_empty() {
                union_branches.push(format!("SELECT {} {}", projs.join(", "), parts.from_joins));
            } else {
                // Materialize edited sheet into its own temp table first
                let sub = format!("_uni_s{sh_ord}_{tmp_id}");
                conn.execute_batch(&format!(
                    "CREATE TEMP TABLE {sub} AS {}SELECT s.__row_id, {} {};",
                    parts.cte,
                    (0..sh.headers.len())
                        .map(|i| format!("{} AS c_{i}", parts.eff_raw(sh, i)))
                        .collect::<Vec<_>>()
                        .join(", "),
                    parts.from_joins
                ))?;
                let mut sub_projs = vec![
                    format!("{sh_ord} AS __sh_ord"),
                    "__row_id AS __src_rid".to_string(),
                ];
                for (oi, oh) in out_headers.iter().enumerate() {
                    if include_source_column && oi + 1 == out_headers.len() {
                        // param already pushed above
                        sub_projs.push(format!("CAST(? AS VARCHAR) AS c_{oi}"));
                    } else if let Some(&ci) = header_pos.get(oh.as_str()) {
                        sub_projs.push(format!("c_{ci} AS c_{oi}"));
                    } else {
                        sub_projs.push(format!("'' AS c_{oi}"));
                    }
                }
                union_branches.push(format!("SELECT {} FROM {sub}", sub_projs.join(", ")));
            }
        }

        let c_cols: Vec<String> = (0..out_headers.len()).map(|i| format!("c_{i}")).collect();
        let sql = format!(
            "CREATE TEMP TABLE {stage_tmp} AS
             SELECT (ROW_NUMBER() OVER (ORDER BY __sh_ord ASC, __src_rid ASC) - 1) AS __row_id, {}
             FROM ({}) u;",
            c_cols.join(", "),
            union_branches.join(" UNION ALL ")
        );
        conn.execute(&sql, duckdb::params_from_iter(params.iter()))?;

        let (temp_id, tv_tbl, meta, flags) =
            materialize_staging_into_temp_view(conn, &stage_tmp, out_headers, "纵向合并结果")?;

        let summary = DiffOrJoinSummary {
            baseline_rows: sheets[0].row_count,
            target_rows: total_in_rows.saturating_sub(sheets[0].row_count),
            result_rows: meta.row_count,
            unchanged: None,
            modified: None,
            added: None,
            removed: None,
            dup_baseline_keys: None,
            dup_target_keys: None,
            empty_keys: None,
            only_baseline_cols: None,
            only_target_cols: None,
            duplicate_right_samples: None,
        };
        Ok((temp_id, tv_tbl, meta, flags, summary))
    })();

    let _ = conn.execute(&format!("DROP TABLE IF EXISTS {stage_tmp}"), []);
    for sh_ord in 0..sheets.len() {
        let _ = conn.execute(&format!("DROP TABLE IF EXISTS _uni_s{sh_ord}_{tmp_id}"), []);
    }
    res
}

/// Backend chart series aggregation / stride sampling (`query_chart_series` IPC #34, SRS §5.8).
/// Guarantees `<= max_points` (2,000) points and preserves missing / non-numeric cells as `null`.
pub fn query_chart_series_from_sheet(
    conn: &Connection,
    sheet: &ResolvedSheet,
    config: &ChartQueryConfig,
) -> AppResult<ChartSeriesPayload> {
    if config.series.is_empty() {
        return Err(AppError::invalid_input("请至少选择一个度量序列列"));
    }
    let x_idx = find_col(&sheet.headers, &config.x_field)?;
    let y_indices: Vec<usize> = config
        .series
        .iter()
        .map(|s| find_col(&sheet.headers, &s.y_field))
        .collect::<AppResult<Vec<_>>>()?;

    let max_pts = config.max_points.clamp(10, 2_000);
    let mut needed = vec![x_idx];
    needed.extend(&y_indices);
    let parts = build_query_parts(sheet, &[], &[], ValueMode::Raw, &needed, &[])?;

    let x_raw = parts.eff_raw(sheet, x_idx);
    let want_group_agg = config
        .series
        .iter()
        .any(|s| s.agg.unwrap_or(ChartAgg::Sum) != ChartAgg::None)
        && config.chart_type != ChartType::Scatter;

    let mut categories: Vec<String> = Vec::new();
    let mut series_values: Vec<Vec<Option<f64>>> = vec![Vec::new(); config.series.len()];
    let applied_strategy: &str;
    let aggregated_or_sampled: bool;

    if want_group_agg {
        let agg_exprs: Vec<String> = config
            .series
            .iter()
            .enumerate()
            .map(|(i, spec)| {
                let yi = y_indices[i];
                let yr = parts.eff_raw(sheet, yi);
                let yn = parts.eff_num(sheet, yi);
                match spec.agg.unwrap_or(ChartAgg::Sum) {
                    ChartAgg::Avg => format!("AVG({yn})"),
                    ChartAgg::Count => {
                        format!("CAST(COUNT(CASE WHEN {yr} <> '' THEN 1 END) AS DOUBLE)")
                    }
                    ChartAgg::Max => format!("MAX({yn})"),
                    ChartAgg::Min => format!("MIN({yn})"),
                    ChartAgg::Sum | ChartAgg::None => format!("FSUM({yn})"),
                }
            })
            .collect();

        // Keep original appearance order via MIN(s.__row_id)
        let sql = format!(
            "{}SELECT {x_raw} AS __cat, {} {} GROUP BY {x_raw} ORDER BY MIN(s.__row_id) ASC LIMIT {max_pts}",
            parts.cte,
            agg_exprs.join(", "),
            parts.from_joins
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows_iter = stmt.query_map([], |r| {
            let cat: Option<String> = r.get(0)?;
            let mut vals = Vec::with_capacity(config.series.len());
            for i in 0..config.series.len() {
                let v: Option<f64> = r.get(1 + i)?;
                vals.push(v.filter(|x| x.is_finite()));
            }
            Ok((cat.unwrap_or_default(), vals))
        })?;
        for row in rows_iter {
            let (cat, vals) = row?;
            categories.push(cat);
            for (i, v) in vals.into_iter().enumerate() {
                series_values[i].push(v);
            }
        }
        applied_strategy = "grouped_agg";
        aggregated_or_sampled = sheet.row_count as usize > categories.len();
    } else {
        let stride = if sheet.row_count > max_pts as u64 {
            sheet.row_count.div_ceil(max_pts as u64)
        } else {
            1
        };
        let y_exprs: Vec<String> = y_indices
            .iter()
            .map(|&yi| parts.eff_num(sheet, yi))
            .collect();
        let stride_cond = if stride > 1 {
            format!("WHERE (s.__row_id % {stride}) = 0")
        } else {
            String::new()
        };
        let sql = format!(
            "{}SELECT {x_raw}, {} {} {stride_cond} ORDER BY s.__row_id ASC LIMIT {max_pts}",
            parts.cte,
            y_exprs.join(", "),
            parts.from_joins
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows_iter = stmt.query_map([], |r| {
            let cat: Option<String> = r.get(0)?;
            let mut vals = Vec::with_capacity(config.series.len());
            for i in 0..config.series.len() {
                let v: Option<f64> = r.get(1 + i)?;
                vals.push(v.filter(|x| x.is_finite()));
            }
            Ok((cat.unwrap_or_default(), vals))
        })?;
        for row in rows_iter {
            let (cat, vals) = row?;
            categories.push(cat);
            for (i, v) in vals.into_iter().enumerate() {
                series_values[i].push(v);
            }
        }
        if stride > 1 {
            applied_strategy = "stride_sample";
            aggregated_or_sampled = true;
        } else {
            applied_strategy = "raw";
            aggregated_or_sampled = false;
        }
    }

    let series_out: Vec<ChartSeriesData> = config
        .series
        .iter()
        .enumerate()
        .map(|(i, spec)| ChartSeriesData {
            name: spec.y_field.clone(),
            render_as: spec.render_as.clone(),
            y_axis_index: spec.y_axis_index,
            values: std::mem::take(&mut series_values[i]),
        })
        .collect();

    Ok(ChartSeriesPayload {
        categories,
        series: series_out,
        aggregated_or_sampled,
        applied_strategy: applied_strategy.to_string(),
        source_row_count: sheet.row_count,
    })
}
