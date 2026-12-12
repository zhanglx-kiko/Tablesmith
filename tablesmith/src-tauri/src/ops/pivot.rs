use std::collections::{BTreeMap, HashMap};

use duckdb::Connection;
use duckdb::types::Value as DuckValue;

use crate::engine::ingest::profile_columns;
use crate::engine::query_builder::build_query_parts;
use crate::engine::schema::{
    MAX_COLUMNS, ResolvedSheet, create_data_table_sql, create_meta_table_sql,
};
use crate::error::{AppError, AppResult};
use crate::ops::clean_mask::MaterializedSnapshot;
use crate::ops::numeric_date::{format_f64_raw, parse_numeric_cell};
use crate::security::new_hex_id;
use crate::types::{
    ColumnProfile, CompanionFlags, DrillColTarget, DrillRowTarget, PivotAggType,
    PivotColDescriptor, PivotColRole, PivotConfig, PivotMetric, PivotPreFilter, PivotSortKind,
    PivotValueMode, SheetMeta, ValueMode,
};

const MAX_COL_BUCKETS: usize = 200;
const MAX_PIVOT_METRICS: usize = 8;

fn find_col(headers: &[String], name: &str) -> AppResult<usize> {
    headers
        .iter()
        .position(|h| h == name)
        .ok_or_else(|| AppError::missing_column(format!("透视表缺少所需列「{name}」")))
}

fn agg_prefix(agg: PivotAggType) -> &'static str {
    match agg {
        PivotAggType::Sum => "求和项",
        PivotAggType::Avg => "平均值项",
        PivotAggType::Count => "计数项",
        PivotAggType::Distinct => "去重计数项",
        PivotAggType::Max => "最大值项",
        PivotAggType::Min => "最小值项",
    }
}

fn agg_sql_expr(agg: PivotAggType, eff_raw: &str, eff_num: &str) -> String {
    match agg {
        PivotAggType::Sum => format!("FSUM({eff_num})"),
        PivotAggType::Avg => format!("AVG({eff_num})"),
        PivotAggType::Count => {
            format!("CAST(COUNT(CASE WHEN {eff_raw} <> '' THEN 1 END) AS DOUBLE)")
        }
        PivotAggType::Distinct => {
            format!("CAST(COUNT(DISTINCT CASE WHEN {eff_raw} <> '' THEN {eff_raw} END) AS DOUBLE)")
        }
        PivotAggType::Max => format!("MAX({eff_num})"),
        PivotAggType::Min => format!("MIN({eff_num})"),
    }
}

fn build_prefilter_where(
    source: &ResolvedSheet,
    parts: &crate::engine::query_builder::SheetQueryParts,
    pre_filters: Option<&[PivotPreFilter]>,
    params: &mut Vec<DuckValue>,
) -> AppResult<String> {
    let Some(pfs) = pre_filters else {
        return Ok(String::new());
    };
    let mut clauses = Vec::new();
    for pf in pfs {
        if pf.selected_values.is_empty() {
            continue;
        }
        let c_idx = find_col(&source.headers, &pf.col)?;
        let raw = parts.eff_raw(source, c_idx);
        let ph = vec!["?"; pf.selected_values.len()].join(", ");
        for v in &pf.selected_values {
            params.push(DuckValue::Text(v.clone()));
        }
        clauses.push(format!("{raw} IN ({ph})"));
    }
    if clauses.is_empty() {
        Ok(String::new())
    } else {
        Ok(format!(" AND ({})", clauses.join(" AND ")))
    }
}

