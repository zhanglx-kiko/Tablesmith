use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::time::Instant;

use typst::World;
use typst::diag::FileError;
use typst::syntax::{RootedPath, VirtualPath, VirtualRoot};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::engine::ingest::{NormalizedSheet, ingest_normalized_sheets};
use crate::engine::pool::DbPool;
use crate::engine::query_builder::{copy_range, query_page, search_in_sheet};
use crate::engine::schema::resolve_sheet;
use crate::error::AppErrorCode;
use crate::export::pdf_typst::{
    CompiledReportData, SandboxedReportWorld, compile_report_to_pdf_bytes,
};
use crate::export::{compute_kpi_metrics, export_dataset_to_file};
use crate::import::{import_file_into_db, parse_file_to_sheets};
use crate::ops::cell_edits::{
    apply_cell_edit_op, clear_all_cell_edits_op, list_cell_edits_op, redo_cell_edit_op,
    restore_cell_original_op, undo_cell_edit_op,
};
use crate::ops::compare_join::{
    execute_compare_to_temp, execute_join_to_temp, execute_union_to_temp,
    query_chart_series_from_sheet,
};
use crate::ops::expr_ast::preview_expression_rows;
use crate::ops::health::run_health_check_on_sheet;
use crate::ops::pivot::materialize_pivot_drill_temp;
use crate::ops::recipe::{
    apply_step_to_sheet, commit_working_steps, preflight_recipe_columns, replay_recipe_steps,
    reset_all_steps, save_source_as_sheet, undo_last_step,
};
use crate::security::{new_hex_id, validate_export_target};
use crate::tasks::TaskRegistry;
use crate::types::{
    CellRange, ChartAgg, ChartQueryConfig, ChartSeriesSpec, ChartType, CompareConfig,
    CompareKeyPair, DrillColTarget, DrillRowTarget, ExportFormat, ExportOptions, FilterLogic,
    FilterOperator, FilterRuleCondition, HealthFindingType, ImportOutcomePayload,
    JoinDuplicateMode, JoinKeyPair, JoinType, KpiAgg, MaskStrategy, PageOrientation, PivotAggType,
    PivotConfig, PivotMetric, PivotValueMode, RecipeStep, ReportBlock, ReportDocumentSpec,
    ReportFontFamily, ReportKpiItem, SaveResultSource, ValueMode,
};

fn test_temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ts_itest_{label}_{}", new_hex_id()));
    let _ = fs::create_dir_all(&dir);
    dir
}

fn ingest_simple_sheet(
    pool: &DbPool,
    name: &str,
    headers: Vec<&str>,
    rows: Vec<Vec<&str>>,
    display: Vec<(usize, usize, &str)>,
    formulas: Vec<(usize, usize, &str)>,
) -> (String, String) {
    let tasks = TaskRegistry::new();
    let conn = pool.write_lock().expect("write lock");
    let guard = tasks.register(&new_hex_id()).expect("guard");
    let sheet = NormalizedSheet {
        name: name.to_string(),
        headers: headers.into_iter().map(String::from).collect(),
        rows: rows
            .into_iter()
            .map(|r| r.into_iter().map(String::from).collect())
            .collect(),
        display: display
            .into_iter()
            .map(|(r, c, d)| (r, c, d.to_string()))
            .collect(),
        formulas: formulas
            .into_iter()
            .map(|(r, c, f)| (r, c, f.to_string()))
            .collect(),
    };
    let ds = ingest_normalized_sheets(
        &conn,
        &format!("{name}.xlsx"),
        "xlsx",
        "testhash",
        &[],
        vec![sheet],
        "t1",
        &guard,
        |_| {},
    )
    .expect("ingest sheet");
    (ds.dataset_id, ds.sheets[0].sheet_id.clone())
}

// ==================== 1. Five-Format Character-Exact Lossless Round-Trip ====================

#[test]
fn five_format_char_exact_lossless_round_trip() {
    let tmp = test_temp_dir("roundtrip");
    let pool = DbPool::open(tmp.join("appdata")).expect("pool");
    let tasks = TaskRegistry::new();
    let export_dir = tmp.join("exports");
    fs::create_dir_all(&export_dir).expect("mkdir");

    let headers = vec!["code", "snowflake_id", "price", "flag", "keyword", "note"];
    let expected_rows: Vec<Vec<String>> = vec![
        vec![
            "00892".into(),
            "7291837465918273641".into(),
            "19.50".into(),
            "TRUE".into(),
            "yes".into(),
            "中文,带\"引号\"".into(),
        ],
        vec![
            "00001".into(),
            "9007199254740993123".into(),
            "100".into(),
            "FALSE".into(),
            "null".into(),
            "plain text".into(),
        ],
    ];

    let (_, sheet_id) = ingest_simple_sheet(
        &pool,
        "Fidelity",
        headers.clone(),
        expected_rows
            .iter()
            .map(|r| r.iter().map(String::as_str).collect())
            .collect(),
        Vec::new(),
        Vec::new(),
    );

    let formats = [
        (ExportFormat::Xlsx, "rt.xlsx"),
        (ExportFormat::Csv, "rt.csv"),
        (ExportFormat::Json, "rt.json"),
        (ExportFormat::Xml, "rt.xml"),
        (ExportFormat::Yaml, "rt.yaml"),
    ];

    for (fmt, fname) in formats {
        let out_path = export_dir.join(fname);
        let conn = pool.read_conn().expect("read conn");
        let guard = tasks.register(&new_hex_id()).expect("guard");
        let res = export_dataset_to_file(
            &conn,
            std::slice::from_ref(&sheet_id),
            fmt,
            &out_path.to_string_lossy(),
            ValueMode::Raw,
            &ExportOptions::default(),
            false,
            std::slice::from_ref(&export_dir),
            "exp",
            &guard,
            |_| {},
        )
        .unwrap_or_else(|e| panic!("export {fname} failed: {:?}", e));

        let parsed = parse_file_to_sheets(PathBuf::from(&res.saved_path).as_path())
            .unwrap_or_else(|e| panic!("re-import {fname} failed: {:?}", e))
            .expect("native parser");
        assert_eq!(parsed.sheets.len(), 1, "{fname} sheet count");
        assert_eq!(parsed.sheets[0].headers, headers, "{fname} headers");
        assert_eq!(
            parsed.sheets[0].rows, expected_rows,
            "{fname} lossless round-trip mismatch"
        );
    }

    // Also verify SQL DDL + INSERT export generates valid SQL text
    {
        let sql_path = export_dir.join("rt.sql");
        let conn = pool.read_conn().expect("read conn");
        let guard = tasks.register(&new_hex_id()).expect("guard");
        let res = export_dataset_to_file(
            &conn,
            std::slice::from_ref(&sheet_id),
            ExportFormat::Sql,
            &sql_path.to_string_lossy(),
            ValueMode::Raw,
            &ExportOptions {
                sql_table_name: Some("orders_v1".into()),
                sql_include_ddl: Some(true),
                sql_empty_text_as_null: Some(true),
                sql_batch_size: Some(10),
                ..Default::default()
            },
            false,
            std::slice::from_ref(&export_dir),
            "exp_sql",
            &guard,
            |_| {},
        )
        .expect("export sql");
        let sql_text = fs::read_to_string(&res.saved_path).expect("read sql");
        assert!(sql_text.contains("CREATE TABLE \"orders_v1\""));
        assert!(sql_text.contains("INSERT INTO \"orders_v1\""));
        assert!(sql_text.contains("'00892'"));
        assert!(sql_text.contains("'7291837465918273641'"));
    }

    let _ = fs::remove_dir_all(&tmp);
}

// ==================== 2. All 27 Whitelisted AST Functions & Injection Block ====================

