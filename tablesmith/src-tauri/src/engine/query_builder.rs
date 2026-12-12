use std::collections::{HashMap, HashSet};

use duckdb::Connection;
use duckdb::types::Value as DuckValue;

use crate::engine::schema::ResolvedSheet;
use crate::error::{AppError, AppResult};
use crate::ops::numeric_date::{parse_date_cell, parse_numeric_cell};
use crate::types::{
    CellRange, ColumnFilterSpec, ColumnProfile, CopyRangeResult, DistinctValuesResult,
    FilterOperator, PageRow, QueryPageResult, RangeStats, SearchHit, SearchResult, SortDirection,
    SortSpec, ValueMode,
};

const MAX_PAGE_SIZE: u64 = 500;
const MAX_DISTINCT_LIMIT: usize = 2_000;
const MAX_SEARCH_LIMIT: usize = 10_000;
const MAX_STATS_CELLS: u64 = 200_000;
const MAX_COPY_ROWS: u64 = 200_000;
const MAX_COPY_BYTES: usize = 32 * 1024 * 1024;

/// Helper struct representing the generated SQL fragments (CTE, FROM/JOIN, WHERE, ORDER BY)
/// and their positional parameters, shared across pagination, search, and range copy.
pub struct SheetQueryParts {
    pub cte: String,
    pub from_joins: String,
    pub where_clause: String,
    pub order_by: String,
    pub params: Vec<DuckValue>,
}

impl SheetQueryParts {
    pub fn eff_raw(&self, sheet: &ResolvedSheet, col_idx: usize) -> String {
        if sheet.edits_table.is_some() {
            format!("COALESCE(e_{col_idx}.val, s.c_{col_idx})")
        } else {
            format!("s.c_{col_idx}")
        }
    }

    pub fn eff_num(&self, sheet: &ResolvedSheet, col_idx: usize) -> String {
        let has_num = sheet
            .companion_flags
            .get(col_idx)
            .is_some_and(|f| f.has_num);
        if sheet.edits_table.is_some() {
            if has_num {
                format!(
                    "CASE WHEN e_{col_idx}.row_id IS NOT NULL THEN e_{col_idx}.num ELSE s.n_{col_idx} END"
                )
            } else {
                format!(
                    "CASE WHEN e_{col_idx}.row_id IS NOT NULL THEN e_{col_idx}.num ELSE ts_parse_num(s.c_{col_idx}) END"
                )
            }
        } else if has_num {
            format!("s.n_{col_idx}")
        } else {
            format!("ts_parse_num(s.c_{col_idx})")
        }
    }

    pub fn eff_date(&self, sheet: &ResolvedSheet, col_idx: usize) -> String {
        let has_date = sheet
            .companion_flags
            .get(col_idx)
            .is_some_and(|f| f.has_date);
        if sheet.edits_table.is_some() {
            if has_date {
                format!(
                    "CASE WHEN e_{col_idx}.row_id IS NOT NULL THEN e_{col_idx}.dt ELSE s.d_{col_idx} END"
                )
            } else {
                format!(
                    "CASE WHEN e_{col_idx}.row_id IS NOT NULL THEN e_{col_idx}.dt ELSE ts_parse_date(s.c_{col_idx}) END"
                )
            }
        } else if has_date {
            format!("s.d_{col_idx}")
        } else {
            format!("ts_parse_date(s.c_{col_idx})")
        }
    }

    pub fn eff_shown(
        &self,
        sheet: &ResolvedSheet,
        col_idx: usize,
        value_mode: ValueMode,
        joined_meta_cols: &HashSet<usize>,
    ) -> String {
        let raw = self.eff_raw(sheet, col_idx);
        if value_mode == ValueMode::Excel && joined_meta_cols.contains(&col_idx) {
            if sheet.edits_table.is_some() {
                format!(
                    "CASE WHEN e_{col_idx}.row_id IS NOT NULL THEN e_{col_idx}.val ELSE COALESCE(m_{col_idx}.display_text, s.c_{col_idx}) END"
                )
            } else {
                format!("COALESCE(m_{col_idx}.display_text, s.c_{col_idx})")
            }
        } else {
            raw
        }
    }
}

