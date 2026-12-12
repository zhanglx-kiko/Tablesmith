use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use rust_xlsxwriter::{Format, Workbook};

use crate::engine::pool::DbPool;
use crate::engine::query_builder::{query_page, search_in_sheet};
use crate::engine::schema::resolve_sheet;
use crate::export::export_report_to_pdf;
use crate::export::pdf_typst::{CompiledReportData, compile_report_to_pdf_bytes};
use crate::import::import_file_into_db;
use crate::ops::compare_join::{execute_compare_to_temp, query_chart_series_from_sheet};
use crate::ops::health::run_health_check_on_sheet;
use crate::ops::pivot::materialize_pivot_drill_temp;
use crate::ops::recipe::{apply_step_to_sheet, reset_all_steps};
use crate::security::new_hex_id;
use crate::tasks::TaskRegistry;
use crate::types::{
    ChartAgg, ChartQueryConfig, ChartSeriesSpec, ChartType, ColumnFilterSpec, ColumnProfile,
    CompareConfig, CompareKeyPair, DrillColTarget, DrillRowTarget, ImportOutcomePayload, KpiAgg,
    PageOrientation, PivotAggType, PivotConfig, PivotMetric, PivotSortBy, PivotSortKind,
    PivotValueMode, RecipeStep, ReportBlock, ReportDocumentSpec, ReportFontFamily, ReportKpiItem,
    SortDirection, SortSpec, ValueMode,
};

const REGIONS: [&str; 4] = ["华东", "华南", "华北", "西南"];
const CHANNELS: [&str; 3] = ["Direct", "Partner", "Marketplace"];
const DEPTS: [&str; 5] = [
    "BU-CLOUD",
    "BU-DATA",
    "BU-ADVISORY",
    "BU-SUPPORT",
    "BU-LEARNING",
];
const TIERS: [&str; 3] = ["Enterprise", "MidMarket", "SMB"];

fn write_synthetic_csv(path: &Path, row_count: usize, amount_offset: f64) {
    let f = File::create(path).expect("create synthetic csv");
    let mut w = BufWriter::with_capacity(1024 * 1024, f);
    writeln!(
        w,
        "order_id,customer_code,batch_no,region,channel,dept,tier,amount,cost,tax,qty,discount,order_date,ship_date,updated_at"
    )
    .expect("header");
    for i in 0..row_count {
        let region = REGIONS[i % REGIONS.len()];
        let channel = CHANNELS[i % CHANNELS.len()];
        let dept = DEPTS[i % DEPTS.len()];
        let tier = TIERS[i % TIERS.len()];
        let amt = ((i % 9_000) as f64) * 1.37 + 100.0 + amount_offset;
        let cost = amt * 0.62;
        let tax = amt * 0.06;
        let qty = (i % 50) + 1;
        let disc = ((i % 20) as f64) * 0.01;
        let m = (i % 12) + 1;
        let d = (i % 28) + 1;
        writeln!(
            w,
            "ORD-{i:08},00{:06},B2026-{:04},{region},{channel},{dept},{tier},{amt:.2},{cost:.2},{tax:.2},{qty},{disc:.2},2026-{m:02}-{d:02},2026-{m:02}-{:02},2026-{m:02}-{d:02} 09:30:00",
            i % 999_999,
            i % 1000,
            (d % 28) + 1,
        )
        .expect("row");
    }
    w.flush().expect("flush");
}