#[test]
fn ast_all_27_whitelisted_functions_and_security() {
    let pool = DbPool::open_in_memory().expect("mem pool");
    let (_, sheet_id) = ingest_simple_sheet(
        &pool,
        "AstTest",
        vec!["a", "b", "txt", "d1", "d2", "blank"],
        vec![
            vec!["10", "4", "  表匠Hello  ", "2024-01-15", "2024-03-20", ""],
            vec!["-2.5", "0", "Tablesmith", "2024-01-01", "2025-01-01", "val"],
        ],
        Vec::new(),
        Vec::new(),
    );

    let conn = pool.read_conn().expect("read conn");
    let sheet = resolve_sheet(&conn, &sheet_id, false).expect("resolve");

    let cases: Vec<(&str, &str, &str)> = vec![
        ("IF([b] = 0, \"zero\", [a] / [b])", "2.5", "zero"),
        ("AND([a] > 0, [b] > 0)", "TRUE", "FALSE"),
        ("OR([a] < 0, [b] = 4)", "TRUE", "TRUE"),
        ("NOT([b] = 0)", "TRUE", "FALSE"),
        ("COALESCE([blank], \"fallback\")", "fallback", "val"),
        ("IFBLANK([blank], \"empty\")", "empty", "val"),
        ("ROUND([a], 0)", "10", "-3"), // Excel symmetric half-away: -2.5 -> -3!
        ("ABS([a])", "10", "2.5"),
        ("FLOOR([a])", "10", "-3"),
        ("CEIL([a])", "10", "-2"),
        ("MIN([a], [b])", "4", "-2.5"),
        ("MAX([a], [b])", "10", "0"),
        (
            "CONCAT(TRIM([txt]), \"!\", \"1\")",
            "表匠Hello!1",
            "Tablesmith!1",
        ),
        ("TRIM([txt])", "表匠Hello", "Tablesmith"),
        ("UPPER(TRIM([txt]))", "表匠HELLO", "TABLESMITH"),
        ("LOWER(TRIM([txt]))", "表匠hello", "tablesmith"),
        ("LEFT(TRIM([txt]), 2)", "表匠", "Ta"),
        ("RIGHT(TRIM([txt]), 5)", "Hello", "smith"),
        ("MID(TRIM([txt]), 2, 2)", "匠H", "ab"),
        ("LEN(TRIM([txt]))", "7", "10"),
        (
            "REPLACE(TRIM([txt]), \"Hello\", \"V1\")",
            "表匠V1",
            "Tablesmith",
        ),
        ("CONTAINS([txt], \"表匠\")", "TRUE", "FALSE"),
        ("YEAR([d1])", "2024", "2024"),
        ("MONTH([d1])", "1", "1"),
        ("DAY([d1])", "15", "1"),
        (
            "FORMAT_DATE([d1], \"YYYY/MM/DD\")",
            "2024/01/15",
            "2024/01/01",
        ),
        ("DATEDIFF([d1], [d2], \"day\")", "65", "366"),
        ("[a] / [b]", "2.5", "#DIV/0!"),
    ];

    for (expr, want0, want1) in cases {
        let preview = preview_expression_rows(&conn, &sheet, expr, 5);
        assert!(preview.ok, "expr `{expr}` failed: {:?}", preview.error);
        let samples = preview.samples.expect("samples");
        assert_eq!(samples[0], want0, "expr `{expr}` row 0");
        assert_eq!(samples[1], want1, "expr `{expr}` row 1");
    }

    // Security: reject non-whitelisted functions, SQL injection, and >64 nesting depth
    for bad in [
        "EVAL('1+1')",
        "SYSTEM('calc')",
        "read_csv_auto('/etc/passwd')",
        &format!("{}1{}", "(".repeat(70), ")".repeat(70)),
    ] {
        let res = preview_expression_rows(&conn, &sheet, bad, 5);
        assert!(!res.ok, "malicious expr should be rejected: {bad}");
        assert_eq!(
            res.error.as_ref().map(|e| e.code),
            Some(AppErrorCode::ExpressionError)
        );
    }
}

// ==================== 3. All 11 Health Rules + Section Row Exemption ====================

#[test]
fn health_check_detects_all_11_rules_and_exempts_section_rows() {
    let pool = DbPool::open_in_memory().expect("mem pool");
    let tasks = TaskRegistry::new();

    // Craft table containing all 11 defects + 1 embedded section heading row
    let mut rows: Vec<Vec<&str>> = vec![
        vec!["ORD-01", "100", "200", "300", "2024-01-01", "华东区", "300"],
        vec!["ORD-01", "100", "200", "300", "2024-01-01", "华东区", "300"], // duplicateKey + duplicateRow
        vec![
            "ORD-02",
            " 120 ",
            "¥1,500",
            "250",
            "2024/01/02",
            "华东 区",
            "370",
        ], // whitespace + numberAsText + mixedDateFormat + variantSpelling
        vec![
            "ORD-03",
            "#DIV/0!",
            "abc",
            "180",
            "2024-01-03",
            "华南区",
            "999",
        ], // formulaError + nonNumeric + typedInFormulaColumn
        vec!["ORD-04", "", "210", "190", "2024-01-04", "华东区", "400"],    // missing
        // Embedded section heading row: >= 3 numeric cols and >80% empty/non-numeric -> MUST be exempt from nonNumeric/missing
        vec!["二季度分区", "", "", "", "", "", ""],
    ];
    for i in 5..120 {
        let _ = i;
        rows.push(vec![
            "ORD-XX",
            "100",
            "200",
            "300",
            "2024-01-05",
            "华东区",
            "300",
        ]);
    }
    // Fix unique IDs on rows 6..121 and add 1 extreme outlier (1 / 118 <= 1% per SRS §5.3.2 #11)
    let owned_rows: Vec<Vec<String>> = rows
        .into_iter()
        .enumerate()
        .map(|(idx, r)| {
            let mut v: Vec<String> = r.into_iter().map(String::from).collect();
            if idx >= 6 {
                v[0] = format!("ORD-{idx:03}");
            }
            if idx == 119 {
                v[1] = "99999999".to_string(); // outlier (> 10 * P99, <= 1% of numeric rows)
            }
            v
        })
        .collect();

    // Mark col 6 as formula column except row 3 (hand-typed override) and section row 5
    let mut formulas = Vec::new();
    for r in 0..owned_rows.len() {
        if r != 3 && r != 5 {
            formulas.push((r, 6, format!("B{}+C{}", r + 2, r + 2)));
        }
    }

    let (_, sheet_id) = ingest_simple_sheet(
        &pool,
        "Health",
        vec!["订单号", "金额A", "金额B", "金额C", "日期", "大区", "合计"],
        owned_rows
            .iter()
            .map(|r| r.iter().map(String::as_str).collect())
            .collect(),
        Vec::new(),
        formulas
            .iter()
            .map(|(r, c, f)| (*r, *c, f.as_str()))
            .collect(),
    );

    let conn = pool.read_conn().expect("read conn");
    let guard = tasks.register(&new_hex_id()).expect("guard");
    let sheet = resolve_sheet(&conn, &sheet_id, false).expect("resolve");
    let report = run_health_check_on_sheet(&conn, &sheet, "hc1", &guard, |_| {}).expect("health");

    let kinds: Vec<HealthFindingType> = report.findings.iter().map(|f| f.kind).collect();
    for expected_kind in [
        HealthFindingType::DuplicateKey,
        HealthFindingType::FormulaError,
        HealthFindingType::DuplicateRow,
        HealthFindingType::Whitespace,
        HealthFindingType::NumberAsText,
        HealthFindingType::NonNumeric,
        HealthFindingType::MixedDateFormat,
        HealthFindingType::VariantSpelling,
        HealthFindingType::TypedInFormulaColumn,
        HealthFindingType::Missing,
        HealthFindingType::Outlier,
    ] {
        assert!(
            kinds.contains(&expected_kind),
            "missing health finding {:?}; got {:?}",
            expected_kind,
            kinds
        );
    }

    // Verify section heading row (1-based row 6) is NOT reported in nonNumeric or missing
    for f in &report.findings {
        if matches!(
            f.kind,
            HealthFindingType::NonNumeric | HealthFindingType::Missing
        ) {
            assert!(
                !f.sample_rows.contains(&6),
                "section heading row 6 should be exempt from {:?}",
                f.kind
            );
        }
    }
}