pub fn build_query_parts(
    sheet: &ResolvedSheet,
    sort_model: &[SortSpec],
    filter_model: &[ColumnFilterSpec],
    filter_value_mode: ValueMode,
    extra_edit_cols: &[usize],
    extra_meta_cols: &[usize],
) -> AppResult<SheetQueryParts> {
    let col_count = sheet.headers.len();
    let mut needed_edit_cols: HashSet<usize> = extra_edit_cols.iter().copied().collect();
    let mut needed_meta_cols: HashSet<usize> = HashSet::new();

    if sheet.meta_table.is_some() && sheet.has_display {
        for &c in extra_meta_cols {
            if c < col_count {
                needed_meta_cols.insert(c);
            }
        }
    }

    for s in sort_model {
        if s.col_idx >= col_count {
            return Err(AppError::invalid_input("排序列下标越界"));
        }
        needed_edit_cols.insert(s.col_idx);
    }

    for f in filter_model {
        if f.col_idx >= col_count {
            return Err(AppError::invalid_input("筛选列下标越界"));
        }
        needed_edit_cols.insert(f.col_idx);
        if filter_value_mode == ValueMode::Excel && sheet.meta_table.is_some() && sheet.has_display
        {
            let needs_display = f.selected_values.is_some()
                || matches!(
                    f.op,
                    Some(
                        FilterOperator::Contains
                            | FilterOperator::NotContains
                            | FilterOperator::Eq
                            | FilterOperator::Neq
                    )
                );
            if needs_display && f.kind == ColumnProfile::Text
                || f.selected_values.is_some()
                || matches!(
                    f.op,
                    Some(FilterOperator::Contains | FilterOperator::NotContains)
                )
            {
                needed_meta_cols.insert(f.col_idx);
            }
        }
    }

    let cte = if let Some(ref edit_tbl) = sheet.edits_table {
        if !needed_edit_cols.is_empty() {
            format!(
                "WITH active_edits AS (SELECT row_id, col_idx, arg_max(new_value, edit_id) AS val, arg_max(new_num, edit_id) AS num, arg_max(new_date, edit_id) AS dt FROM {edit_tbl} WHERE status = 'active' GROUP BY row_id, col_idx) "
            )
        } else {
            String::new()
        }
    } else {
        String::new()
    };

    let mut from_joins = format!("FROM {} s", sheet.physical_table);
    if sheet.edits_table.is_some() {
        let mut sorted_e: Vec<usize> = needed_edit_cols.into_iter().collect();
        sorted_e.sort_unstable();
        for c in sorted_e {
            from_joins.push_str(&format!(
                " LEFT JOIN active_edits e_{c} ON e_{c}.row_id = s.__row_id AND e_{c}.col_idx = {c}"
            ));
        }
    }
    if let Some(ref meta_tbl) = sheet.meta_table {
        let mut sorted_m: Vec<usize> = needed_meta_cols.iter().copied().collect();
        sorted_m.sort_unstable();
        for c in sorted_m {
            from_joins.push_str(&format!(
                " LEFT JOIN {meta_tbl} m_{c} ON m_{c}.row_id = s.__row_id AND m_{c}.col_idx = {c}"
            ));
        }
    }

    let mut parts = SheetQueryParts {
        cte,
        from_joins,
        where_clause: String::new(),
        order_by: String::new(),
        params: Vec::new(),
    };

    // Build WHERE predicates
    let mut predicates: Vec<String> = Vec::new();
    for f in filter_model {
        let c = f.col_idx;
        let raw_expr = parts.eff_raw(sheet, c);
        let shown_expr = parts.eff_shown(sheet, c, filter_value_mode, &needed_meta_cols);
        let num_expr = parts.eff_num(sheet, c);
        let date_expr = parts.eff_date(sheet, c);

        // Selected values multi-select filter
        if let Some(ref selected) = f.selected_values {
            if selected.is_empty() {
                predicates.push("FALSE".to_string());
                continue;
            }
            let placeholders = vec!["?"; selected.len()].join(", ");
            predicates.push(format!("{shown_expr} IN ({placeholders})"));
            for v in selected {
                parts.params.push(DuckValue::Text(v.clone()));
            }
        }

        if let Some(op) = f.op {
            let val = f.value.as_deref().unwrap_or("");
            match op {
                FilterOperator::IsEmpty => {
                    predicates.push(format!("ts_trim_ws({raw_expr}) = ''"));
                }
                FilterOperator::NotEmpty => {
                    predicates.push(format!("ts_trim_ws({raw_expr}) != ''"));
                }
                FilterOperator::Contains => {
                    predicates.push(format!("contains(lower({shown_expr}), lower(?))"));
                    parts.params.push(DuckValue::Text(val.to_string()));
                }
                FilterOperator::NotContains => {
                    predicates.push(format!("NOT contains(lower({shown_expr}), lower(?))"));
                    parts.params.push(DuckValue::Text(val.to_string()));
                }
                FilterOperator::Eq => {
                    if f.kind == ColumnProfile::Number {
                        if let Some(n) = parse_numeric_cell(val) {
                            predicates.push(format!("({num_expr} = ?)"));
                            parts.params.push(DuckValue::Double(n));
                        } else {
                            predicates.push(format!(
                                "lower(ts_trim_ws({shown_expr})) = lower(ts_trim_ws(?))"
                            ));
                            parts.params.push(DuckValue::Text(val.to_string()));
                        }
                    } else if f.kind == ColumnProfile::Date {
                        if let Some(ms) = parse_date_cell(val) {
                            predicates.push(format!("({date_expr} = ?)"));
                            parts.params.push(DuckValue::BigInt(ms));
                        } else {
                            predicates.push(format!(
                                "lower(ts_trim_ws({shown_expr})) = lower(ts_trim_ws(?))"
                            ));
                            parts.params.push(DuckValue::Text(val.to_string()));
                        }
                    } else {
                        predicates.push(format!(
                            "lower(ts_trim_ws({shown_expr})) = lower(ts_trim_ws(?))"
                        ));
                        parts.params.push(DuckValue::Text(val.to_string()));
                    }
                }
                FilterOperator::Neq => {
                    if f.kind == ColumnProfile::Number {
                        if let Some(n) = parse_numeric_cell(val) {
                            predicates.push(format!("({num_expr} IS NULL OR {num_expr} != ?)"));
                            parts.params.push(DuckValue::Double(n));
                        } else {
                            predicates.push(format!(
                                "lower(ts_trim_ws({shown_expr})) != lower(ts_trim_ws(?))"
                            ));
                            parts.params.push(DuckValue::Text(val.to_string()));
                        }
                    } else if f.kind == ColumnProfile::Date {
                        if let Some(ms) = parse_date_cell(val) {
                            predicates.push(format!("({date_expr} IS NULL OR {date_expr} != ?)"));
                            parts.params.push(DuckValue::BigInt(ms));
                        } else {
                            predicates.push(format!(
                                "lower(ts_trim_ws({shown_expr})) != lower(ts_trim_ws(?))"
                            ));
                            parts.params.push(DuckValue::Text(val.to_string()));
                        }
                    } else {
                        predicates.push(format!(
                            "lower(ts_trim_ws({shown_expr})) != lower(ts_trim_ws(?))"
                        ));
                        parts.params.push(DuckValue::Text(val.to_string()));
                    }
                }
                FilterOperator::Gt
                | FilterOperator::Lt
                | FilterOperator::Gte
                | FilterOperator::Lte => {
                    let cmp = match op {
                        FilterOperator::Gt => ">",
                        FilterOperator::Lt => "<",
                        FilterOperator::Gte => ">=",
                        FilterOperator::Lte => "<=",
                        _ => "=",
                    };
                    if let Some(n) = parse_numeric_cell(val) {
                        predicates.push(format!("({num_expr} IS NOT NULL AND {num_expr} {cmp} ?)"));
                        parts.params.push(DuckValue::Double(n));
                    } else if let Some(ms) = parse_date_cell(val) {
                        predicates
                            .push(format!("({date_expr} IS NOT NULL AND {date_expr} {cmp} ?)"));
                        parts.params.push(DuckValue::BigInt(ms));
                    } else {
                        predicates.push("FALSE".to_string());
                    }
                }
            }
        }
    }

    if !predicates.is_empty() {
        parts.where_clause = format!(" WHERE {}", predicates.join(" AND "));
    }

    // Build ORDER BY (pivot total row always pinned at bottom; empty strings ALWAYS last)
    let mut order_terms: Vec<String> = Vec::new();
    if sheet.has_total_row_col {
        order_terms.push("s.__is_total_row ASC".to_string());
    }
    for spec in sort_model {
        let dir = match spec.direction {
            SortDirection::Asc => "ASC",
            SortDirection::Desc => "DESC",
        };
        let raw_expr = parts.eff_raw(sheet, spec.col_idx);
        order_terms.push(format!("CASE WHEN {raw_expr} = '' THEN 1 ELSE 0 END ASC"));
        let profile = sheet
            .column_profiles
            .get(spec.col_idx)
            .copied()
            .unwrap_or(ColumnProfile::Text);
        match profile {
            ColumnProfile::Number => {
                let num_expr = parts.eff_num(sheet, spec.col_idx);
                order_terms.push(format!("{num_expr} {dir} NULLS LAST"));
                order_terms.push(format!("{raw_expr} {dir}"));
            }
            ColumnProfile::Date => {
                let date_expr = parts.eff_date(sheet, spec.col_idx);
                order_terms.push(format!("{date_expr} {dir} NULLS LAST"));
                order_terms.push(format!("{raw_expr} {dir}"));
            }
            ColumnProfile::Text => {
                order_terms.push(format!("{raw_expr} {dir}"));
            }
        }
    }
    order_terms.push("s.__row_id ASC".to_string());
    parts.order_by = format!(" ORDER BY {}", order_terms.join(", "));

    Ok(parts)
}