fn write_synthetic_xlsx_50k(path: &Path) {
    let mut wb = Workbook::new();
    let ws = wb
        .add_worksheet_with_constant_memory()
        .expect("constant memory ws");
    let num_fmt = Format::new().set_num_format("#,##0.00");
    let headers = [
        "order_id",
        "customer_code",
        "batch_no",
        "region",
        "channel",
        "dept",
        "tier",
        "amount",
        "cost",
        "tax",
        "qty",
        "discount",
        "order_date",
        "ship_date",
        "updated_at",
    ];
    for (c, h) in headers.iter().enumerate() {
        ws.write_string(0, c as u16, *h).expect("hdr");
    }
    for i in 0..50_000usize {
        let r = (i + 1) as u32;
        let amt = ((i % 9_000) as f64) * 1.37 + 100.0;
        let m = (i % 12) + 1;
        let d = (i % 28) + 1;
        ws.write_string(r, 0, format!("ORD-{i:08}")).expect("c0");
        ws.write_string(r, 1, format!("00{:06}", i % 999_999))
            .expect("c1");
        ws.write_string(r, 2, format!("B2026-{:04}", i % 1000))
            .expect("c2");
        ws.write_string(r, 3, REGIONS[i % REGIONS.len()])
            .expect("c3");
        ws.write_string(r, 4, CHANNELS[i % CHANNELS.len()])
            .expect("c4");
        ws.write_string(r, 5, DEPTS[i % DEPTS.len()]).expect("c5");
        ws.write_string(r, 6, TIERS[i % TIERS.len()]).expect("c6");
        ws.write_number_with_format(r, 7, amt, &num_fmt)
            .expect("c7");
        ws.write_number(r, 8, amt * 0.62).expect("c8");
        ws.write_number(r, 9, amt * 0.06).expect("c9");
        ws.write_number(r, 10, ((i % 50) + 1) as f64).expect("c10");
        ws.write_number(r, 11, ((i % 20) as f64) * 0.01)
            .expect("c11");
        ws.write_string(r, 12, format!("2026-{m:02}-{d:02}"))
            .expect("c12");
        ws.write_string(r, 13, format!("2026-{m:02}-{:02}", (d % 28) + 1))
            .expect("c13");
        ws.write_string(r, 14, format!("2026-{m:02}-{d:02} 09:30:00"))
            .expect("c14");
    }
    wb.save(path).expect("save xlsx");
}

fn sample_chart_svg(title: &str) -> String {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 280" width="640" height="280">
  <rect x="0" y="0" width="640" height="280" fill="#ffffff"/>
  <text x="20" y="26" font-size="14" fill="#0f172a">{title}</text>
  <rect x="60" y="60" width="80" height="170" fill="#2563eb"/>
  <rect x="190" y="95" width="80" height="135" fill="#0ea5e9"/>
  <rect x="320" y="75" width="80" height="155" fill="#10b981"/>
  <rect x="450" y="110" width="80" height="120" fill="#f59e0b"/>
  <line x1="40" y1="230" x2="600" y2="230" stroke="#94a3b8" stroke-width="1"/>
</svg>"##
    )
}

fn unwrap_imported_sheet_id(outcome: ImportOutcomePayload, expected_rows: u64) -> String {
    match outcome {
        ImportOutcomePayload::Imported { dataset, .. }
        | ImportOutcomePayload::NeedsFormulaBytes { dataset, .. } => {
            assert_eq!(dataset.sheets[0].row_count, expected_rows);
            dataset.sheets[0].sheet_id.clone()
        }
        ImportOutcomePayload::NeedsFallback { .. } => panic!("unexpected fallback"),
    }
}