// ==================== 4. Controlled Edit 3-State Machine & Step-Replay Linkage ====================

#[test]
fn controlled_edit_three_state_and_step_replay_linkage() {
    let pool = DbPool::open_in_memory().expect("mem pool");
    let (_, sheet_id) = ingest_simple_sheet(
        &pool,
        "Edits",
        vec!["item", "amount"],
        vec![vec!["A", "100"], vec!["B", "200"]],
        vec![(0, 1, "¥100.00")],
        vec![(0, 1, "50+50")],
    );

    let conn = pool.write_lock().expect("write lock");

    // Create an active working step chain (Filter amount >= 150)
    let st = apply_step_to_sheet(
        &conn,
        &sheet_id,
        &RecipeStep::Filter {
            logic: FilterLogic::And,
            conditions: vec![FilterRuleCondition {
                col: "amount".into(),
                op: FilterOperator::Gte,
                value: Some("150".into()),
            }],
        },
        false,
    )
    .expect("apply filter");
    assert_eq!(st.working_sheet_meta.row_count, 1);

    // Edit row 0 amount from 100 -> 250; verify:
    // 1. Base page overlays "250" and suppresses display & formula on edited cell (RL-04 / SRS §5.2.2)
    // 2. Step chain automatically replays and now matches 2 rows!
    let e1 = apply_cell_edit_op(&conn, &sheet_id, 0, 1, "250").expect("edit 1");
    assert_eq!(e1.edit_count, 1);
    assert_eq!(e1.step_count, 1);
    assert!(e1.step_replay_warning.is_none());

    let base_resolved = resolve_sheet(&conn, &sheet_id, false).expect("base");
    let page = query_page(&conn, &base_resolved, 0, 10, &[], &[], ValueMode::Excel).expect("page");
    assert_eq!(page.rows[0].cells[1], "250");
    assert_eq!(
        page.rows[0]
            .edited
            .as_ref()
            .and_then(|m| m.get(&1))
            .map(String::as_str),
        Some("100")
    );
    assert!(
        page.rows[0]
            .display
            .as_ref()
            .and_then(|m| m.get(&1))
            .is_none(),
        "edited cell must hide stale display"
    );
    assert!(
        page.rows[0]
            .formulas
            .as_ref()
            .and_then(|m| m.get(&1))
            .is_none(),
        "edited cell must hide stale formula"
    );

    let working_after = resolve_sheet(&conn, &sheet_id, true).expect("working");
    assert_eq!(
        working_after.row_count, 2,
        "step chain must auto-refresh with edited cell"
    );

    // Undo -> back to 100 (1 row in working steps), Redo -> 250 again
    let u = undo_cell_edit_op(&conn, &sheet_id).expect("undo");
    assert_eq!(u.edit_count, 0);
    assert_eq!(
        resolve_sheet(&conn, &sheet_id, true).expect("w").row_count,
        1
    );

    let r = redo_cell_edit_op(&conn, &sheet_id).expect("redo");
    assert_eq!(r.edit_count, 1);
    assert_eq!(list_cell_edits_op(&conn, &sheet_id).expect("list").len(), 1);

    // Restore single cell & clear all
    let rest = restore_cell_original_op(&conn, &sheet_id, 0, 1).expect("restore");
    assert_eq!(rest.edit_count, 0);
    let _ = apply_cell_edit_op(&conn, &sheet_id, 1, 1, "300").expect("edit 2");
    let cleared = clear_all_cell_edits_op(&conn, &sheet_id).expect("clear");
    assert_eq!(cleared.cleared_count, 1);

    // Verify commit_steps_to_sheet + undo_step + reset_steps + preflight_recipe_columns
    let _ = apply_step_to_sheet(&conn, &sheet_id, &RecipeStep::Trim { cols: None }, false)
        .expect("trim");
    let after_undo = undo_last_step(&conn, &sheet_id).expect("undo step");
    assert_eq!(after_undo.steps.len(), 1);
    let committed = commit_working_steps(&conn, &sheet_id).expect("commit");
    assert_eq!(committed.committed_sheet_meta.row_count, 1);
    assert_eq!(committed.committed_sheet_meta.edit_count, 0);

    // Preflight catches missing column with ZERO mutation
    let err = preflight_recipe_columns(
        &["item".into(), "amount".into()],
        &[RecipeStep::Mask {
            col: "no_such_col".into(),
            strategy: MaskStrategy::Phone,
        }],
    )
    .expect_err("must detect missing col");
    assert_eq!(err.code, AppErrorCode::MissingColumn);
    let _ = reset_all_steps(&conn, &sheet_id).expect("reset");
}

// ==================== 5. Multi-Metric Pivot + Deterministic Show Details + Compare/JOIN/Union ====================