/// Materialize a multi-metric pivot table using DuckDB `GROUPING SETS` + Kahan `FSUM`,
/// storing `__is_total_row BOOLEAN` and `PivotColDescriptor` metadata for zero-ambiguity drill-down.
pub fn execute_pivot_step(
    conn: &Connection,
    source: &ResolvedSheet,
    config: &PivotConfig,
) -> AppResult<MaterializedSnapshot> {
    if config.row_fields.is_empty() || config.row_fields.len() > 3 {
        return Err(AppError::invalid_input("透视表行维度数量必须为 1 ~ 3 列"));
    }
    if config.metrics.is_empty() || config.metrics.len() > MAX_PIVOT_METRICS {
        return Err(AppError::invalid_input(format!(
            "透视表度量数量必须为 1 ~ {MAX_PIVOT_METRICS} 个"
        )));
    }

    let row_indices: Vec<usize> = config
        .row_fields
        .iter()
        .map(|f| find_col(&source.headers, f))
        .collect::<AppResult<Vec<_>>>()?;

    let col_dim_idx = match config.col_field.as_deref().filter(|s| !s.is_empty()) {
        Some(cf) => Some(find_col(&source.headers, cf)?),
        None => None,
    };

    let metric_col_indices: Vec<usize> = config
        .metrics
        .iter()
        .map(|m| find_col(&source.headers, &m.value_field))
        .collect::<AppResult<Vec<_>>>()?;

    let mut needed_cols: Vec<usize> = Vec::new();
    needed_cols.extend(&row_indices);
    if let Some(ci) = col_dim_idx {
        needed_cols.push(ci);
    }
    needed_cols.extend(&metric_col_indices);
    if let Some(ref pfs) = config.pre_filters {
        for pf in pfs {
            needed_cols.push(find_col(&source.headers, &pf.col)?);
        }
    }

    let parts = build_query_parts(source, &[], &[], ValueMode::Raw, &needed_cols, &[])?;
    let mut filter_params: Vec<DuckValue> = Vec::new();
    let extra_where = build_prefilter_where(
        source,
        &parts,
        config.pre_filters.as_deref(),
        &mut filter_params,
    )?;

    // 1. Discover distinct column-dimension buckets (capped at 200)
    let col_buckets: Vec<String> = if let Some(ci) = col_dim_idx {
        let col_raw = parts.eff_raw(source, ci);
        let sql = format!(
            "{}SELECT DISTINCT {col_raw} AS cv {} WHERE 1=1 {extra_where} ORDER BY CASE WHEN {col_raw} = '' THEN 1 ELSE 0 END ASC, {col_raw} ASC LIMIT {}",
            parts.cte,
            parts.from_joins,
            MAX_COL_BUCKETS + 1
        );
        let mut stmt = conn.prepare(&sql)?;
        let vals: Vec<String> = stmt
            .query_map(duckdb::params_from_iter(filter_params.iter()), |r| {
                let v: Option<String> = r.get(0)?;
                Ok(v.unwrap_or_default())
            })?
            .filter_map(Result::ok)
            .collect();
        if vals.len() > MAX_COL_BUCKETS {
            return Err(AppError::invalid_input(format!(
                "列交叉字段「{}」唯一值超过 {MAX_COL_BUCKETS} 个上限，请先筛选或改作行维度",
                config.col_field.as_deref().unwrap_or("")
            )));
        }
        vals
    } else {
        Vec::new()
    };

    // 2. Single-pass GROUPING SETS query over raw detail rows (never double-aggregates subtotals!)
    let r_count = row_indices.len();
    let m_count = config.metrics.len();

    let row_dim_defs: Vec<String> = row_indices
        .iter()
        .enumerate()
        .map(|(i, &ci)| format!("{} AS __r{i}", parts.eff_raw(source, ci)))
        .collect();
    let row_dim_names: Vec<String> = (0..r_count).map(|i| format!("__r{i}")).collect();

    let agg_selects: Vec<String> = config
        .metrics
        .iter()
        .enumerate()
        .map(|(mi, m)| {
            let ci = metric_col_indices[mi];
            let expr = agg_sql_expr(
                m.agg_type,
                &parts.eff_raw(source, ci),
                &parts.eff_num(source, ci),
            );
            format!("{expr} AS __m{mi}")
        })
        .collect();

    let (select_sql, grouping_sets_sql) = if let Some(ci) = col_dim_idx {
        let col_raw = parts.eff_raw(source, ci);
        let r_list = row_dim_names.join(", ");
        let sel = format!(
            "GROUPING(__r0) AS __g_row, GROUPING(__c0) AS __g_col, {r_list}, __c0, {}",
            agg_selects.join(", ")
        );
        let gs = format!("GROUPING SETS (({r_list}, __c0), ({r_list}), (__c0), ())");
        (
            format!(
                "{}WITH base AS (SELECT {}, {col_raw} AS __c0, {} {} WHERE 1=1 {extra_where})
                 SELECT {sel} FROM base GROUP BY {gs}",
                parts.cte,
                row_dim_defs.join(", "),
                metric_col_indices
                    .iter()
                    .enumerate()
                    .map(|(mi, &mci)| format!(
                        "{} AS __vr{mi}, {} AS __vn{mi}",
                        parts.eff_raw(source, mci),
                        parts.eff_num(source, mci)
                    ))
                    .collect::<Vec<_>>()
                    .join(", "),
                parts.from_joins
            ),
            true,
        )
    } else {
        let r_list = row_dim_names.join(", ");
        let sel = format!(
            "GROUPING(__r0) AS __g_row, 1 AS __g_col, {r_list}, '' AS __c0, {}",
            agg_selects.join(", ")
        );
        let gs = format!("GROUPING SETS (({r_list}), ())");
        (
            format!(
                "{}WITH base AS (SELECT {}, {} {} WHERE 1=1 {extra_where})
                 SELECT {sel} FROM base GROUP BY {gs}",
                parts.cte,
                row_dim_defs.join(", "),
                metric_col_indices
                    .iter()
                    .enumerate()
                    .map(|(mi, &mci)| format!(
                        "{} AS __vr{mi}, {} AS __vn{mi}",
                        parts.eff_raw(source, mci),
                        parts.eff_num(source, mci)
                    ))
                    .collect::<Vec<_>>()
                    .join(", "),
                parts.from_joins
            ),
            false,
        )
    };
    let _ = grouping_sets_sql;

    // Rewrite agg expressions to reference `base.__vr{mi}` / `base.__vn{mi}` cleanly
    let base_aggs: Vec<String> = config
        .metrics
        .iter()
        .enumerate()
        .map(|(mi, m)| {
            let expr = agg_sql_expr(m.agg_type, &format!("__vr{mi}"), &format!("__vn{mi}"));
            format!("{expr} AS __m{mi}")
        })
        .collect();

    let final_sql = {
        let r_list = row_dim_names.join(", ");
        let metric_cols_base = metric_col_indices
            .iter()
            .enumerate()
            .map(|(mi, &mci)| {
                format!(
                    "{} AS __vr{mi}, {} AS __vn{mi}",
                    parts.eff_raw(source, mci),
                    parts.eff_num(source, mci)
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        if let Some(ci) = col_dim_idx {
            let col_raw = parts.eff_raw(source, ci);
            format!(
                "{}WITH base AS (SELECT {}, {col_raw} AS __c0, {metric_cols_base} {} WHERE 1=1 {extra_where})
                 SELECT CAST(GROUPING(__r0) AS BIGINT) AS __g_row,
                        CAST(GROUPING(__c0) AS BIGINT) AS __g_col,
                        {r_list},
                        COALESCE(__c0, '') AS __c0,
                        {}
                 FROM base
                 GROUP BY GROUPING SETS (({r_list}, __c0), ({r_list}), (__c0), ())",
                parts.cte,
                row_dim_defs.join(", "),
                parts.from_joins,
                base_aggs.join(", ")
            )
        } else {
            format!(
                "{}WITH base AS (SELECT {}, {metric_cols_base} {} WHERE 1=1 {extra_where})
                 SELECT CAST(GROUPING(__r0) AS BIGINT) AS __g_row,
                        CAST(1 AS BIGINT) AS __g_col,
                        {r_list},
                        '' AS __c0,
                        {}
                 FROM base
                 GROUP BY GROUPING SETS (({r_list}), ())",
                parts.cte,
                row_dim_defs.join(", "),
                parts.from_joins,
                base_aggs.join(", ")
            )
        }
    };
    let _ = select_sql;

    // Collect grouped results into structured maps:
    // - body[(row_keys, col_val)] = Vec<Option<f64>>
    // - row_totals[row_keys] = Vec<Option<f64>>
    // - col_totals[col_val] = Vec<Option<f64>>
    // - grand_total = Vec<Option<f64>>
    let mut row_key_order: BTreeMap<Vec<String>, ()> = BTreeMap::new();
    let mut body: HashMap<(Vec<String>, String), Vec<Option<f64>>> = HashMap::new();
    let mut row_totals: HashMap<Vec<String>, Vec<Option<f64>>> = HashMap::new();
    let mut col_totals: HashMap<String, Vec<Option<f64>>> = HashMap::new();
    let mut grand_total: Vec<Option<f64>> = vec![None; m_count];

    {
        let mut stmt = conn.prepare(&final_sql)?;
        let rows_iter = stmt.query_map(duckdb::params_from_iter(filter_params.iter()), |r| {
            let g_row: i64 = r.get(0)?;
            let g_col: i64 = r.get(1)?;
            let mut rkeys = Vec::with_capacity(r_count);
            for i in 0..r_count {
                let s: Option<String> = r.get(2 + i)?;
                rkeys.push(s.unwrap_or_default());
            }
            let cval: Option<String> = r.get(2 + r_count)?;
            let cval = cval.unwrap_or_default();
            let mut mvals = Vec::with_capacity(m_count);
            for mi in 0..m_count {
                let v: Option<f64> = r.get(3 + r_count + mi)?;
                mvals.push(v.filter(|x| x.is_finite()));
            }
            Ok((g_row, g_col, rkeys, cval, mvals))
        })?;

        for row in rows_iter {
            let (g_row, g_col, rkeys, cval, mvals) = row?;
            if g_row == 0 && g_col == 0 {
                row_key_order.insert(rkeys.clone(), ());
                body.insert((rkeys, cval), mvals);
            } else if g_row == 0 && g_col == 1 {
                row_key_order.insert(rkeys.clone(), ());
                row_totals.insert(rkeys, mvals);
            } else if g_row == 1 && g_col == 0 {
                col_totals.insert(cval, mvals);
            } else {
                grand_total = mvals;
            }
        }
    }

    // 3. Build output column headers and `PivotColDescriptor` list (SRS §5.6.2 exact zh-CN naming)
    let mut headers: Vec<String> = Vec::new();
    let mut descriptors: Vec<PivotColDescriptor> = Vec::new();
    let has_col_dim = col_dim_idx.is_some();

    for rf in &config.row_fields {
        let idx = headers.len();
        headers.push(rf.clone());
        descriptors.push(PivotColDescriptor {
            col_idx: idx,
            role: PivotColRole::RowDim,
            col_dim_value: None,
            metric_id: None,
        });
    }

    if has_col_dim {
        for bucket in &col_buckets {
            let bucket_label = if bucket.is_empty() {
                "(空白)"
            } else {
                bucket.as_str()
            };
            for m in &config.metrics {
                let idx = headers.len();
                let col_header = if m_count == 1 {
                    bucket_label.to_string()
                } else {
                    format!(
                        "{bucket_label} / {}:{}",
                        agg_prefix(m.agg_type),
                        m.value_field
                    )
                };
                headers.push(col_header);
                descriptors.push(PivotColDescriptor {
                    col_idx: idx,
                    role: PivotColRole::BucketMetric,
                    col_dim_value: Some(bucket.clone()),
                    metric_id: Some(m.id.clone()),
                });
            }
        }
        if config.show_row_totals {
            for m in &config.metrics {
                let idx = headers.len();
                let col_header = if m_count == 1 {
                    "总计".to_string()
                } else {
                    format!("总计 / {}:{}", agg_prefix(m.agg_type), m.value_field)
                };
                headers.push(col_header);
                descriptors.push(PivotColDescriptor {
                    col_idx: idx,
                    role: PivotColRole::RowTotalMetric,
                    col_dim_value: None,
                    metric_id: Some(m.id.clone()),
                });
            }
        }
    } else {
        for m in &config.metrics {
            let idx = headers.len();
            headers.push(format!("{}:{}", agg_prefix(m.agg_type), m.value_field));
            descriptors.push(PivotColDescriptor {
                col_idx: idx,
                role: PivotColRole::RowTotalMetric,
                col_dim_value: None,
                metric_id: Some(m.id.clone()),
            });
        }
    }

    if headers.len() > MAX_COLUMNS {
        return Err(AppError::invalid_input(format!(
            "透视结果列数（{}）超过 {MAX_COLUMNS} 列安全上限",
            headers.len()
        )));
    }

    // 4. Sort row keys per config.sort_by
    let mut sorted_keys: Vec<Vec<String>> = row_key_order.into_keys().collect();
    if let Some(ref sb) = config.sort_by {
        let sort_mi = sb
            .metric_id
            .as_deref()
            .and_then(|id| config.metrics.iter().position(|m| m.id == id))
            .unwrap_or(0);
        match sb.kind {
            PivotSortKind::RowDesc => sorted_keys.sort_by(|a, b| b.cmp(a)),
            PivotSortKind::RowAsc => sorted_keys.sort(),
            PivotSortKind::MetricDesc => sorted_keys.sort_by(|a, b| {
                let va = row_totals
                    .get(a)
                    .and_then(|v| v.get(sort_mi))
                    .copied()
                    .flatten()
                    .unwrap_or(f64::NEG_INFINITY);
                let vb = row_totals
                    .get(b)
                    .and_then(|v| v.get(sort_mi))
                    .copied()
                    .flatten()
                    .unwrap_or(f64::NEG_INFINITY);
                vb.total_cmp(&va).then_with(|| a.cmp(b))
            }),
            PivotSortKind::MetricAsc => sorted_keys.sort_by(|a, b| {
                let va = row_totals
                    .get(a)
                    .and_then(|v| v.get(sort_mi))
                    .copied()
                    .flatten()
                    .unwrap_or(f64::INFINITY);
                let vb = row_totals
                    .get(b)
                    .and_then(|v| v.get(sort_mi))
                    .copied()
                    .flatten()
                    .unwrap_or(f64::INFINITY);
                va.total_cmp(&vb).then_with(|| a.cmp(b))
            }),
            PivotSortKind::Default => {}
        }
    }

    // 5. Render rows (with percentage modes generating raw decimal + `25.64%` sparse display)
    let mut out_rows: Vec<(bool, Vec<String>)> = Vec::with_capacity(sorted_keys.len() + 1);
    let mut display_entries: Vec<(i64, i32, String)> = Vec::new();

    let format_metric_cell = |val: Option<f64>,
                              metric: &PivotMetric,
                              row_tot: Option<f64>,
                              col_tot: Option<f64>,
                              grand_tot: Option<f64>|
     -> (String, Option<String>) {
        let Some(v) = val else {
            return (String::new(), None);
        };
        match metric.value_mode {
            PivotValueMode::PercentTotal => {
                let Some(den) = grand_tot.filter(|d| d.abs() > 0.0) else {
                    return (String::new(), None);
                };
                let ratio = v / den;
                (
                    format_f64_raw(ratio),
                    Some(format!("{:.2}%", ratio * 100.0)),
                )
            }
            PivotValueMode::PercentRow => {
                let Some(den) = row_tot.filter(|d| d.abs() > 0.0) else {
                    return (String::new(), None);
                };
                let ratio = v / den;
                (
                    format_f64_raw(ratio),
                    Some(format!("{:.2}%", ratio * 100.0)),
                )
            }
            PivotValueMode::PercentCol => {
                let Some(den) = col_tot.filter(|d| d.abs() > 0.0) else {
                    return (String::new(), None);
                };
                let ratio = v / den;
                (
                    format_f64_raw(ratio),
                    Some(format!("{:.2}%", ratio * 100.0)),
                )
            }
            PivotValueMode::Raw => (format_f64_raw(v), None),
        }
    };

    for (r_idx, rkeys) in sorted_keys.iter().enumerate() {
        let mut row_cells = Vec::with_capacity(headers.len());
        for k in rkeys {
            row_cells.push(k.clone());
        }
        let r_tots = row_totals.get(rkeys);

        if has_col_dim {
            for bucket in &col_buckets {
                let cell_vals = body.get(&(rkeys.clone(), bucket.clone()));
                let c_tots = col_totals.get(bucket);
                for (mi, m) in config.metrics.iter().enumerate() {
                    let v = cell_vals.and_then(|vv| vv.get(mi)).copied().flatten();
                    let rt = r_tots.and_then(|vv| vv.get(mi)).copied().flatten();
                    let ct = c_tots.and_then(|vv| vv.get(mi)).copied().flatten();
                    let gt = grand_total.get(mi).copied().flatten();
                    let (raw_s, disp_opt) = format_metric_cell(v, m, rt, ct, gt);
                    let col_i = row_cells.len();
                    if let Some(d) = disp_opt {
                        display_entries.push((r_idx as i64, col_i as i32, d));
                    }
                    row_cells.push(raw_s);
                }
            }
            if config.show_row_totals {
                for (mi, m) in config.metrics.iter().enumerate() {
                    let rt = r_tots.and_then(|vv| vv.get(mi)).copied().flatten();
                    let gt = grand_total.get(mi).copied().flatten();
                    let (raw_s, disp_opt) = format_metric_cell(rt, m, rt, gt, gt);
                    let col_i = row_cells.len();
                    if let Some(d) = disp_opt {
                        display_entries.push((r_idx as i64, col_i as i32, d));
                    }
                    row_cells.push(raw_s);
                }
            }
        } else {
            for (mi, m) in config.metrics.iter().enumerate() {
                let rt = r_tots.and_then(|vv| vv.get(mi)).copied().flatten();
                let gt = grand_total.get(mi).copied().flatten();
                let (raw_s, disp_opt) = format_metric_cell(rt, m, rt, gt, gt);
                let col_i = row_cells.len();
                if let Some(d) = disp_opt {
                    display_entries.push((r_idx as i64, col_i as i32, d));
                }
                row_cells.push(raw_s);
            }
        }

        out_rows.push((false, row_cells));
    }

    // Grand total bottom row (`__is_total_row = TRUE`)
    if config.show_col_totals && !sorted_keys.is_empty() {
        let total_row_idx = out_rows.len() as i64;
        let mut total_cells = Vec::with_capacity(headers.len());
        total_cells.push("总计".to_string());
        for _ in 1..r_count {
            total_cells.push(String::new());
        }
        if has_col_dim {
            for bucket in &col_buckets {
                let c_tots = col_totals.get(bucket);
                for (mi, m) in config.metrics.iter().enumerate() {
                    let ct = c_tots.and_then(|vv| vv.get(mi)).copied().flatten();
                    let gt = grand_total.get(mi).copied().flatten();
                    let (raw_s, disp_opt) = format_metric_cell(ct, m, gt, ct, gt);
                    let col_i = total_cells.len();
                    if let Some(d) = disp_opt {
                        display_entries.push((total_row_idx, col_i as i32, d));
                    }
                    total_cells.push(raw_s);
                }
            }
            if config.show_row_totals {
                for (mi, m) in config.metrics.iter().enumerate() {
                    let gt = grand_total.get(mi).copied().flatten();
                    let (raw_s, disp_opt) = format_metric_cell(gt, m, gt, gt, gt);
                    let col_i = total_cells.len();
                    if let Some(d) = disp_opt {
                        display_entries.push((total_row_idx, col_i as i32, d));
                    }
                    total_cells.push(raw_s);
                }
            }
        } else {
            for (mi, m) in config.metrics.iter().enumerate() {
                let gt = grand_total.get(mi).copied().flatten();
                let (raw_s, disp_opt) = format_metric_cell(gt, m, gt, gt, gt);
                let col_i = total_cells.len();
                if let Some(d) = disp_opt {
                    display_entries.push((total_row_idx, col_i as i32, d));
                }
                total_cells.push(raw_s);
            }
        }
        out_rows.push((true, total_cells));
    }

    // 6. Write materialized pivot table with `__is_total_row BOOLEAN`
    let col_count = headers.len();
    let mut profiles = Vec::with_capacity(col_count);
    let mut flags = Vec::with_capacity(col_count);
    for (ci, desc) in descriptors.iter().enumerate() {
        if desc.role == PivotColRole::RowDim {
            let p = source
                .column_profiles
                .get(row_indices[ci])
                .copied()
                .unwrap_or(ColumnProfile::Text);
            profiles.push(p);
            flags.push(CompanionFlags {
                has_num: p == ColumnProfile::Number,
                has_date: p == ColumnProfile::Date,
            });
        } else {
            profiles.push(ColumnProfile::Number);
            flags.push(CompanionFlags {
                has_num: true,
                has_date: false,
            });
        }
    }

    let snap_id = new_hex_id();
    let snap_tbl = format!("st_{snap_id}");
    conn.execute_batch(&create_data_table_sql(&snap_tbl, &flags, true)?)?;

    {
        let mut appender = conn.appender(&snap_tbl)?;
        let mut vals: Vec<DuckValue> = Vec::with_capacity(col_count * 2 + 2);
        for (r_idx, (is_total, row_cells)) in out_rows.iter().enumerate() {
            vals.clear();
            vals.push(DuckValue::BigInt(r_idx as i64));
            vals.push(DuckValue::Boolean(*is_total));
            for (ci, fl) in flags.iter().enumerate() {
                let s = row_cells.get(ci).map(String::as_str).unwrap_or("");
                vals.push(DuckValue::Text(s.to_string()));
                if fl.has_num {
                    match parse_numeric_cell(s) {
                        Some(n) => vals.push(DuckValue::Double(n)),
                        None => vals.push(DuckValue::Null),
                    }
                }
                if fl.has_date {
                    match crate::ops::numeric_date::parse_date_cell(s) {
                        Some(ms) => vals.push(DuckValue::BigInt(ms)),
                        None => vals.push(DuckValue::Null),
                    }
                }
            }
            appender.append_row(duckdb::appender_params_from_iter(vals.iter()))?;
        }
        appender.flush()?;
    }

    let has_display = !display_entries.is_empty();
    let snapshot_meta_table = if has_display {
        let mt = format!("stm_{snap_id}");
        conn.execute_batch(&create_meta_table_sql(&mt)?)?;
        let mut appender = conn.appender(&mt)?;
        for (rid, ci, disp) in display_entries {
            appender.append_row(duckdb::params![rid, ci, Some(disp), Option::<String>::None])?;
        }
        appender.flush()?;
        Some(mt)
    } else {
        None
    };

    Ok(MaterializedSnapshot {
        snapshot_table: snap_tbl,
        snapshot_meta_table,
        headers,
        column_profiles: profiles,
        companion_flags: flags,
        pivot_col_meta: Some(descriptors),
        has_display,
        has_formulas: false,
        rows_after: out_rows.len() as u64,
    })
}

/// Deterministic pivot Show Details drill-down (`pivot_drill_detail` IPC #29).
/// Materializes matching source rows in exact `__row_id ASC` order into a `tv_<hex>` physical table.
pub fn materialize_pivot_drill_temp(
    conn: &Connection,
    source: &ResolvedSheet,
    config: &PivotConfig,
    row_target: &DrillRowTarget,
    col_target: &DrillColTarget,
) -> AppResult<(String, String, SheetMeta, String, Option<String>)> {
    let col_count = source.headers.len();
    let all_cols: Vec<usize> = (0..col_count).collect();
    let parts = build_query_parts(source, &[], &[], ValueMode::Raw, &all_cols, &[])?;

    let mut params: Vec<DuckValue> = Vec::new();
    let mut predicates: Vec<String> = Vec::new();

    if let Some(ref pfs) = config.pre_filters {
        for pf in pfs {
            if pf.selected_values.is_empty() {
                continue;
            }
            let c_idx = find_col(&source.headers, &pf.col)?;
            let raw = parts.eff_raw(source, c_idx);
            let ph = vec!["?"; pf.selected_values.len()].join(", ");
            for v in &pf.selected_values {
                params.push(DuckValue::Text(v.clone()));
            }
            predicates.push(format!("{raw} IN ({ph})"));
        }
    }

    let mut label_parts = Vec::new();

    match row_target {
        DrillRowTarget::Total => label_parts.push("全部行总计".to_string()),
        DrillRowTarget::Keys { values } => {
            for (rf, val) in config.row_fields.iter().zip(values.iter()) {
                let ci = find_col(&source.headers, rf)?;
                let raw = parts.eff_raw(source, ci);
                params.push(DuckValue::Text(val.clone()));
                predicates.push(format!("{raw} = ?"));
                label_parts.push(if val.is_empty() {
                    format!("{rf}=(空白)")
                } else {
                    format!("{rf}={val}")
                });
            }
        }
    }

    if let Some(ref cf) = config.col_field
        && !cf.is_empty()
    {
        match col_target {
            DrillColTarget::Total => label_parts.push("全列总计".to_string()),
            DrillColTarget::Value { value } => {
                let ci = find_col(&source.headers, cf)?;
                let raw = parts.eff_raw(source, ci);
                params.push(DuckValue::Text(value.clone()));
                predicates.push(format!("{raw} = ?"));
                label_parts.push(if value.is_empty() {
                    format!("{cf}=(空白)")
                } else {
                    format!("{cf}={value}")
                });
            }
        }
    }

    let where_extra = if predicates.is_empty() {
        String::new()
    } else {
        format!(" AND ({})", predicates.join(" AND "))
    };

    let temp_id = new_hex_id();
    let tv_tbl = format!("tv_{temp_id}");
    conn.execute_batch(&create_data_table_sql(
        &tv_tbl,
        &source.companion_flags,
        false,
    )?)?;

    let mut select_cols = Vec::with_capacity(col_count * 3 + 1);
    select_cols.push("(ROW_NUMBER() OVER (ORDER BY s.__row_id ASC) - 1)".to_string());
    for (i, fl) in source.companion_flags.iter().enumerate() {
        select_cols.push(parts.eff_raw(source, i));
        if fl.has_num {
            select_cols.push(parts.eff_num(source, i));
        }
        if fl.has_date {
            select_cols.push(parts.eff_date(source, i));
        }
    }

    let insert_sql = format!(
        "INSERT INTO {tv_tbl} {}SELECT {} {} WHERE 1=1 {where_extra} ORDER BY s.__row_id ASC;",
        parts.cte,
        select_cols.join(", "),
        parts.from_joins
    );
    conn.execute(&insert_sql, duckdb::params_from_iter(params.iter()))?;

    let row_count: i64 =
        conn.query_row(&format!("SELECT COUNT(*) FROM {tv_tbl}"), [], |r| r.get(0))?;
    let label = label_parts.join(" · ");
    let sheet_meta = SheetMeta {
        sheet_id: temp_id.clone(),
        name: format!("明细_{label}"),
        headers: source.headers.clone(),
        row_count: row_count.max(0) as u64,
        column_profiles: source.column_profiles.clone(),
        has_display: false,
        has_formulas: false,
        edit_count: 0,
        step_count: 0,
        pivot_cols: None,
    };

    let _ = profile_columns;
    Ok((temp_id, label, sheet_meta, tv_tbl, None))
}
