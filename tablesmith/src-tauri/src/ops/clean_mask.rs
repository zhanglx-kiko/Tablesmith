use std::collections::{HashMap, HashSet};

use duckdb::Connection;
use duckdb::types::Value as DuckValue;

use crate::engine::ingest::profile_duckdb_table;
use crate::engine::query_builder::build_query_parts;
use crate::engine::schema::{
    MAX_COLUMNS, ResolvedSheet, create_data_table_sql, create_meta_table_sql,
};
use crate::error::{AppError, AppResult};
use crate::ops::expr_ast::compile_expression_to_sql;
use crate::ops::numeric_date::{parse_date_cell, parse_numeric_cell};
use crate::security::new_hex_id;
use crate::types::{
    ColumnProfile, CompanionFlags, FilterOperator, MaskStrategy, PivotColDescriptor, RecipeStep,
    ValueMode,
};

pub struct MaterializedSnapshot {
    pub snapshot_table: String,
    pub snapshot_meta_table: Option<String>,
    pub headers: Vec<String>,
    pub column_profiles: Vec<ColumnProfile>,
    pub companion_flags: Vec<CompanionFlags>,
    pub pivot_col_meta: Option<Vec<PivotColDescriptor>>,
    pub has_display: bool,
    pub has_formulas: bool,
    pub rows_after: u64,
}

fn find_col_idx(headers: &[String], col: &str) -> AppResult<usize> {
    headers
        .iter()
        .position(|h| h == col)
        .ok_or_else(|| AppError::missing_column(format!("缺少所需列「{col}」")))
}

fn escape_re2_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        if matches!(
            ch,
            '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Helper to create final typed snapshot table from a staging VARCHAR table `raw_tmp` (`__row_id`, `c_0..c_{n-1}`),
/// computing accurate column profiles & companion columns (`n_i`, `d_i`), and selectively carrying over
/// untouched `m_` sparse display/formula records (strictly erasing modified cells per RL-04 / SDD §7.3 #12).
pub fn finalize_snapshot_from_staging(
    conn: &Connection,
    raw_tmp: &str,
    headers: Vec<String>,
    source_meta_table: Option<&str>,
    source_edits_table: Option<&str>,
    row_id_mapping_table: Option<&str>, // optional table (new_row_id, old_row_id)
    col_mapping: Option<&[(usize, usize)]>, // (new_col_idx, old_col_idx) for untouched columns only
) -> AppResult<MaterializedSnapshot> {
    let col_count = headers.len();
    if col_count == 0 || col_count > MAX_COLUMNS {
        return Err(AppError::invalid_input(format!(
            "结果表列数超出允许范围（1 ~ {MAX_COLUMNS} 列，当前 {col_count} 列）"
        )));
    }

    let (profiles, flags) = profile_duckdb_table(conn, raw_tmp, col_count)?;
    let snap_id = new_hex_id();
    let snap_tbl = format!("st_{snap_id}");
    let ddl = create_data_table_sql(&snap_tbl, &flags, false)?;
    conn.execute_batch(&ddl)?;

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
        "INSERT INTO {snap_tbl} SELECT {} FROM {raw_tmp} ORDER BY __row_id ASC;",
        select_cols.join(", ")
    ))?;

    let rows_after: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM {snap_tbl}"), [], |r| {
        r.get(0)
    })?;

    // Carry over untouched sparse display/formula records when mapping is provided
    let mut snapshot_meta_table = None;
    let mut has_display = false;
    let mut has_formulas = false;

    if let (Some(src_meta), Some(map_tbl), Some(col_map)) =
        (source_meta_table, row_id_mapping_table, col_mapping)
        && !col_map.is_empty()
    {
        let meta_tbl = format!("stm_{snap_id}");
        conn.execute_batch(&create_meta_table_sql(&meta_tbl)?)?;

        // Build VALUES list for (old_col, new_col) mapping
        let col_values: Vec<String> = col_map
            .iter()
            .map(|(new_c, old_c)| format!("({old_c}, {new_c})"))
            .collect();

        let exclude_edits = if let Some(ed) = source_edits_table {
            format!(
                "AND NOT EXISTS (SELECT 1 FROM {ed} e WHERE e.status = 'active' AND e.row_id = m.row_id AND e.col_idx = m.col_idx)"
            )
        } else {
            String::new()
        };

        let sql = format!(
            "INSERT INTO {meta_tbl} (row_id, col_idx, display_text, formula_text)
                 SELECT rm.new_row_id, cm.new_col, m.display_text, m.formula_text
                 FROM {src_meta} m
                 JOIN {map_tbl} rm ON rm.old_row_id = m.row_id
                 JOIN (VALUES {}) AS cm(old_col, new_col) ON cm.old_col = m.col_idx
                 WHERE 1=1 {exclude_edits};",
            col_values.join(", ")
        );
        conn.execute_batch(&sql)?;

        let (d_cnt, f_cnt): (i64, i64) = conn.query_row(
            &format!("SELECT COUNT(display_text), COUNT(formula_text) FROM {meta_tbl}"),
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if d_cnt > 0 || f_cnt > 0 {
            has_display = d_cnt > 0;
            has_formulas = f_cnt > 0;
            snapshot_meta_table = Some(meta_tbl);
        } else {
            let _ = conn.execute(&format!("DROP TABLE IF EXISTS {meta_tbl}"), []);
        }
    }

    Ok(MaterializedSnapshot {
        snapshot_table: snap_tbl,
        snapshot_meta_table,
        headers,
        column_profiles: profiles,
        companion_flags: flags,
        pivot_col_meta: None,
        has_display,
        has_formulas,
        rows_after: rows_after.max(0) as u64,
    })
}