#[test]
fn pivot_drill_and_compare_join_union_and_chart_kpi() {
    let pool = DbPool::open_in_memory().expect("mem pool");
    let (ds_id, s1_id) = ingest_simple_sheet(
        &pool,
        "SalesA",
        vec!["id", "region", "channel", "revenue"],
        vec![
            vec!["1", "华东", "线上", "100"],
            vec!["2", "华东", "", "50"], // empty-string col bucket `(空白)`
            vec!["3", "总计", "线上", "200"], // literal business value "总计" != system total!
            vec!["4", "华南", "线下", "150"],
        ],
        Vec::new(),
        Vec::new(),
    );
    let (_, s2_id) = ingest_simple_sheet(
        &pool,
        "SalesB",
        vec!["id", "region", "channel", "revenue"],
        vec![
            vec!["1", "华东", "线上", "120"], // modified
            vec!["3", "总计", "线上", "200"], // unchanged
            vec!["5", "华北", "线上", "300"], // added
            vec!["", "华北", "线上", "10"],   // empty key
        ],
        Vec::new(),
        Vec::new(),
    );

    let conn = pool.write_lock().expect("write lock");

    // 1. Multi-metric Pivot with empty bucket & literal "总计" business row
    let pivot_cfg = PivotConfig {
        row_fields: vec!["region".into()],
        col_field: Some("channel".into()),
        metrics: vec![
            PivotMetric {
                id: "m1".into(),
                value_field: "revenue".into(),
                agg_type: PivotAggType::Sum,
                value_mode: PivotValueMode::Raw,
            },
            PivotMetric {
                id: "m2".into(),
                value_field: "revenue".into(),
                agg_type: PivotAggType::Sum,
                value_mode: PivotValueMode::PercentTotal,
            },
        ],
        pre_filters: None,
        sort_by: None,
        show_row_totals: true,
        show_col_totals: true,
    };

    let pstate = apply_step_to_sheet(
        &conn,
        &s1_id,
        &RecipeStep::Pivot {
            config: pivot_cfg.clone(),
        },
        false,
    )
    .expect("pivot");
    let piv_resolved = resolve_sheet(&conn, &s1_id, true).expect("piv resolved");
    let piv_page =
        query_page(&conn, &piv_resolved, 0, 20, &[], &[], ValueMode::Excel).expect("piv page");
    // 3 business rows (华东, 华南, 总计) + 1 system Grand Total row (`is_total_row == Some(true)`)
    assert_eq!(piv_page.rows.len(), 4);
    assert_eq!(piv_page.rows[3].is_total_row, Some(true));
    assert_ne!(piv_page.rows[2].is_total_row, Some(true));

    // Drill-down on literal business row `"总计"` returns ONLY row id=3 (1 row), NOT all 4 rows!
    let base_s1 = resolve_sheet(&conn, &s1_id, false).expect("base s1");
    let (_, _, drill_lit, tv1, _) = materialize_pivot_drill_temp(
        &conn,
        &base_s1,
        &pivot_cfg,
        &DrillRowTarget::Keys {
            values: vec!["总计".into()],
        },
        &DrillColTarget::Total,
    )
    .expect("drill literal total");
    assert_eq!(drill_lit.row_count, 1);
    let _ = conn.execute(&format!("DROP TABLE IF EXISTS {tv1}"), []);

    // Drill-down on empty-string column bucket `""` returns ONLY row id=2 (1 row)!
    let (_, _, drill_blank, tv2, _) = materialize_pivot_drill_temp(
        &conn,
        &base_s1,
        &pivot_cfg,
        &DrillRowTarget::Keys {
            values: vec!["华东".into()],
        },
        &DrillColTarget::Value {
            value: String::new(),
        },
    )
    .expect("drill empty bucket");
    assert_eq!(drill_blank.row_count, 1);
    let _ = conn.execute(&format!("DROP TABLE IF EXISTS {tv2}"), []);

    // Iterative pivot retune replaces last pivot step instead of double-pivoting
    let pstate2 = apply_step_to_sheet(
        &conn,
        &s1_id,
        &RecipeStep::Pivot {
            config: PivotConfig {
                col_field: None,
                metrics: vec![PivotMetric {
                    id: "m1".into(),
                    value_field: "revenue".into(),
                    agg_type: PivotAggType::Avg,
                    value_mode: PivotValueMode::Raw,
                }],
                ..pivot_cfg
            },
        },
        true,
    )
    .expect("retune pivot");
    assert_eq!(pstate2.steps.len(), 1);
    assert!(
        pstate2
            .working_sheet_meta
            .headers
            .iter()
            .any(|h| h.starts_with("平均值项:"))
    );

    // Save working pivot as permanent sheet
    let saved = save_source_as_sheet(
        &conn,
        &SaveResultSource::WorkingSteps {
            sheet_id: s1_id.clone(),
        },
        &ds_id,
        "透视表_SalesA",
    )
    .expect("save pivot sheet");
    assert!(saved.pivot_cols.is_none());

    // 2. Compare sheets
    let s2_res = resolve_sheet(&conn, &s2_id, false).expect("s2");
    let (_, cmp_tbl, _, _, cmp_sum) = execute_compare_to_temp(
        &conn,
        &base_s1,
        &s2_res,
        &CompareConfig {
            key_pairs: vec![CompareKeyPair {
                baseline_col: "id".into(),
                target_col: "id".into(),
            }],
            ignore_trim: true,
            ignore_case: false,
        },
    )
    .expect("compare");
    assert_eq!(cmp_sum.modified, Some(1));
    assert_eq!(cmp_sum.added, Some(1));
    assert_eq!(cmp_sum.removed, Some(2));
    assert_eq!(cmp_sum.unchanged, Some(1));
    assert_eq!(cmp_sum.empty_keys, Some(1));
    let _ = conn.execute(&format!("DROP TABLE IF EXISTS {cmp_tbl}"), []);

    // 3. All 4 JOIN types + Union
    for jt in [
        JoinType::Inner,
        JoinType::Left,
        JoinType::Right,
        JoinType::Full,
    ] {
        let (_, jtbl, jmeta, _, _) = execute_join_to_temp(
            &conn,
            &base_s1,
            &s2_res,
            jt,
            &[JoinKeyPair {
                left_col: "id".into(),
                right_col: "id".into(),
            }],
            JoinDuplicateMode::FirstMatch,
        )
        .expect("join");
        if jt == JoinType::Inner {
            assert_eq!(jmeta.row_count, 2); // ids 1 and 3 only (empty key never matches)
        }
        let _ = conn.execute(&format!("DROP TABLE IF EXISTS {jtbl}"), []);
    }

    let (_, utbl, umeta, _, _) =
        execute_union_to_temp(&conn, &[base_s1.clone(), s2_res], true).expect("union");
    assert_eq!(umeta.row_count, 8);
    assert!(umeta.headers.contains(&"数据来源表".to_string()));
    let _ = conn.execute(&format!("DROP TABLE IF EXISTS {utbl}"), []);

    // 4. Chart series & KPI & Search & Kahan Copy Range
    let chart = query_chart_series_from_sheet(
        &conn,
        &base_s1,
        &ChartQueryConfig {
            chart_type: ChartType::Bar,
            bar_stack_mode: None,
            x_field: "region".into(),
            series: vec![ChartSeriesSpec {
                y_field: "revenue".into(),
                render_as: "bar".into(),
                y_axis_index: 0,
                agg: Some(ChartAgg::Sum),
            }],
            max_points: 2000,
        },
    )
    .expect("chart");
    assert_eq!(chart.categories.len(), 3);

    let tasks = TaskRegistry::new();
    let guard = tasks.register(&new_hex_id()).expect("guard");
    let kpis = compute_kpi_metrics(
        &conn,
        &[ReportKpiItem {
            id: "k1".into(),
            label: "总营收".into(),
            sheet_id: s1_id.clone(),
            use_working_steps: Some(false),
            col: "revenue".into(),
            agg: KpiAgg::Sum,
            prefix: Some("¥".into()),
            suffix: None,
        }],
        &guard,
    )
    .expect("kpi");
    assert_eq!(kpis[0].value, Some(500.0));
    assert_eq!(kpis[0].display, "¥500");

    let search = search_in_sheet(
        &conn,
        &base_s1,
        "华东",
        None,
        false,
        false,
        &[],
        &[],
        ValueMode::Raw,
        ValueMode::Raw,
        100,
    )
    .expect("search");
    assert_eq!(search.total_matches, 2);

    let copy = copy_range(
        &conn,
        &base_s1,
        &CellRange {
            r1: 0,
            c1: 3,
            r2: 3,
            c2: 3,
        },
        &[0, 1, 2, 3],
        &[],
        &[],
        ValueMode::Raw,
        true,
        false,
    )
    .expect("copy");
    assert_eq!(copy.stats.sum, 500.0);
    assert!(copy.tsv.unwrap_or_default().starts_with("revenue\r\n"));
    let _ = pstate;
}

// ==================== 6. Sandboxed Typst Vector PDF & Disk-Read Refusal ====================