/// Full release-mode backend SLA benchmark covering SRS NFR-01 PERF-02 through PERF-15.
/// Run with:
/// `cargo test --release --lib --offline -j 4 perf_sla_million_row_all_metrics -- --ignored --nocapture`
#[test]
#[ignore]
fn perf_sla_million_row_all_metrics() {
    crate::export::pdf_typst::register_bundled_font_dir(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/fonts"),
    );
    let tmp = std::env::temp_dir().join(format!("ts_perf_sla_{}", new_hex_id()));
    fs::create_dir_all(&tmp).expect("mkdir tmp");
    let export_dir = tmp.join("exports");
    fs::create_dir_all(&export_dir).expect("mkdir exports");

    let csv_100k = tmp.join("synth_100k.csv");
    let csv_1m = tmp.join("synth_1m.csv");
    let xlsx_50k = tmp.join("synth_50k.xlsx");
    let csv_500k_a = tmp.join("synth_500k_a.csv");
    let csv_500k_b = tmp.join("synth_500k_b.csv");

    println!(
        "[SETUP] Synthesizing 100k CSV, 1M CSV (~150MB), 50k XLSX, and 500k x 2 Compare CSVs..."
    );
    let setup_t0 = Instant::now();
    write_synthetic_csv(&csv_100k, 100_000, 0.0);
    write_synthetic_csv(&csv_1m, 1_000_000, 0.0);
    write_synthetic_xlsx_50k(&xlsx_50k);
    write_synthetic_csv(&csv_500k_a, 500_000, 0.0);
    write_synthetic_csv(&csv_500k_b, 500_000, 1.0);
    println!(
        "[SETUP] Done in {:.2}s (1M CSV = {:.1} MB)",
        setup_t0.elapsed().as_secs_f64(),
        fs::metadata(&csv_1m).expect("meta").len() as f64 / (1024.0 * 1024.0)
    );

    let pool = DbPool::open(tmp.join("appdata")).expect("open pool");
    let tasks = Arc::new(TaskRegistry::new());
    let guard = tasks.register("sla_main").expect("guard");

    // PERF-02: 100k x 15 CSV import <= 2.0s
    let t = Instant::now();
    let res_100k =
        import_file_into_db(&pool, &csv_100k, "p02", &guard, |_| {}).expect("import 100k");
    let perf02_ms = t.elapsed().as_secs_f64() * 1000.0;
    let sid_100k = unwrap_imported_sheet_id(res_100k, 100_000);
    println!("PERF-02 (100k CSV import <= 2000ms): {:.1} ms", perf02_ms);

    // PERF-04: 50k x 15 XLSX import <= 3.5s
    let t = Instant::now();
    let res_50k =
        import_file_into_db(&pool, &xlsx_50k, "p04", &guard, |_| {}).expect("import 50k xlsx");
    let perf04_ms = t.elapsed().as_secs_f64() * 1000.0;
    let _sid_50k = unwrap_imported_sheet_id(res_50k, 50_000);
    println!("PERF-04 (50k XLSX import <= 3500ms): {:.1} ms", perf04_ms);

    // PERF-03: 1M x 15 CSV import <= 12.0s
    let t = Instant::now();
    let res_1m = import_file_into_db(&pool, &csv_1m, "p03", &guard, |_| {}).expect("import 1m");
    let perf03_ms = t.elapsed().as_secs_f64() * 1000.0;
    let sid_1m = unwrap_imported_sheet_id(res_1m, 1_000_000);
    println!("PERF-03 (1M CSV import <= 12000ms): {:.1} ms", perf03_ms);

    // PERF-05: 1M-row virtual page query (200 rows at offset 500,000) <= 80ms
    let rconn = pool.read_conn().expect("read conn");
    let sheet_1m = resolve_sheet(&rconn, &sid_1m, false).expect("resolve 1m");
    let t = Instant::now();
    let pg = query_page(
        &rconn,
        &sheet_1m,
        500_000,
        500_200,
        &[],
        &[],
        ValueMode::Raw,
    )
    .expect("page");
    let perf05_ms = t.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(pg.rows.len(), 200);
    println!("PERF-05 (1M page query <= 80ms): {:.1} ms", perf05_ms);

    // PERF-06: 1M-row full-table keyword search <= 800ms
    let t = Instant::now();
    let sr = search_in_sheet(
        &rconn,
        &sheet_1m,
        "ORD-00888888",
        None,
        false,
        false,
        &[],
        &[],
        ValueMode::Raw,
        ValueMode::Raw,
        1000,
    )
    .expect("search");
    let perf06_ms = t.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(sr.total_matches, 1);
    println!("PERF-06 (1M search <= 800ms): {:.1} ms", perf06_ms);

    // PERF-07: 1M-row filter + numeric sort <= 1.5s
    let t = Instant::now();
    let flt = vec![ColumnFilterSpec {
        col_idx: 3,
        kind: ColumnProfile::Text,
        op: None,
        value: None,
        selected_values: Some(vec!["华东".into()]),
    }];
    let srt = vec![SortSpec {
        col_idx: 7,
        direction: SortDirection::Desc,
    }];
    let pg_fs =
        query_page(&rconn, &sheet_1m, 0, 200, &srt, &flt, ValueMode::Raw).expect("filter+sort");
    let perf07_ms = t.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(pg_fs.rows.len(), 200);
    println!("PERF-07 (1M filter+sort <= 1500ms): {:.1} ms", perf07_ms);

    // PERF-12: 1M-row 11-rule read-only health check <= 4.0s
    let t = Instant::now();
    let hr = run_health_check_on_sheet(&rconn, &sheet_1m, "p12", &guard, |_| {}).expect("health");
    let perf12_ms = t.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(hr.total_rows, 1_000_000);
    println!(
        "PERF-12 (1M 11-rule health check <= 4000ms): {:.1} ms",
        perf12_ms
    );

    // PERF-13: 1M-row chart grouped aggregation <= 1.0s
    let t = Instant::now();
    let chart = query_chart_series_from_sheet(
        &rconn,
        &sheet_1m,
        &ChartQueryConfig {
            chart_type: ChartType::Bar,
            bar_stack_mode: None,
            x_field: "dept".into(),
            series: vec![ChartSeriesSpec {
                y_field: "amount".into(),
                render_as: "bar".into(),
                y_axis_index: 0,
                agg: Some(ChartAgg::Sum),
            }],
            max_points: 2000,
        },
    )
    .expect("chart");
    let perf13_ms = t.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(chart.categories.len(), 5);
    println!(
        "PERF-13 (1M chart group agg <= 1000ms): {:.1} ms",
        perf13_ms
    );

    // PERF-08: 1M-row AST expression computed column <= 2.0s
    let perf08_ms = {
        let wconn = pool.write_lock().expect("write lock");
        let t = Instant::now();
        let st = apply_step_to_sheet(
            &wconn,
            &sid_1m,
            &RecipeStep::ComputeExpr {
                new_col: "net_margin".into(),
                expr: r#"IF([amount] > 5000, ROUND(([amount] - [cost]) / [amount] * 100, 2), 0)"#
                    .into(),
            },
            false,
        )
        .expect("ast 1m");
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(st.working_sheet_meta.row_count, 1_000_000);
        reset_all_steps(&wconn, &sid_1m).expect("reset");
        ms
    };
    println!(
        "PERF-08 (1M AST expression col <= 2000ms): {:.1} ms",
        perf08_ms
    );

    // PERF-09 & PERF-10: 1M-row 2-row-dim x col-dim x 3-metric pivot <= 1.5s & drill <= 600ms
    let (perf09_ms, perf10_ms) = {
        let wconn = pool.write_lock().expect("write lock");
        let piv_cfg = PivotConfig {
            row_fields: vec!["region".into(), "dept".into()],
            col_field: Some("channel".into()),
            metrics: vec![
                PivotMetric {
                    id: "m_sum".into(),
                    value_field: "amount".into(),
                    agg_type: PivotAggType::Sum,
                    value_mode: PivotValueMode::Raw,
                },
                PivotMetric {
                    id: "m_avg".into(),
                    value_field: "qty".into(),
                    agg_type: PivotAggType::Avg,
                    value_mode: PivotValueMode::Raw,
                },
                PivotMetric {
                    id: "m_cnt".into(),
                    value_field: "order_id".into(),
                    agg_type: PivotAggType::Count,
                    value_mode: PivotValueMode::Raw,
                },
            ],
            pre_filters: None,
            sort_by: Some(PivotSortBy {
                kind: PivotSortKind::RowAsc,
                metric_id: None,
            }),
            show_row_totals: true,
            show_col_totals: true,
        };
        let t = Instant::now();
        let st = apply_step_to_sheet(
            &wconn,
            &sid_1m,
            &RecipeStep::Pivot {
                config: piv_cfg.clone(),
            },
            false,
        )
        .expect("pivot 1m");
        let ms09 = t.elapsed().as_secs_f64() * 1000.0;
        assert!(st.working_sheet_meta.row_count > 10);

        let src_sheet = resolve_sheet(&wconn, &sid_1m, false).expect("src 1m");
        let t10 = Instant::now();
        let (_, _, drill_meta, _, _) = materialize_pivot_drill_temp(
            &wconn,
            &src_sheet,
            &piv_cfg,
            &DrillRowTarget::Keys {
                values: vec!["华东".into(), "BU-CLOUD".into()],
            },
            &DrillColTarget::Value {
                value: "Direct".into(),
            },
        )
        .expect("drill 1m");
        let ms10 = t10.elapsed().as_secs_f64() * 1000.0;
        assert!(drill_meta.row_count > 0);
        reset_all_steps(&wconn, &sid_1m).expect("reset");
        (ms09, ms10)
    };
    println!(
        "PERF-09 (1M 2x1x3 multi-metric pivot <= 1500ms): {:.1} ms",
        perf09_ms
    );
    println!(
        "PERF-10 (1M pivot Show Details drill <= 600ms): {:.1} ms",
        perf10_ms
    );

    // PERF-11: 500k vs 500k Compare <= 3.5s
    let sid_500k_a = unwrap_imported_sheet_id(
        import_file_into_db(&pool, &csv_500k_a, "imp500a", &guard, |_| {}).expect("import 500k a"),
        500_000,
    );
    let sid_500k_b = unwrap_imported_sheet_id(
        import_file_into_db(&pool, &csv_500k_b, "imp500b", &guard, |_| {}).expect("import 500k b"),
        500_000,
    );
    let perf11_ms = {
        let wconn = pool.write_lock().expect("write lock");
        let base_sh = resolve_sheet(&wconn, &sid_500k_a, false).expect("resolve a");
        let tgt_sh = resolve_sheet(&wconn, &sid_500k_b, false).expect("resolve b");
        let t = Instant::now();
        let (_, _, _, _, summary) = execute_compare_to_temp(
            &wconn,
            &base_sh,
            &tgt_sh,
            &CompareConfig {
                key_pairs: vec![CompareKeyPair {
                    baseline_col: "order_id".into(),
                    target_col: "order_id".into(),
                }],
                ignore_trim: false,
                ignore_case: false,
            },
        )
        .expect("compare 500k vs 500k");
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(summary.modified, Some(500_000));
        ms
    };
    println!(
        "PERF-11 (500k vs 500k Compare <= 3500ms): {:.1} ms",
        perf11_ms
    );

    // PERF-14: 10-page vector PDF (4 SVG charts + 300-row cross-page table) <= 500ms
    let warmup_spec = ReportDocumentSpec {
        orientation: PageOrientation::Portrait,
        header_text: None,
        show_page_numbers: false,
        heading_font: ReportFontFamily::Sans,
        body_font: ReportFontFamily::Sans,
        blocks: vec![ReportBlock::Header {
            id: "w".into(),
            title: "预热".into(),
            subtitle: None,
            author: None,
            department: None,
            date: None,
            show_divider: Some(false),
        }],
    };
    let _ = compile_report_to_pdf_bytes(
        &warmup_spec,
        &CompiledReportData {
            kpi_by_id: HashMap::new(),
            tables_by_block_id: HashMap::new(),
        },
    )
    .expect("warmup pdf");

    let pdf_spec = ReportDocumentSpec {
        orientation: PageOrientation::Portrait,
        header_text: Some("表匠 Tablesmith V1.0.0 — 性能验收报告".into()),
        show_page_numbers: true,
        heading_font: ReportFontFamily::Sans,
        body_font: ReportFontFamily::Sans,
        blocks: vec![
            ReportBlock::Header {
                id: "b_hdr".into(),
                title: "年度全渠道经营分析报告".into(),
                subtitle: Some("覆盖 4 大区域 × 5 业务部门矢量图表与 300 行跨页明细".into()),
                author: Some("财务分析团队".into()),
                department: Some("经营管理部".into()),
                date: Some("2026-12-07".into()),
                show_divider: Some(true),
            },
            ReportBlock::KpiRow {
                id: "b_kpi".into(),
                items: vec![
                    ReportKpiItem {
                        id: "k1".into(),
                        label: "订单总额".into(),
                        sheet_id: sid_100k.clone(),
                        use_working_steps: Some(false),
                        col: "amount".into(),
                        agg: KpiAgg::Sum,
                        prefix: Some("¥".into()),
                        suffix: None,
                    },
                    ReportKpiItem {
                        id: "k2".into(),
                        label: "总订单笔数".into(),
                        sheet_id: sid_100k.clone(),
                        use_working_steps: Some(false),
                        col: "order_id".into(),
                        agg: KpiAgg::Count,
                        prefix: None,
                        suffix: Some("笔".into()),
                    },
                ],
            },
            ReportBlock::Chart {
                id: "b_c1".into(),
                title: "图 1：各区域销售额分布".into(),
                svg_content: sample_chart_svg("Regional Revenue"),
                aspect_ratio: Some(2.2),
            },
            ReportBlock::PageBreak {
                id: "b_pb0".into(),
            },
            ReportBlock::Chart {
                id: "b_c2".into(),
                title: "图 2：渠道订单结构".into(),
                svg_content: sample_chart_svg("Channel Mix"),
                aspect_ratio: Some(2.2),
            },
            ReportBlock::PageBreak {
                id: "b_pb1".into(),
            },
            ReportBlock::Chart {
                id: "b_c3".into(),
                title: "图 3：业务部门盈利趋势".into(),
                svg_content: sample_chart_svg("BU Margin"),
                aspect_ratio: Some(2.2),
            },
            ReportBlock::PageBreak {
                id: "b_pb2".into(),
            },
            ReportBlock::Chart {
                id: "b_c4".into(),
                title: "图 4：客户层级贡献".into(),
                svg_content: sample_chart_svg("Tier Breakdown"),
                aspect_ratio: Some(2.2),
            },
            ReportBlock::MarkdownNotes {
                id: "b_md".into(),
                title: Some("核心经营结论".into()),
                markdown: "## 业绩亮点\n- **华东与华南**保持稳健增长。\n- 跨页摘要表在每一续页自动重复表头。".into(),
            },
            ReportBlock::SummaryTable {
                id: "b_tbl".into(),
                title: "前 300 行订单明细摘要表".into(),
                sheet_id: sid_100k,
                use_working_steps: Some(false),
                cols: vec![
                    "order_id".into(),
                    "region".into(),
                    "channel".into(),
                    "dept".into(),
                    "amount".into(),
                    "order_date".into(),
                ],
                max_rows: 300,
                value_mode: ValueMode::Raw,
            },
        ],
    };
    let pdf_target = export_dir.join("perf14_10page.pdf");
    let t = Instant::now();
    let pdf_res = export_report_to_pdf(
        &rconn,
        &pdf_spec,
        Some(&pdf_target.to_string_lossy()),
        false,
        &pool.tmp_dir,
        std::slice::from_ref(&export_dir),
        "p14",
        &guard,
        |_| {},
    )
    .expect("export pdf");
    let perf14_ms = t.elapsed().as_secs_f64() * 1000.0;
    let pdf_size = fs::metadata(&pdf_res.saved_path).expect("pdf file").len();
    assert!(
        pdf_res.page_count >= 10,
        "expected >=10 pages, got {}",
        pdf_res.page_count
    );
    println!(
        "PERF-14 ({}-page 4-SVG + 300-row vector PDF <= 500ms): {:.1} ms ({} bytes)",
        pdf_res.page_count, perf14_ms, pdf_size
    );

    // PERF-15: Task cancellation <= 300ms (real DuckDB InterruptHandle on multi-second non-short-circuitable query)
    let cancel_conn = pool.read_conn().expect("cancel conn");
    let cancel_tid = "perf15_cancel";
    let cancel_guard = tasks
        .register_with_interrupt(cancel_tid, Some(cancel_conn.interrupt_handle()))
        .expect("register cancel");
    // 1,000,000 rows CROSS JOIN range(500) = 500,000,000 streaming tuples with coupled
    // transcendental math `sin(a.n_7 + b.k) + cos(a.n_8 + b.k) + atan(a.n_9 + b.k)`:
    // - No WHERE filter to push down, no LIMIT to stop early, non-separable across `a` and `b`
    // - Runs ~8-15 seconds uninterrupted in Release mode while checking DuckDB InterruptState every vector batch
    let unoptimizable_heavy_sql = format!(
        "SELECT SUM(sin(COALESCE(a.n_7, 1.0) + CAST(b.k AS DOUBLE)) + cos(COALESCE(a.n_8, 1.0) + CAST(b.k AS DOUBLE)) + atan(COALESCE(a.n_9, 1.0) + CAST(b.k AS DOUBLE))) FROM {} a CROSS JOIN range(500) b(k)",
        sheet_1m.physical_table
    );
    let start_barrier = Arc::new(std::sync::Barrier::new(2));
    let barrier_bg = start_barrier.clone();
    let tasks_bg = tasks.clone();
    let cancel_handle = thread::spawn(move || {
        barrier_bg.wait();
        // Let DuckDB enter active multi-threaded vectorized execution for 250ms before cancelling
        thread::sleep(Duration::from_millis(250));
        let t_cancel = Instant::now();
        assert!(
            tasks_bg.cancel(cancel_tid),
            "cancel_task must hit active task"
        );
        t_cancel
    });
    start_barrier.wait();
    let t_query_start = Instant::now();
    let heavy_res: Result<Option<f64>, duckdb::Error> =
        cancel_conn.query_row(&unoptimizable_heavy_sql, [], |r| r.get(0));
    let t_returned = Instant::now();
    let total_query_ms = t_query_start.elapsed().as_secs_f64() * 1000.0;
    let t_cancel = cancel_handle.join().expect("join cancel thread");

    let err = heavy_res.expect_err(
        "PERF-15 query completed normally instead of being interrupted; query was not heavy enough",
    );
    let err_msg = err.to_string();
    assert!(
        err_msg.to_ascii_lowercase().contains("interrupt"),
        "expected DuckDB interrupted error, got: {err_msg}"
    );
    assert!(
        cancel_guard.is_cancelled(),
        "cancellation token must be set"
    );
    assert!(
        t_returned >= t_cancel,
        "query returned ({total_query_ms:.1}ms) before cancel was issued!"
    );
    let perf15_ms = t_returned.duration_since(t_cancel).as_secs_f64() * 1000.0;
    drop(cancel_guard);
    println!(
        "PERF-15 (cancel_task -> interrupted query return <= 300ms): {:.2} ms (query ran {:.1} ms total, err=\"{}\")",
        perf15_ms,
        total_query_ms,
        err_msg.lines().next().unwrap_or(&err_msg)
    );

    // Assert every single backend SLA gate!
    assert!(
        perf02_ms <= 2000.0,
        "PERF-02 failed: {perf02_ms:.1}ms > 2000ms"
    );
    assert!(
        perf03_ms <= 12000.0,
        "PERF-03 failed: {perf03_ms:.1}ms > 12000ms"
    );
    assert!(
        perf04_ms <= 3500.0,
        "PERF-04 failed: {perf04_ms:.1}ms > 3500ms"
    );
    assert!(perf05_ms <= 80.0, "PERF-05 failed: {perf05_ms:.1}ms > 80ms");
    assert!(
        perf06_ms <= 800.0,
        "PERF-06 failed: {perf06_ms:.1}ms > 800ms"
    );
    assert!(
        perf07_ms <= 1500.0,
        "PERF-07 failed: {perf07_ms:.1}ms > 1500ms"
    );
    assert!(
        perf08_ms <= 2000.0,
        "PERF-08 failed: {perf08_ms:.1}ms > 2000ms"
    );
    assert!(
        perf09_ms <= 1500.0,
        "PERF-09 failed: {perf09_ms:.1}ms > 1500ms"
    );
    assert!(
        perf10_ms <= 600.0,
        "PERF-10 failed: {perf10_ms:.1}ms > 600ms"
    );
    assert!(
        perf11_ms <= 3500.0,
        "PERF-11 failed: {perf11_ms:.1}ms > 3500ms"
    );
    assert!(
        perf12_ms <= 4000.0,
        "PERF-12 failed: {perf12_ms:.1}ms > 4000ms"
    );
    assert!(
        perf13_ms <= 1000.0,
        "PERF-13 failed: {perf13_ms:.1}ms > 1000ms"
    );
    assert!(
        perf14_ms <= 500.0,
        "PERF-14 failed: {perf14_ms:.1}ms > 500ms"
    );
    assert!(
        perf15_ms <= 300.0,
        "PERF-15 failed: {perf15_ms:.1}ms > 300ms"
    );

    drop(rconn);
    drop(pool);
    let _ = fs::remove_dir_all(&tmp);
}