/// Query a virtual page (`end_row - start_row <= 500`) with transparent overlay of active cell edits
/// and sparse display/formula point lookup.
pub fn query_page(
    conn: &Connection,
    sheet: &ResolvedSheet,
    start_row: u64,
    end_row: u64,
    sort_model: &[SortSpec],
    filter_model: &[ColumnFilterSpec],
    value_mode: ValueMode,
) -> AppResult<QueryPageResult> {
    if end_row < start_row {
        return Err(AppError::invalid_input("分页范围无效（endRow < startRow）"));
    }
    let page_len = end_row.saturating_sub(start_row);
    if page_len > MAX_PAGE_SIZE {
        return Err(AppError::invalid_input(format!(
            "单页请求行数（{page_len}）超过 {MAX_PAGE_SIZE} 行上限"
        )));
    }

    let col_count = sheet.headers.len();
    let all_cols: Vec<usize> = (0..col_count).collect();
    let parts = build_query_parts(
        sheet,
        sort_model,
        filter_model,
        value_mode,
        if sheet.edits_table.is_some() {
            &all_cols
        } else {
            &[]
        },
        &[],
    )?;

    let filtered_rows: u64 = if filter_model.is_empty() {
        sheet.row_count
    } else {
        let cnt_sql = format!(
            "{}SELECT COUNT(*) {}{}",
            parts.cte, parts.from_joins, parts.where_clause
        );
        let cnt: i64 = conn.query_row(
            &cnt_sql,
            duckdb::params_from_iter(parts.params.iter()),
            |r| r.get(0),
        )?;
        cnt.max(0) as u64
    };

    if page_len == 0 || start_row >= filtered_rows {
        return Ok(QueryPageResult {
            rows: Vec::new(),
            total_rows: sheet.row_count,
            filtered_rows,
        });
    }

    let mut select_items = Vec::with_capacity(col_count + 2);
    select_items.push("s.__row_id".to_string());
    if sheet.has_total_row_col {
        select_items.push("s.__is_total_row".to_string());
    } else {
        select_items.push("FALSE".to_string());
    }
    for c in 0..col_count {
        select_items.push(parts.eff_raw(sheet, c));
    }

    let (sql, page_params) =
        if sort_model.is_empty() && filter_model.is_empty() && !sheet.has_total_row_col {
            // Contiguous __row_id fast path: DuckDB min/max zonemaps jump directly to the requested
            // 200-row slice without scanning `start_row` preceding rows (keeps 1M scroll < 5ms).
            let mut params = parts.params.clone();
            params.push(DuckValue::BigInt(start_row as i64));
            params.push(DuckValue::BigInt((start_row + page_len) as i64));
            let q = format!(
                "{}SELECT {} {} WHERE s.__row_id >= ? AND s.__row_id < ? ORDER BY s.__row_id ASC",
                parts.cte,
                select_items.join(", "),
                parts.from_joins
            );
            (q, params)
        } else {
            let mut params = parts.params.clone();
            params.push(DuckValue::BigInt(page_len as i64));
            params.push(DuckValue::BigInt(start_row as i64));
            let q = format!(
                "{}SELECT {} {}{}{} LIMIT ? OFFSET ?",
                parts.cte,
                select_items.join(", "),
                parts.from_joins,
                parts.where_clause,
                parts.order_by
            );
            (q, params)
        };

    let mut stmt = conn.prepare(&sql)?;
    let mut rows_cursor = stmt.query(duckdb::params_from_iter(page_params.iter()))?;
    let mut page_rows: Vec<PageRow> = Vec::with_capacity(page_len as usize);
    let mut row_ids: Vec<i64> = Vec::with_capacity(page_len as usize);

    while let Some(row) = rows_cursor.next()? {
        let row_id: i64 = row.get(0)?;
        let is_total: bool = row.get(1).unwrap_or(false);
        let mut cells = Vec::with_capacity(col_count);
        for c in 0..col_count {
            cells.push(row.get::<_, String>(c + 2).unwrap_or_default());
        }
        row_ids.push(row_id);
        page_rows.push(PageRow {
            row_id,
            is_total_row: if sheet.has_total_row_col {
                Some(is_total)
            } else {
                None
            },
            cells,
            display: None,
            formulas: None,
            edited: None,
        });
    }

    if row_ids.is_empty() {
        return Ok(QueryPageResult {
            rows: page_rows,
            total_rows: sheet.row_count,
            filtered_rows,
        });
    }

    let row_pos: HashMap<i64, usize> = row_ids
        .iter()
        .enumerate()
        .map(|(idx, &rid)| (rid, idx))
        .collect();
    let id_list = row_ids
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ");

    // Fetch original values for edited cells on this page
    let mut edited_coords: HashSet<(i64, usize)> = HashSet::new();
    if let Some(ref edit_tbl) = sheet.edits_table {
        let edit_sql = format!(
            "SELECT e.row_id, e.col_idx, s_orig.orig_val FROM (SELECT DISTINCT row_id, col_idx FROM {edit_tbl} WHERE status = 'active' AND row_id IN ({id_list})) e JOIN (SELECT row_id, col_idx, arg_min(old_value, edit_id) AS orig_val FROM {edit_tbl} WHERE status = 'active' AND row_id IN ({id_list}) GROUP BY row_id, col_idx) s_orig ON e.row_id = s_orig.row_id AND e.col_idx = s_orig.col_idx"
        );
        let mut estmt = conn.prepare(&edit_sql)?;
        let mut erows = estmt.query([])?;
        while let Some(r) = erows.next()? {
            let rid: i64 = r.get(0)?;
            let cidx: i32 = r.get(1)?;
            let orig: String = r.get(2)?;
            if let Some(&pos) = row_pos.get(&rid) {
                let c = cidx as usize;
                edited_coords.insert((rid, c));
                page_rows[pos]
                    .edited
                    .get_or_insert_with(HashMap::new)
                    .insert(c, orig);
            }
        }
    }

    // Fetch sparse display & formula entries for this page's row_ids, omitting cells with active edits
    if let Some(ref meta_tbl) = sheet.meta_table {
        let meta_sql = format!(
            "SELECT row_id, col_idx, display_text, formula_text FROM {meta_tbl} WHERE row_id IN ({id_list})"
        );
        let mut mstmt = conn.prepare(&meta_sql)?;
        let mut mrows = mstmt.query([])?;
        while let Some(r) = mrows.next()? {
            let rid: i64 = r.get(0)?;
            let cidx: i32 = r.get(1)?;
            let c = cidx as usize;
            if edited_coords.contains(&(rid, c)) {
                continue;
            }
            let disp: Option<String> = r.get(2)?;
            let form: Option<String> = r.get(3)?;
            if let Some(&pos) = row_pos.get(&rid) {
                if let Some(d) = disp {
                    page_rows[pos]
                        .display
                        .get_or_insert_with(HashMap::new)
                        .insert(c, d);
                }
                if let Some(f) = form {
                    page_rows[pos]
                        .formulas
                        .get_or_insert_with(HashMap::new)
                        .insert(c, f);
                }
            }
        }
    }

    Ok(QueryPageResult {
        rows: page_rows,
        total_rows: sheet.row_count,
        filtered_rows,
    })
}