#[test]
fn sandboxed_typst_pdf_compiles_multipage_cjk_and_blocks_disk_reads() {
    crate::export::pdf_typst::register_bundled_font_dir(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/fonts"),
    );
    // 1. Direct World disk-read refusal check
    let world = SandboxedReportWorld::new("Hello".into(), HashMap::new());
    let passwd_id = RootedPath::new(
        VirtualRoot::Project,
        VirtualPath::new("/etc/passwd").expect("vpath"),
    )
    .intern();
    assert!(matches!(
        world.file(passwd_id),
        Err(FileError::AccessDenied)
    ));
    let win_id = RootedPath::new(
        VirtualRoot::Project,
        VirtualPath::new("/Windows/win.ini").expect("vpath"),
    )
    .intern();
    assert!(matches!(world.file(win_id), Err(FileError::AccessDenied)));

    // 2. Multi-page PDF with Chinese text, vector SVG chart, 120-row repeating table, and XSS/#read payloads
    let mut table_rows = Vec::new();
    for i in 1..=120 {
        table_rows.push(vec![
            format!("ORD-{i:04}"),
            format!("华东大区门店 {i}"),
            format!("{}.50", i * 100),
        ]);
    }
    let mut tables = HashMap::new();
    tables.insert(
        "blk_tbl".to_string(),
        (
            vec!["订单编号".into(), "门店名称".into(), "营收金额".into()],
            table_rows,
            vec![false, false, true],
        ),
    );
    let mut kpis = HashMap::new();
    kpis.insert(
        "k1".to_string(),
        crate::types::KpiMetricResult {
            id: "k1".into(),
            value: Some(726060.0),
            display: "¥726,060".into(),
        },
    );

    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="180" viewBox="0 0 400 180"><script>alert(1)</script><rect x="20" y="30" width="80" height="120" fill="#2563eb"/><rect x="130" y="60" width="80" height="90" fill="#0ea5e9"/></svg>"##;

    let spec = ReportDocumentSpec {
        orientation: PageOrientation::Portrait,
        header_text: Some("表匠 Tablesmith 矢量排版测试".into()),
        show_page_numbers: true,
        heading_font: ReportFontFamily::Sans,
        body_font: ReportFontFamily::Sans,
        blocks: vec![
            ReportBlock::Header {
                id: "h1".into(),
                title: "季度经营分析报告".into(),
                subtitle: Some("纯本地离线矢量排版".into()),
                author: Some("表匠".into()),
                department: Some("财务分析部".into()),
                date: Some("2026-12-01".into()),
                show_divider: Some(true),
            },
            ReportBlock::KpiRow {
                id: "kpi1".into(),
                items: vec![ReportKpiItem {
                    id: "k1".into(),
                    label: "营收总额".into(),
                    sheet_id: "00000000000000000000000000000000".into(),
                    use_working_steps: None,
                    col: "营收金额".into(),
                    agg: KpiAgg::Sum,
                    prefix: Some("¥".into()),
                    suffix: None,
                }],
            },
            ReportBlock::Chart {
                id: "c1".into(),
                title: "区域营收柱状图".into(),
                svg_content: svg.into(),
                aspect_ratio: Some(2.2),
            },
            ReportBlock::MarkdownNotes {
                id: "m1".into(),
                title: Some("安全转义验证".into()),
                markdown: "## 关键结论\n- **营收稳健增长**\n- 恶意载荷：<script>alert(1)</script> 与 #read(\"/etc/passwd\") 必须作为纯文本呈现。".into(),
            },
            ReportBlock::SummaryTable {
                id: "blk_tbl".into(),
                title: "跨页明细表".into(),
                sheet_id: "00000000000000000000000000000000".into(),
                use_working_steps: None,
                cols: vec!["订单编号".into(), "门店名称".into(), "营收金额".into()],
                max_rows: 120,
                value_mode: ValueMode::Raw,
            },
        ],
    };

    let data = CompiledReportData {
        kpi_by_id: kpis,
        tables_by_block_id: tables,
    };

    let (pdf_bytes, pages) = compile_report_to_pdf_bytes(&spec, &data).expect("compile pdf");
    assert!(
        pdf_bytes.starts_with(b"%PDF-"),
        "must emit valid PDF header"
    );
    assert!(
        pages >= 2,
        "120-row table must span >= 2 pages, got {pages}"
    );
}

// ==================== 7. 12 Security Red-Team Payloads (<= 5s Block) ====================