/// Execute any non-pivot single-table `RecipeStep` against `source` and materialize into `st_<hex>`.
pub fn execute_non_pivot_step(
    conn: &Connection,
    source: &ResolvedSheet,
    step: &RecipeStep,
) -> AppResult<MaterializedSnapshot> {
    let col_count = source.headers.len();
    let all_cols: Vec<usize> = (0..col_count).collect();
    let parts = build_query_parts(source, &[], &[], ValueMode::Raw, &all_cols, &[])?;

    let tmp_id = new_hex_id();
    let raw_tmp = format!("_tmp_stage_{tmp_id}");
    let map_tmp = format!("_tmp_map_{tmp_id}");

    let res = (|| -> AppResult<MaterializedSnapshot> {
        match step {
            RecipeStep::Trim { cols } => {
                let target_set: HashSet<usize> = match cols {
                    Some(list) if !list.is_empty() => {
                        let mut s = HashSet::new();
                        for name in list {
                            s.insert(find_col_idx(&source.headers, name)?);
                        }
                        s
                    }
                    _ => (0..col_count).collect(),
                };
                let exprs: Vec<String> = (0..col_count)
                    .map(|i| {
                        let raw = parts.eff_raw(source, i);
                        if target_set.contains(&i) {
                            format!("ts_trim_ws({raw}) AS c_{i}")
                        } else {
                            format!("{raw} AS c_{i}")
                        }
                    })
                    .collect();
                conn.execute_batch(&format!(
                    "CREATE TEMP TABLE {raw_tmp} AS {}SELECT s.__row_id AS __row_id, {} {} {} ORDER BY s.__row_id ASC;",
                    parts.cte,
                    exprs.join(", "),
                    parts.from_joins,
                    parts.where_clause
                ))?;
                conn.execute_batch(&format!(
                    "CREATE TEMP TABLE {map_tmp} AS SELECT __row_id AS new_row_id, __row_id AS old_row_id FROM {raw_tmp};"
                ))?;
                // Only preserve meta on columns that were NOT trimmed
                let untouched: Vec<(usize, usize)> = (0..col_count)
                    .filter(|i| !target_set.contains(i))
                    .map(|i| (i, i))
                    .collect();
                finalize_snapshot_from_staging(
                    conn,
                    &raw_tmp,
                    source.headers.clone(),
                    source.meta_table.as_deref(),
                    source.edits_table.as_deref(),
                    Some(&map_tmp),
                    Some(&untouched),
                )
            }

            RecipeStep::RemoveEmptyRows => {
                let exprs: Vec<String> = (0..col_count)
                    .map(|i| format!("{} AS c_{i}", parts.eff_raw(source, i)))
                    .collect();
                let non_empty: Vec<String> = (0..col_count)
                    .map(|i| format!("ts_trim_ws({}) <> ''", parts.eff_raw(source, i)))
                    .collect();
                let cond = non_empty.join(" OR ");
                conn.execute_batch(&format!(
                    "CREATE TEMP TABLE {map_tmp} AS {}SELECT (ROW_NUMBER() OVER (ORDER BY s.__row_id ASC) - 1) AS new_row_id, s.__row_id AS old_row_id, {} {} WHERE ({cond});",
                    parts.cte,
                    exprs.join(", "),
                    parts.from_joins
                ))?;
                let c_list: Vec<String> = (0..col_count).map(|i| format!("c_{i}")).collect();
                conn.execute_batch(&format!(
                    "CREATE TEMP TABLE {raw_tmp} AS SELECT new_row_id AS __row_id, {} FROM {map_tmp};",
                    c_list.join(", ")
                ))?;
                let all_map: Vec<(usize, usize)> = (0..col_count).map(|i| (i, i)).collect();
                finalize_snapshot_from_staging(
                    conn,
                    &raw_tmp,
                    source.headers.clone(),
                    source.meta_table.as_deref(),
                    source.edits_table.as_deref(),
                    Some(&map_tmp),
                    Some(&all_map),
                )
            }

            RecipeStep::Dedupe { cols } => {
                let key_indices: Vec<usize> = match cols {
                    Some(list) if !list.is_empty() => {
                        let mut v = Vec::with_capacity(list.len());
                        for name in list {
                            v.push(find_col_idx(&source.headers, name)?);
                        }
                        v
                    }
                    _ => (0..col_count).collect(),
                };
                let exprs: Vec<String> = (0..col_count)
                    .map(|i| format!("{} AS c_{i}", parts.eff_raw(source, i)))
                    .collect();
                let part_exprs: Vec<String> = key_indices
                    .iter()
                    .map(|&i| format!("ts_dedupe_key({})", parts.eff_raw(source, i)))
                    .collect();

                conn.execute_batch(&format!(
                    "CREATE TEMP TABLE {map_tmp} AS
                     {}SELECT (ROW_NUMBER() OVER (ORDER BY old_row_id ASC) - 1) AS new_row_id, *
                     FROM (
                       SELECT s.__row_id AS old_row_id, {},
                              ROW_NUMBER() OVER (PARTITION BY {} ORDER BY s.__row_id ASC) AS __rn
                       {}
                     ) sub
                     WHERE __rn = 1;",
                    parts.cte,
                    exprs.join(", "),
                    part_exprs.join(", "),
                    parts.from_joins
                ))?;
                let c_list: Vec<String> = (0..col_count).map(|i| format!("c_{i}")).collect();
                conn.execute_batch(&format!(
                    "CREATE TEMP TABLE {raw_tmp} AS SELECT new_row_id AS __row_id, {} FROM {map_tmp};",
                    c_list.join(", ")
                ))?;
                let all_map: Vec<(usize, usize)> = (0..col_count).map(|i| (i, i)).collect();
                finalize_snapshot_from_staging(
                    conn,
                    &raw_tmp,
                    source.headers.clone(),
                    source.meta_table.as_deref(),
                    source.edits_table.as_deref(),
                    Some(&map_tmp),
                    Some(&all_map),
                )
            }

            RecipeStep::NormalizeNumbers { cols } => {
                let target_set: HashSet<usize> = if cols.is_empty() {
                    (0..col_count).collect()
                } else {
                    let mut s = HashSet::new();
                    for name in cols {
                        s.insert(find_col_idx(&source.headers, name)?);
                    }
                    s
                };
                let exprs: Vec<String> = (0..col_count)
                    .map(|i| {
                        let raw = parts.eff_raw(source, i);
                        if target_set.contains(&i) {
                            format!("ts_normalize_num({raw}) AS c_{i}")
                        } else {
                            format!("{raw} AS c_{i}")
                        }
                    })
                    .collect();
                conn.execute_batch(&format!(
                    "CREATE TEMP TABLE {raw_tmp} AS {}SELECT s.__row_id AS __row_id, {} {} ORDER BY s.__row_id ASC;",
                    parts.cte,
                    exprs.join(", "),
                    parts.from_joins
                ))?;
                conn.execute_batch(&format!(
                    "CREATE TEMP TABLE {map_tmp} AS SELECT __row_id AS new_row_id, __row_id AS old_row_id FROM {raw_tmp};"
                ))?;
                let untouched: Vec<(usize, usize)> = (0..col_count)
                    .filter(|i| !target_set.contains(i))
                    .map(|i| (i, i))
                    .collect();
                finalize_snapshot_from_staging(
                    conn,
                    &raw_tmp,
                    source.headers.clone(),
                    source.meta_table.as_deref(),
                    source.edits_table.as_deref(),
                    Some(&map_tmp),
                    Some(&untouched),
                )
            }

            RecipeStep::NormalizeDates { cols } => {
                let target_set: HashSet<usize> = if cols.is_empty() {
                    (0..col_count).collect()
                } else {
                    let mut s = HashSet::new();
                    for name in cols {
                        s.insert(find_col_idx(&source.headers, name)?);
                    }
                    s
                };
                let exprs: Vec<String> = (0..col_count)
                    .map(|i| {
                        let raw = parts.eff_raw(source, i);
                        if target_set.contains(&i) {
                            format!("ts_normalize_date({raw}) AS c_{i}")
                        } else {
                            format!("{raw} AS c_{i}")
                        }
                    })
                    .collect();
                conn.execute_batch(&format!(
                    "CREATE TEMP TABLE {raw_tmp} AS {}SELECT s.__row_id AS __row_id, {} {} ORDER BY s.__row_id ASC;",
                    parts.cte,
                    exprs.join(", "),
                    parts.from_joins
                ))?;
                conn.execute_batch(&format!(
                    "CREATE TEMP TABLE {map_tmp} AS SELECT __row_id AS new_row_id, __row_id AS old_row_id FROM {raw_tmp};"
                ))?;
                let untouched: Vec<(usize, usize)> = (0..col_count)
                    .filter(|i| !target_set.contains(i))
                    .map(|i| (i, i))
                    .collect();
                finalize_snapshot_from_staging(
                    conn,
                    &raw_tmp,
                    source.headers.clone(),
                    source.meta_table.as_deref(),
                    source.edits_table.as_deref(),
                    Some(&map_tmp),
                    Some(&untouched),
                )
            }

            RecipeStep::UnifyVariants {
                col,
                canonical,
                variants,
            } => {
                let col_idx = find_col_idx(&source.headers, col)?;
                let mut params: Vec<DuckValue> = Vec::new();
                let mut exprs = Vec::with_capacity(col_count);
                for i in 0..col_count {
                    let raw = parts.eff_raw(source, i);
                    if i == col_idx && !variants.is_empty() {
                        let ph = vec!["?"; variants.len()].join(", ");
                        for v in variants {
                            params.push(DuckValue::Text(v.clone()));
                        }
                        params.push(DuckValue::Text(canonical.clone()));
                        exprs.push(format!(
                            "CASE WHEN {raw} IN ({ph}) THEN ? ELSE {raw} END AS c_{i}"
                        ));
                    } else {
                        exprs.push(format!("{raw} AS c_{i}"));
                    }
                }
                let sql = format!(
                    "CREATE TEMP TABLE {raw_tmp} AS {}SELECT s.__row_id AS __row_id, {} {} ORDER BY s.__row_id ASC;",
                    parts.cte,
                    exprs.join(", "),
                    parts.from_joins
                );
                conn.execute(&sql, duckdb::params_from_iter(params.iter()))?;
                conn.execute_batch(&format!(
                    "CREATE TEMP TABLE {map_tmp} AS SELECT __row_id AS new_row_id, __row_id AS old_row_id FROM {raw_tmp};"
                ))?;
                let untouched: Vec<(usize, usize)> = (0..col_count)
                    .filter(|&i| i != col_idx)
                    .map(|i| (i, i))
                    .collect();
                finalize_snapshot_from_staging(
                    conn,
                    &raw_tmp,
                    source.headers.clone(),
                    source.meta_table.as_deref(),
                    source.edits_table.as_deref(),
                    Some(&map_tmp),
                    Some(&untouched),
                )
            }

            RecipeStep::ReplaceText {
                col,
                find,
                replace,
                case_sensitive,
            } => {
                if find.is_empty() {
                    return Err(AppError::invalid_input("查找内容不能为空"));
                }
                let col_idx = find_col_idx(&source.headers, col)?;
                let mut params: Vec<DuckValue> = Vec::new();
                let mut exprs = Vec::with_capacity(col_count);
                for i in 0..col_count {
                    let raw = parts.eff_raw(source, i);
                    if i == col_idx {
                        if *case_sensitive {
                            params.push(DuckValue::Text(find.clone()));
                            params.push(DuckValue::Text(replace.clone()));
                            exprs.push(format!("replace({raw}, ?, ?) AS c_{i}"));
                        } else {
                            let escaped_re = escape_re2_literal(find);
                            params.push(DuckValue::Text(format!("(?i){escaped_re}")));
                            params.push(DuckValue::Text(replace.clone()));
                            exprs.push(format!("regexp_replace({raw}, ?, ?, 'g') AS c_{i}"));
                        }
                    } else {
                        exprs.push(format!("{raw} AS c_{i}"));
                    }
                }
                let sql = format!(
                    "CREATE TEMP TABLE {raw_tmp} AS {}SELECT s.__row_id AS __row_id, {} {} ORDER BY s.__row_id ASC;",
                    parts.cte,
                    exprs.join(", "),
                    parts.from_joins
                );
                conn.execute(&sql, duckdb::params_from_iter(params.iter()))?;
                conn.execute_batch(&format!(
                    "CREATE TEMP TABLE {map_tmp} AS SELECT __row_id AS new_row_id, __row_id AS old_row_id FROM {raw_tmp};"
                ))?;
                let untouched: Vec<(usize, usize)> = (0..col_count)
                    .filter(|&i| i != col_idx)
                    .map(|i| (i, i))
                    .collect();
                finalize_snapshot_from_staging(
                    conn,
                    &raw_tmp,
                    source.headers.clone(),
                    source.meta_table.as_deref(),
                    source.edits_table.as_deref(),
                    Some(&map_tmp),
                    Some(&untouched),
                )
            }

            RecipeStep::SplitColumn {
                col,
                delimiter,
                new_cols,
            } => {
                let col_idx = find_col_idx(&source.headers, col)?;
                if delimiter.is_empty() {
                    return Err(AppError::invalid_input("拆分分隔符不能为空"));
                }
                if new_cols.len() < 2 || new_cols.len() > 32 {
                    return Err(AppError::invalid_input("拆分目标列数量必须在 2 ~ 32 之间"));
                }
                if col_count + new_cols.len() > MAX_COLUMNS {
                    return Err(AppError::invalid_input(format!(
                        "拆分后总列数超过 {MAX_COLUMNS} 列上限"
                    )));
                }
                let existing: HashSet<&str> = source.headers.iter().map(String::as_str).collect();
                let mut seen_new: HashSet<&str> = HashSet::new();
                for nc in new_cols {
                    let t = nc.trim();
                    if t.is_empty() {
                        return Err(AppError::invalid_input("拆分新列名不能为空"));
                    }
                    if existing.contains(t) || !seen_new.insert(t) {
                        return Err(AppError::invalid_input(format!(
                            "拆分新列名「{t}」与现有列或新列名冲突"
                        )));
                    }
                }

                let mut params: Vec<DuckValue> = Vec::new();
                let mut exprs: Vec<String> = (0..col_count)
                    .map(|i| format!("{} AS c_{i}", parts.eff_raw(source, i)))
                    .collect();

                let src_raw = parts.eff_raw(source, col_idx);
                for (k, _) in new_cols.iter().enumerate() {
                    let out_idx = col_count + k;
                    params.push(DuckValue::Text(delimiter.clone()));
                    let part_no = k + 1;
                    exprs.push(format!(
                        "COALESCE(split_part({src_raw}, ?, {part_no}), '') AS c_{out_idx}"
                    ));
                }

                let sql = format!(
                    "CREATE TEMP TABLE {raw_tmp} AS {}SELECT s.__row_id AS __row_id, {} {} ORDER BY s.__row_id ASC;",
                    parts.cte,
                    exprs.join(", "),
                    parts.from_joins
                );
                conn.execute(&sql, duckdb::params_from_iter(params.iter()))?;
                conn.execute_batch(&format!(
                    "CREATE TEMP TABLE {map_tmp} AS SELECT __row_id AS new_row_id, __row_id AS old_row_id FROM {raw_tmp};"
                ))?;
                let mut next_headers = source.headers.clone();
                next_headers.extend(new_cols.iter().map(|s| s.trim().to_string()));
                let untouched: Vec<(usize, usize)> = (0..col_count).map(|i| (i, i)).collect();
                finalize_snapshot_from_staging(
                    conn,
                    &raw_tmp,
                    next_headers,
                    source.meta_table.as_deref(),
                    source.edits_table.as_deref(),
                    Some(&map_tmp),
                    Some(&untouched),
                )
            }

            RecipeStep::FillMissing {
                col,
                strategy,
                default_value,
            } => {
                let col_idx = find_col_idx(&source.headers, col)?;
                if *strategy == crate::types::FillMissingStrategy::DropRow {
                    let exprs: Vec<String> = (0..col_count)
                        .map(|i| format!("{} AS c_{i}", parts.eff_raw(source, i)))
                        .collect();
                    let raw = parts.eff_raw(source, col_idx);
                    conn.execute_batch(&format!(
                        "CREATE TEMP TABLE {map_tmp} AS {}SELECT (ROW_NUMBER() OVER (ORDER BY s.__row_id ASC) - 1) AS new_row_id, s.__row_id AS old_row_id, {} {} WHERE ts_trim_ws({raw}) <> '';",
                        parts.cte,
                        exprs.join(", "),
                        parts.from_joins
                    ))?;
                    let c_list: Vec<String> = (0..col_count).map(|i| format!("c_{i}")).collect();
                    conn.execute_batch(&format!(
                        "CREATE TEMP TABLE {raw_tmp} AS SELECT new_row_id AS __row_id, {} FROM {map_tmp};",
                        c_list.join(", ")
                    ))?;
                    let all_map: Vec<(usize, usize)> = (0..col_count).map(|i| (i, i)).collect();
                    finalize_snapshot_from_staging(
                        conn,
                        &raw_tmp,
                        source.headers.clone(),
                        source.meta_table.as_deref(),
                        source.edits_table.as_deref(),
                        Some(&map_tmp),
                        Some(&all_map),
                    )
                } else {
                    let fill_val = default_value.clone().unwrap_or_default();
                    let mut params = Vec::new();
                    let mut exprs = Vec::with_capacity(col_count);
                    for i in 0..col_count {
                        let raw = parts.eff_raw(source, i);
                        if i == col_idx {
                            params.push(DuckValue::Text(fill_val.clone()));
                            exprs.push(format!(
                                "CASE WHEN ts_trim_ws({raw}) = '' THEN ? ELSE {raw} END AS c_{i}"
                            ));
                        } else {
                            exprs.push(format!("{raw} AS c_{i}"));
                        }
                    }
                    let sql = format!(
                        "CREATE TEMP TABLE {raw_tmp} AS {}SELECT s.__row_id AS __row_id, {} {} ORDER BY s.__row_id ASC;",
                        parts.cte,
                        exprs.join(", "),
                        parts.from_joins
                    );
                    conn.execute(&sql, duckdb::params_from_iter(params.iter()))?;
                    conn.execute_batch(&format!(
                        "CREATE TEMP TABLE {map_tmp} AS SELECT __row_id AS new_row_id, __row_id AS old_row_id FROM {raw_tmp};"
                    ))?;
                    let untouched: Vec<(usize, usize)> = (0..col_count)
                        .filter(|&i| i != col_idx)
                        .map(|i| (i, i))
                        .collect();
                    finalize_snapshot_from_staging(
                        conn,
                        &raw_tmp,
                        source.headers.clone(),
                        source.meta_table.as_deref(),
                        source.edits_table.as_deref(),
                        Some(&map_tmp),
                        Some(&untouched),
                    )
                }
            }

            RecipeStep::Filter { logic, conditions } => {
                if conditions.is_empty() || conditions.len() > 20 {
                    return Err(AppError::invalid_input(
                        "复合筛选条件数量必须在 1 ~ 20 条之间",
                    ));
                }
                let mut cond_sqls = Vec::with_capacity(conditions.len());
                let mut params: Vec<DuckValue> = Vec::new();

                for cond in conditions {
                    let col_idx = find_col_idx(&source.headers, &cond.col)?;
                    let profile = source
                        .column_profiles
                        .get(col_idx)
                        .copied()
                        .unwrap_or(ColumnProfile::Text);
                    let raw = parts.eff_raw(source, col_idx);
                    let num = parts.eff_num(source, col_idx);
                    let dt = parts.eff_date(source, col_idx);
                    let val = cond.value.as_deref().unwrap_or("");

                    match cond.op {
                        FilterOperator::IsEmpty => {
                            cond_sqls.push(format!("ts_trim_ws({raw}) = ''"));
                        }
                        FilterOperator::NotEmpty => {
                            cond_sqls.push(format!("ts_trim_ws({raw}) <> ''"));
                        }
                        FilterOperator::Contains => {
                            params.push(DuckValue::Text(val.to_lowercase()));
                            cond_sqls.push(format!("contains(lower({raw}), ?)"));
                        }
                        FilterOperator::NotContains => {
                            params.push(DuckValue::Text(val.to_lowercase()));
                            cond_sqls.push(format!("NOT contains(lower({raw}), ?)"));
                        }
                        FilterOperator::Eq | FilterOperator::Neq => {
                            let eq = cond.op == FilterOperator::Eq;
                            if let Some(n) = parse_numeric_cell(val) {
                                params.push(DuckValue::Double(n));
                                params.push(DuckValue::Text(val.to_lowercase()));
                                let p = format!("(({num} = ?) OR (lower({raw}) = ?))");
                                cond_sqls.push(if eq { p } else { format!("NOT ({p})") });
                            } else if profile == ColumnProfile::Date {
                                if let Some(ms) = parse_date_cell(val) {
                                    params.push(DuckValue::BigInt(ms));
                                    params.push(DuckValue::Text(val.to_lowercase()));
                                    let p = format!("(({dt} = ?) OR (lower({raw}) = ?))");
                                    cond_sqls.push(if eq { p } else { format!("NOT ({p})") });
                                } else {
                                    params.push(DuckValue::Text(val.to_lowercase()));
                                    let cmp = if eq { "=" } else { "<>" };
                                    cond_sqls.push(format!("lower({raw}) {cmp} ?"));
                                }
                            } else {
                                params.push(DuckValue::Text(val.to_lowercase()));
                                let cmp = if eq { "=" } else { "<>" };
                                cond_sqls.push(format!("lower({raw}) {cmp} ?"));
                            }
                        }
                        FilterOperator::Gt
                        | FilterOperator::Lt
                        | FilterOperator::Gte
                        | FilterOperator::Lte => {
                            let sql_op = match cond.op {
                                FilterOperator::Gt => ">",
                                FilterOperator::Lt => "<",
                                FilterOperator::Gte => ">=",
                                FilterOperator::Lte => "<=",
                                _ => unreachable!(),
                            };
                            if let Some(n) = parse_numeric_cell(val) {
                                params.push(DuckValue::Double(n));
                                cond_sqls.push(format!("({num} IS NOT NULL AND {num} {sql_op} ?)"));
                            } else if let Some(ms) = parse_date_cell(val) {
                                params.push(DuckValue::BigInt(ms));
                                cond_sqls.push(format!("({dt} IS NOT NULL AND {dt} {sql_op} ?)"));
                            } else {
                                params.push(DuckValue::Text(val.to_lowercase()));
                                cond_sqls
                                    .push(format!("({raw} <> '' AND lower({raw}) {sql_op} ?)"));
                            }
                        }
                    }
                }

                let joiner = if *logic == crate::types::FilterLogic::Or {
                    " OR "
                } else {
                    " AND "
                };
                let exprs: Vec<String> = (0..col_count)
                    .map(|i| format!("{} AS c_{i}", parts.eff_raw(source, i)))
                    .collect();
                let sql = format!(
                    "CREATE TEMP TABLE {map_tmp} AS {}SELECT (ROW_NUMBER() OVER (ORDER BY s.__row_id ASC) - 1) AS new_row_id, s.__row_id AS old_row_id, {} {} WHERE ({});",
                    parts.cte,
                    exprs.join(", "),
                    parts.from_joins,
                    cond_sqls.join(joiner)
                );
                conn.execute(&sql, duckdb::params_from_iter(params.iter()))?;
                let c_list: Vec<String> = (0..col_count).map(|i| format!("c_{i}")).collect();
                conn.execute_batch(&format!(
                    "CREATE TEMP TABLE {raw_tmp} AS SELECT new_row_id AS __row_id, {} FROM {map_tmp};",
                    c_list.join(", ")
                ))?;
                let all_map: Vec<(usize, usize)> = (0..col_count).map(|i| (i, i)).collect();
                finalize_snapshot_from_staging(
                    conn,
                    &raw_tmp,
                    source.headers.clone(),
                    source.meta_table.as_deref(),
                    source.edits_table.as_deref(),
                    Some(&map_tmp),
                    Some(&all_map),
                )
            }

            RecipeStep::ComputeExpr { new_col, expr } => {
                let clean_name = new_col.trim();
                if clean_name.is_empty() {
                    return Err(AppError::invalid_input("计算列名称不能为空"));
                }
                if source.headers.iter().any(|h| h == clean_name) {
                    return Err(AppError::invalid_input(format!(
                        "计算列名「{clean_name}」与现有列重名"
                    )));
                }
                if col_count + 1 > MAX_COLUMNS {
                    return Err(AppError::invalid_input(format!(
                        "新增计算列后超过 {MAX_COLUMNS} 列上限"
                    )));
                }

                let compiled = compile_expression_to_sql(
                    expr,
                    &source.headers,
                    &|idx| parts.eff_raw(source, idx),
                    &|idx| parts.eff_num(source, idx),
                )?;

                // Sample up to 500 rows of the computed expression only (avoids full-table staging
                // and redundant re-parsing of untouched existing columns).
                let sample_sql = format!(
                    "{}SELECT {} {} LIMIT 500",
                    parts.cte, compiled.value_sql, parts.from_joins
                );
                let mut sample_vals: Vec<Vec<String>> = Vec::with_capacity(500);
                {
                    let mut stmt = conn.prepare(&sample_sql)?;
                    let mut rows = stmt.query(duckdb::params_from_iter(compiled.params.iter()))?;
                    while let Some(r) = rows.next()? {
                        sample_vals.push(vec![r.get::<_, String>(0).unwrap_or_default()]);
                    }
                }
                let (new_profiles, new_flags) =
                    crate::engine::ingest::profile_columns(1, &sample_vals);
                let new_profile = new_profiles.first().copied().unwrap_or(ColumnProfile::Text);
                let new_flag = new_flags.first().copied().unwrap_or_default();

                let mut next_headers = source.headers.clone();
                next_headers.push(clean_name.to_string());
                let mut next_profiles = source.column_profiles.clone();
                next_profiles.push(new_profile);
                let mut next_flags = source.companion_flags.clone();
                next_flags.push(new_flag);

                let snap_id = new_hex_id();
                let snap_tbl = format!("st_{snap_id}");

                // Single-pass `CREATE TABLE AS SELECT` carrying untouched raw/num/date columns
                // directly from `source` with exact schema types and ZERO `DOUBLE->VARCHAR->TRY_CAST`
                // round-tripping when the expression is purely numeric.
                let mut inner_cols: Vec<String> = Vec::with_capacity(col_count * 3 + 3);
                let mut outer_cols: Vec<String> = Vec::with_capacity(col_count * 3 + 4);
                inner_cols.push("CAST(s.__row_id AS BIGINT) AS __row_id".to_string());
                outer_cols.push("__row_id".to_string());
                for (i, fl) in source.companion_flags.iter().enumerate() {
                    inner_cols.push(format!(
                        "CAST(COALESCE({}, '') AS VARCHAR) AS c_{i}",
                        parts.eff_raw(source, i)
                    ));
                    outer_cols.push(format!("c_{i}"));
                    if fl.has_num {
                        inner_cols.push(format!(
                            "CAST({} AS DOUBLE) AS n_{i}",
                            parts.eff_num(source, i)
                        ));
                        outer_cols.push(format!("n_{i}"));
                    }
                    if fl.has_date {
                        inner_cols.push(format!(
                            "CAST({} AS BIGINT) AS d_{i}",
                            parts.eff_date(source, i)
                        ));
                        outer_cols.push(format!("d_{i}"));
                    }
                }

                let c_new = format!("c_{col_count}");
                let n_new = format!("n_{col_count}");
                let d_new = format!("d_{col_count}");

                let exec_params: Vec<DuckValue>;
                if let Some((num_sql, err_sql, pair_params)) = compiled
                    .numeric_direct
                    .filter(|_| new_flag.has_num && !new_flag.has_date)
                {
                    inner_cols.push(format!("CAST(({num_sql}) AS DOUBLE) AS __new_n"));
                    inner_cols.push(format!("CAST(({err_sql}) AS VARCHAR) AS __new_err"));
                    outer_cols.push(format!(
                        "CAST(COALESCE(__new_err, CASE WHEN __new_n IS NULL OR isnan(__new_n) OR isinf(__new_n) THEN '#NUM!' WHEN __new_n = 0.0 THEN '0' WHEN __new_n = trunc(__new_n) AND abs(__new_n) < 1e15 THEN CAST(CAST(__new_n AS BIGINT) AS VARCHAR) ELSE CAST(__new_n AS VARCHAR) END) AS VARCHAR) AS {c_new}"
                    ));
                    outer_cols.push(format!(
                        "CAST(CASE WHEN __new_err IS NULL AND __new_n IS NOT NULL AND NOT isnan(__new_n) AND NOT isinf(__new_n) THEN __new_n ELSE NULL END AS DOUBLE) AS {n_new}"
                    ));
                    exec_params = pair_params;
                } else {
                    inner_cols.push(format!(
                        "CAST(COALESCE({}, '') AS VARCHAR) AS {c_new}",
                        compiled.value_sql
                    ));
                    outer_cols.push(c_new.clone());
                    if new_flag.has_num {
                        outer_cols.push(format!(
                            "CAST(CASE WHEN left({c_new}, 2) NOT IN ('00','01','02','03','04','05','06','07','08','09') AND length({c_new}) <= 15 AND TRY_CAST({c_new} AS DOUBLE) IS NOT NULL THEN TRY_CAST({c_new} AS DOUBLE) ELSE ts_parse_num({c_new}) END AS DOUBLE) AS {n_new}"
                        ));
                    }
                    if new_flag.has_date {
                        outer_cols
                            .push(format!("CAST(ts_parse_date({c_new}) AS BIGINT) AS {d_new}"));
                    }
                    exec_params = compiled.params;
                }

                let create_sql = format!(
                    "CREATE TABLE {snap_tbl} AS SELECT {} FROM ({}SELECT {} {}) __expr_src",
                    outer_cols.join(", "),
                    parts.cte,
                    inner_cols.join(", "),
                    parts.from_joins
                );
                conn.execute(&create_sql, duckdb::params_from_iter(exec_params.iter()))?;

                let rows_after = source.row_count;

                // Carry untouched meta table directly (row_ids and col_indices 0..col_count unchanged)
                let mut snapshot_meta_table = None;
                let mut has_display = false;
                let mut has_formulas = false;
                if let Some(src_meta) = source.meta_table.as_deref() {
                    let meta_tbl = format!("stm_{snap_id}");
                    conn.execute_batch(&create_meta_table_sql(&meta_tbl)?)?;
                    let exclude_edits = if let Some(ed) = source.edits_table.as_deref() {
                        format!(
                            "WHERE NOT EXISTS (SELECT 1 FROM {ed} e WHERE e.status = 'active' AND e.row_id = m.row_id AND e.col_idx = m.col_idx)"
                        )
                    } else {
                        String::new()
                    };
                    conn.execute_batch(&format!(
                        "INSERT INTO {meta_tbl} (row_id, col_idx, display_text, formula_text)
                         SELECT m.row_id, m.col_idx, m.display_text, m.formula_text
                         FROM {src_meta} m {exclude_edits};"
                    ))?;
                    let (d_cnt, f_cnt): (i64, i64) = conn.query_row(
                        &format!("SELECT COUNT(display_text), COUNT(formula_text) FROM {meta_tbl}"),
                        [],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?;
                    if d_cnt > 0 || f_cnt > 0 {
                        has_display = d_cnt > 0;
                        has_formulas = f_cnt > 0;
                        snapshot_meta_table = Some(meta_tbl);
                    } else {
                        let _ = conn.execute(&format!("DROP TABLE IF EXISTS {meta_tbl}"), []);
                    }
                }

                Ok(MaterializedSnapshot {
                    snapshot_table: snap_tbl,
                    snapshot_meta_table,
                    headers: next_headers,
                    column_profiles: next_profiles,
                    companion_flags: next_flags,
                    pivot_col_meta: None,
                    has_display,
                    has_formulas,
                    rows_after,
                })
            }

            RecipeStep::Mask { col, strategy } => {
                let col_idx = find_col_idx(&source.headers, col)?;
                let strat_str = match strategy {
                    MaskStrategy::Phone => "phone",
                    MaskStrategy::IdCard => "id_card",
                    MaskStrategy::Name => "name",
                    MaskStrategy::Email => "email",
                    MaskStrategy::All => "all",
                };
                let mut params = Vec::new();
                let mut exprs = Vec::with_capacity(col_count);
                for i in 0..col_count {
                    let raw = parts.eff_raw(source, i);
                    if i == col_idx {
                        params.push(DuckValue::Text(strat_str.to_string()));
                        exprs.push(format!("ts_mask_cell({raw}, ?) AS c_{i}"));
                    } else {
                        exprs.push(format!("{raw} AS c_{i}"));
                    }
                }
                let sql = format!(
                    "CREATE TEMP TABLE {raw_tmp} AS {}SELECT s.__row_id AS __row_id, {} {} ORDER BY s.__row_id ASC;",
                    parts.cte,
                    exprs.join(", "),
                    parts.from_joins
                );
                conn.execute(&sql, duckdb::params_from_iter(params.iter()))?;
                conn.execute_batch(&format!(
                    "CREATE TEMP TABLE {map_tmp} AS SELECT __row_id AS new_row_id, __row_id AS old_row_id FROM {raw_tmp};"
                ))?;
                // Strictly strip display_text and formula_text on the masked column (RL-04 / SDD §7.3 #12)
                let untouched: Vec<(usize, usize)> = (0..col_count)
                    .filter(|&i| i != col_idx)
                    .map(|i| (i, i))
                    .collect();
                finalize_snapshot_from_staging(
                    conn,
                    &raw_tmp,
                    source.headers.clone(),
                    source.meta_table.as_deref(),
                    source.edits_table.as_deref(),
                    Some(&map_tmp),
                    Some(&untouched),
                )
            }

            RecipeStep::DeleteColumns { cols } => {
                if cols.is_empty() {
                    return Err(AppError::invalid_input("请至少选择一列进行删除"));
                }
                let mut drop_set: HashSet<usize> = HashSet::new();
                for name in cols {
                    drop_set.insert(find_col_idx(&source.headers, name)?);
                }
                let keep_indices: Vec<usize> =
                    (0..col_count).filter(|i| !drop_set.contains(i)).collect();
                if keep_indices.is_empty() {
                    return Err(AppError::invalid_input("至少需保留 1 列，不能删除全部列"));
                }
                let exprs: Vec<String> = keep_indices
                    .iter()
                    .enumerate()
                    .map(|(new_i, &old_i)| format!("{} AS c_{new_i}", parts.eff_raw(source, old_i)))
                    .collect();
                conn.execute_batch(&format!(
                    "CREATE TEMP TABLE {raw_tmp} AS {}SELECT s.__row_id AS __row_id, {} {} ORDER BY s.__row_id ASC;",
                    parts.cte,
                    exprs.join(", "),
                    parts.from_joins
                ))?;
                conn.execute_batch(&format!(
                    "CREATE TEMP TABLE {map_tmp} AS SELECT __row_id AS new_row_id, __row_id AS old_row_id FROM {raw_tmp};"
                ))?;
                let next_headers: Vec<String> = keep_indices
                    .iter()
                    .map(|&old_i| source.headers[old_i].clone())
                    .collect();
                let col_map: Vec<(usize, usize)> = keep_indices
                    .iter()
                    .enumerate()
                    .map(|(new_i, &old_i)| (new_i, old_i))
                    .collect();
                finalize_snapshot_from_staging(
                    conn,
                    &raw_tmp,
                    next_headers,
                    source.meta_table.as_deref(),
                    source.edits_table.as_deref(),
                    Some(&map_tmp),
                    Some(&col_map),
                )
            }

            RecipeStep::Pivot { .. } => Err(AppError::invalid_input(
                "内部路由错误：透视步骤应走 pivot 引擎",
            )),
        }
    })();

    let _ = conn.execute(&format!("DROP TABLE IF EXISTS {raw_tmp}"), []);
    let _ = conn.execute(&format!("DROP TABLE IF EXISTS {map_tmp}"), []);
    res
}

pub fn describe_step_label(step: &RecipeStep) -> (&'static str, String) {
    match step {
        RecipeStep::Trim { cols } => {
            let label = match cols {
                Some(c) if !c.is_empty() => format!("去除首尾空格（{}）", c.join("、")),
                _ => "去除首尾空格（全部列）".to_string(),
            };
            ("trim", label)
        }
        RecipeStep::RemoveEmptyRows => ("removeEmptyRows", "清除空白行".to_string()),
        RecipeStep::Dedupe { cols } => {
            let label = match cols {
                Some(c) if !c.is_empty() => format!("按 {} 去重", c.join("、")),
                _ => "全列去重".to_string(),
            };
            ("dedupe", label)
        }
        RecipeStep::NormalizeNumbers { cols } => (
            "normalizeNumbers",
            format!("统一数值格式（{} 列）", cols.len()),
        ),
        RecipeStep::NormalizeDates { cols } => (
            "normalizeDates",
            format!("统一日期格式（{} 列）", cols.len()),
        ),
        RecipeStep::UnifyVariants { col, canonical, .. } => (
            "unifyVariants",
            format!("统一「{col}」拼写为「{canonical}」"),
        ),
        RecipeStep::ReplaceText {
            col, find, replace, ..
        } => ("replaceText", format!("替换「{col}」：{find} → {replace}")),
        RecipeStep::SplitColumn { col, new_cols, .. } => (
            "splitColumn",
            format!("拆分「{col}」为 {} 列", new_cols.len()),
        ),
        RecipeStep::FillMissing { col, strategy, .. } => (
            "fillMissing",
            if *strategy == crate::types::FillMissingStrategy::DropRow {
                format!("删除「{col}」空值行")
            } else {
                format!("填充「{col}」缺失值")
            },
        ),
        RecipeStep::Filter {
            logic, conditions, ..
        } => {
            let logic_str = match logic {
                crate::types::FilterLogic::And => "AND",
                crate::types::FilterLogic::Or => "OR",
            };
            (
                "filter",
                format!("复合筛选（{logic_str} · {} 条条件）", conditions.len()),
            )
        }
        RecipeStep::ComputeExpr { new_col, .. } => {
            ("computeExpr", format!("公式计算列「{new_col}」"))
        }
        RecipeStep::Mask { col, strategy } => {
            let s = match strategy {
                MaskStrategy::Phone => "手机号",
                MaskStrategy::IdCard => "身份证",
                MaskStrategy::Name => "姓名",
                MaskStrategy::Email => "邮箱",
                MaskStrategy::All => "全隐藏",
            };
            ("mask", format!("脱敏「{col}」（{s}）"))
        }
        RecipeStep::DeleteColumns { cols } => {
            ("deleteColumns", format!("删除列（{}）", cols.join("、")))
        }
        RecipeStep::Pivot { config } => (
            "pivot",
            format!(
                "数据透视表（{} × {} 度量）",
                config.row_fields.join("/"),
                config.metrics.len()
            ),
        ),
    }
}

/// Pure helper used by `pivot.rs` to create a PivotColDescriptor map.
pub fn empty_col_meta() -> HashMap<usize, PivotColDescriptor> {
    HashMap::new()
}