/// Query distinct values for column header filter popup or pivot slicer search.
pub fn query_distinct_values(
    conn: &Connection,
    sheet: &ResolvedSheet,
    col_idx: usize,
    search: Option<&str>,
    limit: usize,
    value_mode: ValueMode,
) -> AppResult<DistinctValuesResult> {
    if col_idx >= sheet.headers.len() {
        return Err(AppError::invalid_input("列下标越界"));
    }
    let eff_limit = limit.clamp(1, MAX_DISTINCT_LIMIT);
    let extra_meta = if value_mode == ValueMode::Excel && sheet.has_display {
        vec![col_idx]
    } else {
        vec![]
    };
    let parts = build_query_parts(sheet, &[], &[], value_mode, &[col_idx], &extra_meta)?;
    let meta_set: HashSet<usize> = extra_meta.into_iter().collect();
    let expr = parts.eff_shown(sheet, col_idx, value_mode, &meta_set);

    let mut params = Vec::new();
    let search_where = if let Some(q) = search.filter(|s| !s.is_empty()) {
        params.push(DuckValue::Text(q.to_string()));
        format!(" WHERE contains(lower({expr}), lower(?))")
    } else {
        String::new()
    };

    let count_sql = format!(
        "{}SELECT COUNT(DISTINCT {expr}) {}{}",
        parts.cte, parts.from_joins, search_where
    );
    let total_distinct: i64 =
        conn.query_row(&count_sql, duckdb::params_from_iter(params.iter()), |r| {
            r.get(0)
        })?;
    let total_distinct = total_distinct.max(0) as u64;

    let mut list_params = params;
    list_params.push(DuckValue::BigInt(eff_limit as i64));

    let list_sql = format!(
        "{}SELECT DISTINCT {expr} AS v {}{} ORDER BY CASE WHEN v = '' THEN 1 ELSE 0 END ASC, v ASC LIMIT ?",
        parts.cte, parts.from_joins, search_where
    );
    let mut stmt = conn.prepare(&list_sql)?;
    let mut rows = stmt.query(duckdb::params_from_iter(list_params.iter()))?;
    let mut values = Vec::new();
    while let Some(row) = rows.next()? {
        values.push(row.get::<_, String>(0).unwrap_or_default());
    }

    Ok(DistinctValuesResult {
        truncated: total_distinct > values.len() as u64,
        total_distinct,
        values,
    })
}