#[test]
fn security_red_team_12_payloads_blocked_under_5s() {
    let tmp = test_temp_dir("redteam");
    let pool = DbPool::open(tmp.join("appdata")).expect("pool");
    let tasks = TaskRegistry::new();

    // Payload 1: ZIP Bomb (.xlsx decompressing > 1 GB) -> MaliciousContent in <= 5s
    {
        let bomb_path = tmp.join("zip_bomb.xlsx");
        let f = fs::File::create(&bomb_path).expect("create bomb");
        let mut zw = ZipWriter::new(f);
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zw.start_file("xl/worksheets/sheet1.xml", opts)
            .expect("entry");
        let zeros = vec![b' '; 1024 * 1024]; // 1 MB of spaces compresses to ~1 KB!
        for _ in 0..600 {
            // 600 MB in single entry exceeds 512 MB per-entry hard limit!
            zw.write_all(&zeros).expect("write");
        }
        zw.finish().expect("finish zip");

        let t0 = Instant::now();
        let err = parse_file_to_sheets(&bomb_path).expect_err("ZIP bomb must fail");
        assert!(t0.elapsed().as_secs_f64() <= 5.0);
        assert_eq!(err.code, AppErrorCode::MaliciousContent);
    }

    // Payload 2: >1,024 columns dynamic-key JSON -> InvalidInput
    {
        let wide_path = tmp.join("wide_1500.json");
        let mut obj = String::from("[{");
        for i in 0..1500 {
            if i > 0 {
                obj.push(',');
            }
            obj.push_str(&format!("\"k_{i}\":{i}"));
        }
        obj.push_str("}]");
        fs::write(&wide_path, obj).expect("write wide json");
        let err = parse_file_to_sheets(&wide_path).expect_err(">1024 cols must fail");
        assert_eq!(err.code, AppErrorCode::InvalidInput);
    }

    // Payload 3: >512 depth nested JSON -> MaliciousContent
    {
        let deep_path = tmp.join("deep_600.json");
        let deep = format!("{}1{}", "[".repeat(600), "]".repeat(600));
        fs::write(&deep_path, deep).expect("write deep json");
        let err = parse_file_to_sheets(&deep_path).expect_err(">512 depth must fail");
        assert_eq!(err.code, AppErrorCode::MaliciousContent);
    }

    // Payload 4: YAML Billion Laughs -> MaliciousContent
    {
        let yaml_path = tmp.join("bomb.yaml");
        fs::write(
            &yaml_path,
            "a: &a [\"x\",\"x\",\"x\",\"x\",\"x\",\"x\",\"x\",\"x\",\"x\",\"x\"]\n\
             b: &b [*a,*a,*a,*a,*a,*a,*a,*a,*a,*a]\n\
             c: &c [*b,*b,*b,*b,*b,*b,*b,*b,*b,*b]\n\
             d: &d [*c,*c,*c,*c,*c,*c,*c,*c,*c,*c]\n\
             e: &e [*d,*d,*d,*d,*d,*d,*d,*d,*d,*d]\n\
             f: &f [*e,*e,*e,*e,*e,*e,*e,*e,*e,*e]\n",
        )
        .expect("write yaml bomb");
        let err = parse_file_to_sheets(&yaml_path).expect_err("YAML bomb must fail");
        assert_eq!(err.code, AppErrorCode::MaliciousContent);
    }

    // Payload 5: XML XXE + internal DTD bomb -> MaliciousContent
    {
        let xxe_path = tmp.join("xxe.xml");
        fs::write(
            &xxe_path,
            r#"<?xml version="1.0"?><!DOCTYPE r [<!ENTITY x SYSTEM "file:///etc/passwd">]><r><row><a>&x;</a></row></r>"#,
        )
        .expect("write xxe");
        let err = parse_file_to_sheets(&xxe_path).expect_err("XXE must fail");
        assert_eq!(err.code, AppErrorCode::MaliciousContent);
    }

    // Payload 5b: Internal DTD XML Billion Laughs entity expansion bomb -> MaliciousContent
    {
        let lol_path = tmp.join("billion_laughs.xml");
        fs::write(
            &lol_path,
            concat!(
                r#"<?xml version="1.0"?><!DOCTYPE lolz ["#,
                r#"<!ENTITY lol "lol">"#,
                r#"<!ENTITY lol1 "&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;">"#,
                r#"<!ENTITY lol2 "&lol1;&lol1;&lol1;&lol1;&lol1;&lol1;&lol1;&lol1;&lol1;&lol1;">"#,
                r#"<!ENTITY lol3 "&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;">"#,
                r#"<!ENTITY lol4 "&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;">"#,
                r#"<!ENTITY lol5 "&lol4;&lol4;&lol4;&lol4;&lol4;&lol4;&lol4;&lol4;&lol4;&lol4;">"#,
                r#"<!ENTITY lol6 "&lol5;&lol5;&lol5;&lol5;&lol5;&lol5;&lol5;&lol5;&lol5;&lol5;">"#,
                r#"]><r><row><a>&lol6;</a></row></r>"#,
            ),
        )
        .expect("write lol xml");
        let t0 = Instant::now();
        let err = parse_file_to_sheets(&lol_path).expect_err("DTD bomb must fail");
        assert!(t0.elapsed().as_secs() <= 5);
        assert_eq!(err.code, AppErrorCode::MaliciousContent);
    }

    // Payload 5c: Encrypted .xlsx from corpus -> EncryptedFile in <= 5s
    {
        let enc_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../sample-data/import-corpus/c23_encrypted.xlsx");
        if enc_path.exists() {
            let t0 = Instant::now();
            let err = parse_file_to_sheets(&enc_path).expect_err("Encrypted file must fail");
            assert!(t0.elapsed().as_secs() <= 5);
            assert_eq!(err.code, AppErrorCode::EncryptedFile);
        }
    }

    // Payload 6: SQL injection column name & Prototype Pollution column names (`__proto__`)
    {
        let sqli_path = tmp.join("sqli_proto.csv");
        fs::write(
            &sqli_path,
            "\"a\"\"; DROP TABLE datasets;--\",__proto__,constructor,prototype\n1,2,3,4\n",
        )
        .expect("write sqli csv");
        let guard = tasks.register(&new_hex_id()).expect("guard");
        let outcome =
            import_file_into_db(&pool, &sqli_path, "sqli", &guard, |_| {}).expect("safe import");
        assert!(matches!(outcome, ImportOutcomePayload::Imported { .. }));
        // Verify `datasets` table is completely intact!
        let conn = pool.read_conn().expect("read conn");
        let cnt: i64 = conn
            .query_row("SELECT COUNT(*) FROM datasets", [], |r| r.get(0))
            .expect("datasets intact");
        assert!(cnt >= 1);
    }

    // Payload 6b: AST Expression SQL/function injection attempts -> ExpressionError
    {
        let (_, sid) = ingest_simple_sheet(
            &pool,
            "AstSec",
            vec!["a"],
            vec![vec!["1"]],
            Vec::new(),
            Vec::new(),
        );
        let conn = pool.read_conn().expect("read conn");
        let sh = resolve_sheet(&conn, &sid, false).expect("resolve");
        for malicious_expr in [
            "1; DROP TABLE datasets",
            "read_csv('/etc/passwd')",
            "SYSTEM('calc.exe')",
            "SLEEP(10)",
        ] {
            let preview = preview_expression_rows(&conn, &sh, malicious_expr, 5);
            assert!(
                !preview.ok,
                "malicious expr must be rejected: {malicious_expr}"
            );
            assert_eq!(
                preview.error.map(|e| e.code),
                Some(AppErrorCode::ExpressionError)
            );
        }
    }

    // Payload 7: PII Masking strictly erases m_ display_text & formula_text
    {
        let (_, sid) = ingest_simple_sheet(
            &pool,
            "Pii",
            vec!["phone"],
            vec![vec!["13812345678"]],
            vec![(0, 0, "138-1234-5678")],
            vec![(0, 0, "\"13812345678\"")],
        );
        let conn = pool.write_lock().expect("write lock");
        let _ = apply_step_to_sheet(
            &conn,
            &sid,
            &RecipeStep::Mask {
                col: "phone".into(),
                strategy: MaskStrategy::Phone,
            },
            false,
        )
        .expect("mask");
        let masked_sheet = resolve_sheet(&conn, &sid, true).expect("masked");
        let page =
            query_page(&conn, &masked_sheet, 0, 10, &[], &[], ValueMode::Excel).expect("page");
        assert_eq!(page.rows[0].cells[0], "138****5678");
        assert!(page.rows[0].display.is_none());
        assert!(page.rows[0].formulas.is_none());
    }

    // Payload 8: Directory-level Symlink/Junction & Dangling File Symlink Escape -> PermissionDenied
    {
        let allowed_dir = tmp.join("allowed");
        let outside_dir = tmp.join("outside");
        fs::create_dir_all(&allowed_dir).expect("mkdir allowed");
        fs::create_dir_all(&outside_dir).expect("mkdir outside");

        #[cfg(windows)]
        {
            // Create NTFS Directory Junction (works without admin privilege on Windows!)
            let junction_path = allowed_dir.join("escape_link");
            let status = std::process::Command::new("cmd")
                .args([
                    "/C",
                    "mklink",
                    "/J",
                    &junction_path.to_string_lossy(),
                    &outside_dir.to_string_lossy(),
                ])
                .status();
            if status.is_ok_and(|s| s.success()) {
                let target = junction_path.join("evil.csv");
                let err = validate_export_target(
                    &target.to_string_lossy(),
                    Some("csv"),
                    std::slice::from_ref(&allowed_dir),
                )
                .expect_err("NTFS junction escape must be blocked");
                assert_eq!(err.code, AppErrorCode::PermissionDenied);
            }
        }

        // Test dangling file-level symlink escape (when OS grants symlink_file privilege)
        #[cfg(windows)]
        {
            let dangling_link = allowed_dir.join("dangling_out.csv");
            let missing_outside = outside_dir.join("never_created_outside.csv");
            if std::os::windows::fs::symlink_file(&missing_outside, &dangling_link).is_ok() {
                let err = validate_export_target(
                    &dangling_link.to_string_lossy(),
                    Some("csv"),
                    std::slice::from_ref(&allowed_dir),
                )
                .expect_err("dangling file symlink must be blocked");
                assert_eq!(err.code, AppErrorCode::PermissionDenied);
                let _ = fs::remove_file(&dangling_link);
            }
        }

        // Also test direct path traversal & UNC share
        let err_trav = validate_export_target(
            &format!("{}\\..\\outside\\evil.csv", allowed_dir.display()),
            Some("csv"),
            std::slice::from_ref(&allowed_dir),
        )
        .expect_err(".. traversal must be blocked");
        assert_eq!(err_trav.code, AppErrorCode::PermissionDenied);

        let err_unc = validate_export_target(
            r"\\evil-server\share\out.csv",
            Some("csv"),
            std::slice::from_ref(&allowed_dir),
        )
        .expect_err("UNC must be blocked");
        assert_eq!(err_unc.code, AppErrorCode::PermissionDenied);
    }

    // Also verify replay_recipe_steps works end-to-end
    {
        let (_, sid) = ingest_simple_sheet(
            &pool,
            "Replay",
            vec!["name", "amt"],
            vec![vec![" A ", "10"], vec![" A ", "10"], vec!["", ""]],
            Vec::new(),
            Vec::new(),
        );
        let conn = pool.write_lock().expect("write lock");
        let st = replay_recipe_steps(
            &conn,
            &sid,
            &[
                RecipeStep::Trim { cols: None },
                RecipeStep::RemoveEmptyRows,
                RecipeStep::Dedupe { cols: None },
            ],
        )
        .expect("replay");
        assert_eq!(st.steps.len(), 3);
        assert_eq!(st.working_sheet_meta.row_count, 1);
    }

    let _ = fs::remove_dir_all(&tmp);
}

// ==================== 8. Planted Health Defects Parity ====================

#[test]
fn health_defects_csv_matches_planted_json_exactly() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let csv_path = manifest_dir
        .join("..")
        .join("sample-data")
        .join("edge-cases")
        .join("health_defects.csv");
    let planted_path = manifest_dir
        .join("..")
        .join("sample-data")
        .join("edge-cases")
        .join("health_defects.planted.json");
    assert!(csv_path.is_file(), "health_defects.csv missing");
    assert!(
        planted_path.is_file(),
        "health_defects.planted.json missing"
    );

    let planted: HashMap<String, Vec<u64>> =
        serde_json::from_str(&fs::read_to_string(&planted_path).expect("read planted json"))
            .expect("parse planted json");

    let pool = DbPool::open_in_memory().expect("pool");
    let tasks = TaskRegistry::new();
    let guard = tasks.register(&new_hex_id()).expect("guard");
    let outcome = import_file_into_db(&pool, &csv_path, "h_imp", &guard, |_| {})
        .expect("import health_defects.csv");
    let sheet_id = match outcome {
        ImportOutcomePayload::Imported { dataset, .. }
        | ImportOutcomePayload::NeedsFormulaBytes { dataset, .. } => {
            dataset.sheets[0].sheet_id.clone()
        }
        ImportOutcomePayload::NeedsFallback { .. } => panic!("unexpected fallback"),
    };

    let conn = pool.read_conn().expect("read conn");
    let sheet = resolve_sheet(&conn, &sheet_id, false).expect("resolve");
    let report = run_health_check_on_sheet(&conn, &sheet, "h_chk", &guard, |_| {})
        .expect("run health check");

    let kind_key = |k: HealthFindingType| -> &'static str {
        match k {
            HealthFindingType::DuplicateKey => "duplicateKey",
            HealthFindingType::MixedDateFormat => "mixedDateFormat",
            HealthFindingType::VariantSpelling => "variantSpelling",
            HealthFindingType::NumberAsText => "numberAsText",
            HealthFindingType::NonNumeric => "nonNumeric",
            HealthFindingType::FormulaError => "formulaError",
            HealthFindingType::Whitespace => "whitespace",
            HealthFindingType::Outlier => "outlier",
            HealthFindingType::Missing => "missing",
            HealthFindingType::DuplicateRow => "duplicateRow",
            HealthFindingType::TypedInFormulaColumn => "typedInFormulaColumn",
        }
    };

    assert_eq!(
        report.findings.len(),
        planted.len(),
        "finding count mismatch: got {:?}",
        report
            .findings
            .iter()
            .map(|f| (
                kind_key(f.kind),
                f.column.clone(),
                f.count,
                f.sample_rows.clone()
            ))
            .collect::<Vec<_>>()
    );

    for (expected_kind, expected_zero_based_rows) in &planted {
        let matching: Vec<&crate::types::HealthFinding> = report
            .findings
            .iter()
            .filter(|f| kind_key(f.kind) == expected_kind.as_str())
            .collect();
        assert!(
            !matching.is_empty(),
            "missing planted defect kind `{expected_kind}`"
        );
        let got_zero_based: Vec<u64> = matching
            .iter()
            .flat_map(|f| f.sample_rows.iter().map(|r| r.saturating_sub(1)))
            .collect();
        for &row0 in expected_zero_based_rows {
            assert!(
                got_zero_based.contains(&row0),
                "defect `{expected_kind}` missing planted 0-based row {row0}; got {:?}",
                got_zero_based
            );
        }
    }
}

// ==================== 9. Excel COM Pivot Oracle Parity ====================

#[test]
fn pivot_matches_excel_com_oracle() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let oracle_path = manifest_dir
        .join("target")
        .join("excel-reference")
        .join("pivot_sales.json");
    let sales_csv = PathBuf::from(r"D:\tmp\excel\sales_detail.csv");
    if !oracle_path.is_file() || !sales_csv.is_file() {
        return;
    }

    #[derive(serde::Deserialize)]
    struct OracleCase {
        name: String,
        grid: Vec<Vec<String>>,
    }
    let cases: Vec<OracleCase> =
        serde_json::from_str(&fs::read_to_string(&oracle_path).expect("read oracle"))
            .expect("parse oracle");

    let pool = DbPool::open_in_memory().expect("pool");
    let tasks = TaskRegistry::new();
    let guard = tasks.register(&new_hex_id()).expect("guard");
    let outcome = import_file_into_db(&pool, &sales_csv, "piv_imp", &guard, |_| {})
        .expect("import sales_detail.csv");
    let sheet_id = match outcome {
        ImportOutcomePayload::Imported { dataset, .. }
        | ImportOutcomePayload::NeedsFormulaBytes { dataset, .. } => {
            dataset.sheets[0].sheet_id.clone()
        }
        ImportOutcomePayload::NeedsFallback { .. } => panic!("unexpected fallback"),
    };

    let find_case = |name: &str| -> &OracleCase {
        cases
            .iter()
            .find(|c| c.name == name)
            .expect("oracle case exists")
    };

    // Case 1: count_channel (row_fields: ["sales_channel"], count of sales_channel)
    {
        let conn = pool.write_lock().expect("write lock");
        let st = apply_step_to_sheet(
            &conn,
            &sheet_id,
            &RecipeStep::Pivot {
                config: PivotConfig {
                    row_fields: vec!["sales_channel".into()],
                    col_field: None,
                    metrics: vec![PivotMetric {
                        id: "m1".into(),
                        value_field: "sales_channel".into(),
                        agg_type: PivotAggType::Count,
                        value_mode: PivotValueMode::Raw,
                    }],
                    pre_filters: None,
                    sort_by: Some(crate::types::PivotSortBy {
                        kind: crate::types::PivotSortKind::RowAsc,
                        metric_id: None,
                    }),
                    show_row_totals: true,
                    show_col_totals: true,
                },
            },
            false,
        )
        .expect("count_channel pivot");
        let page = query_page(
            &conn,
            &resolve_sheet(&conn, &sheet_id, true).expect("resolve"),
            0,
            50,
            &[],
            &[],
            ValueMode::Raw,
        )
        .expect("page");
        let oracle = find_case("count_channel");
        assert_eq!(
            st.working_sheet_meta.row_count as usize,
            oracle.grid.len() - 1
        );
        for (i, o_row) in oracle.grid.iter().skip(1).enumerate() {
            assert_eq!(page.rows[i].cells[0], o_row[0]);
            let got: f64 = page.rows[i].cells[1].parse().expect("num");
            let exp: f64 = o_row[1].parse().expect("exp");
            assert!(
                (got - exp).abs() < 1e-6,
                "count_channel row {i}: {got} vs {exp}"
            );
        }
        reset_all_steps(&conn, &sheet_id).expect("reset");
    }

    // Case 2: avg_units_bu (row: business_unit_id, col: sales_channel, agg: avg units_sold)
    {
        let conn = pool.write_lock().expect("write lock");
        let _ = apply_step_to_sheet(
            &conn,
            &sheet_id,
            &RecipeStep::Pivot {
                config: PivotConfig {
                    row_fields: vec!["business_unit_id".into()],
                    col_field: Some("sales_channel".into()),
                    metrics: vec![PivotMetric {
                        id: "m1".into(),
                        value_field: "units".into(),
                        agg_type: PivotAggType::Avg,
                        value_mode: PivotValueMode::Raw,
                    }],
                    pre_filters: None,
                    sort_by: Some(crate::types::PivotSortBy {
                        kind: crate::types::PivotSortKind::RowAsc,
                        metric_id: None,
                    }),
                    show_row_totals: true,
                    show_col_totals: true,
                },
            },
            false,
        )
        .expect("avg_units_bu pivot");
        let page = query_page(
            &conn,
            &resolve_sheet(&conn, &sheet_id, true).expect("resolve"),
            0,
            50,
            &[],
            &[],
            ValueMode::Raw,
        )
        .expect("page");
        let oracle = find_case("avg_units_bu");
        assert_eq!(page.rows.len(), oracle.grid.len() - 2);
        for (i, o_row) in oracle.grid.iter().skip(2).enumerate() {
            assert_eq!(page.rows[i].cells[0], o_row[0]);
            for (c, exp_s) in o_row.iter().enumerate().skip(1) {
                let got: f64 = page.rows[i].cells[c].parse().expect("num");
                let exp: f64 = exp_s.parse().expect("exp");
                assert!(
                    (got - exp).abs() < 1e-4,
                    "avg_units_bu r={i} c={c}: got {got} vs exp {exp}"
                );
            }
        }
        reset_all_steps(&conn, &sheet_id).expect("reset");
    }

    // Case 3: max_price_region (row: region, agg: max unit_price)
    {
        let conn = pool.write_lock().expect("write lock");
        let _ = apply_step_to_sheet(
            &conn,
            &sheet_id,
            &RecipeStep::Pivot {
                config: PivotConfig {
                    row_fields: vec!["region".into()],
                    col_field: None,
                    metrics: vec![PivotMetric {
                        id: "m1".into(),
                        value_field: "list_price_usd".into(),
                        agg_type: PivotAggType::Max,
                        value_mode: PivotValueMode::Raw,
                    }],
                    pre_filters: None,
                    sort_by: Some(crate::types::PivotSortBy {
                        kind: crate::types::PivotSortKind::RowAsc,
                        metric_id: None,
                    }),
                    show_row_totals: true,
                    show_col_totals: true,
                },
            },
            false,
        )
        .expect("max_price_region");
        let page = query_page(
            &conn,
            &resolve_sheet(&conn, &sheet_id, true).expect("resolve"),
            0,
            50,
            &[],
            &[],
            ValueMode::Raw,
        )
        .expect("page");
        let oracle = find_case("max_price_region");
        for (i, o_row) in oracle.grid.iter().skip(1).enumerate() {
            assert_eq!(page.rows[i].cells[0], o_row[0]);
            let got: f64 = page.rows[i].cells[1].parse().expect("num");
            let exp: f64 = o_row[1].parse().expect("exp");
            assert!((got - exp).abs() < 1e-6);
        }
        reset_all_steps(&conn, &sheet_id).expect("reset");
    }
}