/// Search across the current filtered & sorted table view, respecting `filter_value_mode`
/// for the active column filters and `search_value_mode` for matching.
#[allow(clippy::too_many_arguments)]
pub fn search_in_sheet(
    conn: &Connection,
    sheet: &ResolvedSheet,
    query: &str,
    col_idx: Option<usize>,
    case_sensitive: bool,
    exact: bool,
    sort_model: &[SortSpec],
    filter_model: &[ColumnFilterSpec],
    filter_value_mode: ValueMode,
    search_value_mode: ValueMode,
    limit: usize,
) -> AppResult<SearchResult> {
    if query.is_empty() {
        return Ok(SearchResult {
            total_matches: 0,
            hits: Vec::new(),
        });
    }
    let col_count = sheet.headers.len();
    let target_cols: Vec<usize> = match col_idx {
        Some(c) => {
            if c >= col_count {
                return Err(AppError::invalid_input("搜索指定列下标越界"));
            }
            vec![c]
        }
        None => (0..col_count).collect(),
    };
    let eff_limit = limit.clamp(1, MAX_SEARCH_LIMIT);

    let extra_meta: Vec<usize> =
        if search_value_mode == ValueMode::Excel && sheet.has_display && sheet.meta_table.is_some()
        {
            target_cols.clone()
        } else {
            Vec::new()
        };
    let parts = build_query_parts(
        sheet,
        sort_model,
        filter_model,
        filter_value_mode,
        if sheet.edits_table.is_some() {
            &target_cols
        } else {
            &[]
        },
        &extra_meta,
    )?;
    let meta_set: HashSet<usize> = extra_meta.into_iter().collect();

    let mut select_cols = Vec::with_capacity(target_cols.len() + 2);
    select_cols.push(format!(
        "ROW_NUMBER() OVER ({}) - 1 AS __view_idx",
        parts.order_by.trim()
    ));
    select_cols.push("s.__row_id".to_string());
    for &c in &target_cols {
        select_cols.push(parts.eff_shown(sheet, c, search_value_mode, &meta_set));
    }

    // Build pre-filter OR predicate so DuckDB vectorized engine skips non-matching rows in C++!
    let mut match_preds = Vec::with_capacity(target_cols.len());
    let mut match_params = parts.params.clone();
    for &c in &target_cols {
        let expr = parts.eff_shown(sheet, c, search_value_mode, &meta_set);
        let p = match (case_sensitive, exact) {
            (true, true) => format!("({expr} = ?)"),
            (false, true) => format!("(lower({expr}) = lower(?))"),
            (true, false) => format!("contains({expr}, ?)"),
            (false, false) => format!("contains(lower({expr}), lower(?))"),
        };
        match_preds.push(p);
        match_params.push(DuckValue::Text(query.to_string()));
    }

    // Compute view_row_idx in a subquery over the filtered+sorted rows, then filter hits outside!
    let base_subquery = format!(
        "SELECT ROW_NUMBER() OVER ({}) - 1 AS __view_idx, s.__row_id, {} {}{}",
        parts.order_by.trim(),
        target_cols
            .iter()
            .enumerate()
            .map(|(i, &c)| format!(
                "{} AS __sc_{i}",
                parts.eff_shown(sheet, c, search_value_mode, &meta_set)
            ))
            .collect::<Vec<_>>()
            .join(", "),
        parts.from_joins,
        parts.where_clause
    );

    let outer_preds: Vec<String> = (0..target_cols.len())
        .map(|i| match (case_sensitive, exact) {
            (true, true) => format!("(__sc_{i} = ?)"),
            (false, true) => format!("(lower(__sc_{i}) = lower(?))"),
            (true, false) => format!("contains(__sc_{i}, ?)"),
            (false, false) => format!("contains(lower(__sc_{i}), lower(?))"),
        })
        .collect();

    let sql = format!(
        "{}SELECT __view_idx, __row_id, {} FROM ({base_subquery}) sub WHERE {} ORDER BY __view_idx ASC",
        parts.cte,
        (0..target_cols.len())
            .map(|i| format!("__sc_{i}"))
            .collect::<Vec<_>>()
            .join(", "),
        outer_preds.join(" OR ")
    );

    let mut stmt = conn.prepare(&sql)?;
    let mut cursor = stmt.query(duckdb::params_from_iter(match_params.iter()))?;
    let query_lower = if case_sensitive {
        String::new()
    } else {
        query.to_lowercase()
    };

    let mut total_matches: u64 = 0;
    let mut hits: Vec<SearchHit> = Vec::new();
    while let Some(row) = cursor.next()? {
        let view_idx: i64 = row.get(0)?;
        let row_id: i64 = row.get(1)?;
        for (i, &c) in target_cols.iter().enumerate() {
            let val = row.get::<_, String>(i + 2).unwrap_or_default();
            let matched = match (case_sensitive, exact) {
                (true, true) => val == query,
                (false, true) => val.to_lowercase() == query_lower,
                (true, false) => val.contains(query),
                (false, false) => val.to_lowercase().contains(&query_lower),
            };
            if matched {
                total_matches += 1;
                if hits.len() < eff_limit {
                    hits.push(SearchHit {
                        row_index: view_idx.max(0) as u64,
                        row_id,
                        col_idx: c,
                    });
                }
            }
        }
    }

    Ok(SearchResult {
        total_matches,
        hits,
    })
}