#[test]
fn report_font_selection_serialization_and_rare_gb18030_pdf_compile() {
    // 1. Default enum variant is Sans (黑体), and missing required font fields are strictly rejected
    assert_eq!(ReportFontFamily::default(), ReportFontFamily::Sans);
    let missing_fonts_json = r#"{
        "orientation": "portrait",
        "showPageNumbers": true,
        "blocks": []
    }"#;
    assert!(
        serde_json::from_str::<ReportDocumentSpec>(missing_fonts_json).is_err(),
        "missing headingFont/bodyFont must be rejected without legacy fallback"
    );

    // 2. Explicit serif/sans round-trip serialization
    let explicit_json = r#"{
        "orientation": "landscape",
        "headerText": "字体持久化验证",
        "showPageNumbers": false,
        "headingFont": "serif",
        "bodyFont": "sans",
        "blocks": []
    }"#;
    let parsed_explicit: ReportDocumentSpec =
        serde_json::from_str(explicit_json).expect("deserialize explicit fonts");
    assert_eq!(parsed_explicit.heading_font, ReportFontFamily::Serif);
    assert_eq!(parsed_explicit.body_font, ReportFontFamily::Sans);
    let roundtrip = serde_json::to_value(&parsed_explicit).expect("serialize report spec");
    assert_eq!(roundtrip["headingFont"], "serif");
    assert_eq!(roundtrip["bodyFont"], "sans");

    // 3. Invalid font enum must be rejected
    let invalid_json = r#"{
        "orientation": "portrait",
        "showPageNumbers": true,
        "headingFont": "comic-sans",
        "bodyFont": "sans",
        "blocks": []
    }"#;
    assert!(
        serde_json::from_str::<ReportDocumentSpec>(invalid_json).is_err(),
        "invalid ReportFontFamily enum value must fail validation"
    );

    // 4. Multi-page PDF compilation across Sans, Serif, and Mixed font pairs with GB18030 rare CJK name characters
    crate::export::pdf_typst::register_bundled_font_dir(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/fonts"),
    );
    let rare_names = [
        "朱镕", "陶喆", "王淼", "荀彧", "张翊", "李赟", "赵祺", "刘䶮", "陈堃", "周煊", "林昳",
        "吴龘", "郑㑇", "黄𤧛", "孙𨱇", "马𫘝",
    ];
    let mut table_rows = Vec::with_capacity(120);
    for i in 1..=120 {
        let person = rare_names[(i - 1) % rare_names.len()];
        table_rows.push(vec![
            format!("ORD-{i:04}"),
            format!("{person}（华东{i}店）"),
            format!("{}.75", i * 1250),
        ]);
    }
    let mut tables = HashMap::new();
    tables.insert(
        "blk_font_tbl".to_string(),
        (
            vec!["订单编号".into(), "客户姓名".into(), "签约金额".into()],
            table_rows,
            vec![false, false, true],
        ),
    );
    let mut kpis = HashMap::new();
    kpis.insert(
        "k_font".to_string(),
        crate::types::KpiMetricResult {
            id: "k_font".into(),
            value: Some(1280500.75),
            display: "¥1,280,500.75".into(),
        },
    );
    let data = crate::export::pdf_typst::CompiledReportData {
        kpi_by_id: kpis,
        tables_by_block_id: tables,
    };

    let out_dir = std::env::var_os("TABLESMITH_WRITE_TEST_PDF_DIR").map(PathBuf::from);
    if let Some(ref dir) = out_dir {
        fs::create_dir_all(dir).expect("create pdf verify dir");
    }

    for (tag, heading_font, body_font, svg_font) in [
        (
            "sans",
            ReportFontFamily::Sans,
            ReportFontFamily::Sans,
            "Inter, Noto Sans SC, sans-serif",
        ),
        (
            "serif",
            ReportFontFamily::Serif,
            ReportFontFamily::Serif,
            "Source Serif 4, Noto Serif SC, serif",
        ),
        (
            "mixed",
            ReportFontFamily::Sans,
            ReportFontFamily::Serif,
            "Source Serif 4, Noto Serif SC, serif",
        ),
    ] {
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="460" height="180" viewBox="0 0 460 180"><rect x="24" y="30" width="76" height="110" fill="#2563eb"/><rect x="136" y="55" width="76" height="85" fill="#0ea5e9"/><text x="36" y="162" font-family="{svg_font}" font-size="12" fill="#0f172a">华东大区 East</text><text x="148" y="162" font-family="{svg_font}" font-size="12" fill="#0f172a">华南大区 South</text></svg>"##
        );
        let spec = ReportDocumentSpec {
            orientation: PageOrientation::Portrait,
            header_text: Some("Tablesmith Font Matrix 字体矩阵校验".into()),
            show_page_numbers: true,
            heading_font,
            body_font,
            blocks: vec![
                ReportBlock::Header {
                    id: "h_font".into(),
                    title: "2026 Annual Report 年度经营分析报告".into(),
                    subtitle: Some("GB18030 Rare CJK & Bundled Font Verification".into()),
                    author: Some("张凌霄".into()),
                    department: Some("数据工程部".into()),
                    date: Some("2026-12-12".into()),
                    show_divider: Some(true),
                },
                ReportBlock::KpiRow {
                    id: "kpi_font".into(),
                    items: vec![ReportKpiItem {
                        id: "k_font".into(),
                        label: "总签约金额 Total Value".into(),
                        sheet_id: "00000000000000000000000000000000".into(),
                        use_working_steps: None,
                        col: "签约金额".into(),
                        agg: KpiAgg::Sum,
                        prefix: Some("¥".into()),
                        suffix: None,
                    }],
                },
                ReportBlock::Chart {
                    id: "c_font".into(),
                    title: "大区签约对比 Regional Comparison".into(),
                    svg_content: svg,
                    aspect_ratio: Some(2.4),
                },
                ReportBlock::MarkdownNotes {
                    id: "m_font".into(),
                    title: Some("生僻字人名覆盖校验 Rare CJK Coverage".into()),
                    markdown: "- **人名样本**：朱镕、陶喆、王淼、荀彧、张翊、李赟、赵祺、刘䶮、陈堃、周煊、林昳、吴龘、郑㑇、黄𤧛、孙𨱇、马𫘝\n- *批次流水*：Batch ID `TS-2026-FONT-001`".into(),
                },
                ReportBlock::SummaryTable {
                    id: "blk_font_tbl".into(),
                    title: "跨页签约明细表 Cross-Page Summary".into(),
                    sheet_id: "00000000000000000000000000000000".into(),
                    use_working_steps: None,
                    cols: vec!["订单编号".into(), "客户姓名".into(), "签约金额".into()],
                    max_rows: 120,
                    value_mode: ValueMode::Raw,
                },
            ],
        };

        let (pdf_bytes, pages) =
            crate::export::pdf_typst::compile_report_to_pdf_bytes(&spec, &data)
                .unwrap_or_else(|e| panic!("compile {tag} PDF failed: {e:?}"));
        assert!(pdf_bytes.starts_with(b"%PDF-"), "{tag} PDF header missing");
        assert!(pages >= 3, "{tag} expected >= 3 pages, got {pages}");
        if let Some(ref dir) = out_dir {
            fs::write(dir.join(format!("report-{tag}.pdf")), &pdf_bytes)
                .expect("write verification pdf");
        }
    }
}