/// Format one cell for Excel-compatible TSV clipboard copy (SRS §5.2.5):
/// wrap in `"..."` with `""` escaping when value contains `\t`, `\n`, `\r`, or `"`.
pub fn format_tsv_cell(val: &str) -> String {
    if val.contains(['\t', '\n', '\r', '"']) {
        format!("\"{}\"", val.replace('"', "\"\""))
    } else {
        val.to_string()
    }
}

/// Compute Kahan-compensated selection statistics and optionally build Excel-compliant TSV text.
#[allow(clippy::too_many_arguments)]
pub fn copy_range(
    conn: &Connection,
    sheet: &ResolvedSheet,
    range: &CellRange,
    col_indices: &[usize],
    sort_model: &[SortSpec],
    filter_model: &[ColumnFilterSpec],
    value_mode: ValueMode,
    include_headers: bool,
    stats_only: bool,
) -> AppResult<CopyRangeResult> {
    let col_count = sheet.headers.len();
    let r_start = range.r1.min(range.r2);
    let r_end = range.r1.max(range.r2);
    let ordered_cols: Vec<usize> = if col_indices.is_empty() {
        (0..col_count).collect()
    } else {
        for &c in col_indices {
            if c >= col_count {
                return Err(AppError::invalid_input("选区列下标越界"));
            }
        }
        col_indices.to_vec()
    };
    let selected_cols: Vec<usize> = if ordered_cols.is_empty() {
        Vec::new()
    } else {
        let max_ci = ordered_cols.len() - 1;
        let c_start = range.c1.min(range.c2).min(max_ci);
        let c_end = range.c1.max(range.c2).min(max_ci);
        ordered_cols[c_start..=c_end].to_vec()
    };

    if selected_cols.is_empty() {
        return Ok(CopyRangeResult {
            tsv: if stats_only {
                None
            } else {
                Some(String::new())
            },
            stats_truncated: false,
            stats: RangeStats {
                count: 0,
                numeric_count: 0,
                sum: 0.0,
                avg: 0.0,
            },
        });
    }

    let row_span = r_end.saturating_sub(r_start).saturating_add(1);
    let total_cells = row_span.saturating_mul(selected_cols.len() as u64);

    if !stats_only && row_span > MAX_COPY_ROWS {
        return Err(AppError::invalid_input(format!(
            "单次复制选区超过 {MAX_COPY_ROWS} 行上限，请使用「格式转换」导出完整数据"
        )));
    }

    let stats_truncated = total_cells > MAX_STATS_CELLS;
    if stats_only && stats_truncated {
        return Ok(CopyRangeResult {
            tsv: None,
            stats_truncated: true,
            stats: RangeStats {
                count: 0,
                numeric_count: 0,
                sum: 0.0,
                avg: 0.0,
            },
        });
    }

    let extra_meta =
        if value_mode == ValueMode::Excel && sheet.has_display && sheet.meta_table.is_some() {
            selected_cols.clone()
        } else {
            Vec::new()
        };
    let parts = build_query_parts(
        sheet,
        sort_model,
        filter_model,
        value_mode,
        if sheet.edits_table.is_some() {
            &selected_cols
        } else {
            &[]
        },
        &extra_meta,
    )?;
    let meta_set: HashSet<usize> = extra_meta.into_iter().collect();

    // Select both raw (for accurate numeric stats) and shown (for TSV text)
    let mut select_items = Vec::with_capacity(selected_cols.len() * 2);
    for &c in &selected_cols {
        select_items.push(parts.eff_raw(sheet, c));
        if !stats_only && value_mode == ValueMode::Excel && meta_set.contains(&c) {
            select_items.push(parts.eff_shown(sheet, c, value_mode, &meta_set));
        }
    }

    let limit_rows = if stats_only {
        (MAX_STATS_CELLS / selected_cols.len().max(1) as u64).min(row_span)
    } else {
        row_span
    };

    let mut params = parts.params.clone();
    params.push(DuckValue::BigInt(limit_rows as i64));
    params.push(DuckValue::BigInt(r_start as i64));

    let sql = format!(
        "{}SELECT {} {}{}{} LIMIT ? OFFSET ?",
        parts.cte,
        select_items.join(", "),
        parts.from_joins,
        parts.where_clause,
        parts.order_by
    );

    let mut stmt = conn.prepare(&sql)?;
    let mut cursor = stmt.query(duckdb::params_from_iter(params.iter()))?;

    let mut non_empty_count: u64 = 0;
    let mut numeric_count: u64 = 0;
    // Kahan compensated summation for high-precision selection totals
    let mut kahan_sum: f64 = 0.0;
    let mut kahan_comp: f64 = 0.0;

    let mut tsv_buf = if stats_only {
        String::new()
    } else {
        let mut s = String::new();
        if include_headers {
            let hdr_line: Vec<String> = selected_cols
                .iter()
                .map(|&c| format_tsv_cell(&sheet.headers[c]))
                .collect();
            s.push_str(&hdr_line.join("\t"));
            s.push_str("\r\n");
        }
        s
    };

    let mut row_written = 0usize;
    let mut cells_scanned: u64 = 0;
    while let Some(row) = cursor.next()? {
        if !stats_only && row_written > 0 {
            tsv_buf.push_str("\r\n");
        }
        let mut idx = 0usize;
        for (pos, &c) in selected_cols.iter().enumerate() {
            let raw = row.get::<_, String>(idx).unwrap_or_default();
            idx += 1;
            let shown = if !stats_only && value_mode == ValueMode::Excel && meta_set.contains(&c) {
                let v = row.get::<_, String>(idx).unwrap_or_default();
                idx += 1;
                v
            } else {
                raw.clone()
            };

            if cells_scanned < MAX_STATS_CELLS {
                if !raw.is_empty() {
                    non_empty_count += 1;
                    if let Some(n) = parse_numeric_cell(&raw) {
                        numeric_count += 1;
                        let y = n - kahan_comp;
                        let t = kahan_sum + y;
                        kahan_comp = (t - kahan_sum) - y;
                        kahan_sum = t;
                    }
                }
                cells_scanned += 1;
            }

            if !stats_only {
                if pos > 0 {
                    tsv_buf.push('\t');
                }
                tsv_buf.push_str(&format_tsv_cell(&shown));
                if tsv_buf.len() > MAX_COPY_BYTES {
                    return Err(AppError::invalid_input(
                        "复制内容超过 32 MB 剪贴板安全上限，请使用「格式转换」流式导出文件",
                    ));
                }
            }
        }
        row_written += 1;
    }

    let avg = if numeric_count > 0 {
        kahan_sum / numeric_count as f64
    } else {
        0.0
    };

    Ok(CopyRangeResult {
        tsv: if stats_only { None } else { Some(tsv_buf) },
        stats_truncated,
        stats: RangeStats {
            count: non_empty_count,
            numeric_count,
            sum: if numeric_count > 0 { kahan_sum } else { 0.0 },
            avg,
        },
    })
}
