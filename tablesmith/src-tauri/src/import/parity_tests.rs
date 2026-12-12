use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::import::numfmt::{format_number, is_date_format};
use crate::import::parse_file_to_sheets;
use crate::ops::numeric_date::{excel_serial_to_text, format_f64_raw};

fn sample_data_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("sample-data")
}

#[derive(Debug, Deserialize)]
struct ExpectedSheet {
    name: String,
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
    #[serde(default)]
    formulas: Option<Vec<Vec<Option<String>>>>,
}

#[derive(Debug, Deserialize)]
struct ExpectedEntry {
    #[serde(default)]
    sheets: Option<Vec<ExpectedSheet>>,
    #[serde(default)]
    error_include: Option<String>,
    #[serde(default)]
    notices_include: Option<Vec<String>>,
}

#[test]
fn import_corpus_23_files_match_expected() {
    let corpus_dir = sample_data_dir().join("import-corpus");
    let expected_raw = std::fs::read_to_string(corpus_dir.join("expected.json"))
        .expect("read import-corpus/expected.json");
    let expected_map: HashMap<String, ExpectedEntry> =
        serde_json::from_str(&expected_raw).expect("parse expected.json");

    assert!(
        expected_map.len() >= 23,
        "expected >= 23 corpus files, got {}",
        expected_map.len()
    );

    let mut failures = Vec::new();

    for (file_name, expect) in &expected_map {
        let path = corpus_dir.join(file_name);
        let start = std::time::Instant::now();
        let outcome = parse_file_to_sheets(&path);
        let elapsed = start.elapsed();
        if elapsed.as_secs_f64() > 5.0 {
            failures.push(format!("{file_name}: exceeded 5s ({elapsed:?})"));
        }

        if let Some(err_sub) = &expect.error_include {
            match outcome {
                Err(err) => {
                    if !err
                        .message
                        .to_ascii_lowercase()
                        .contains(&err_sub.to_ascii_lowercase())
                    {
                        failures.push(format!(
                            "{file_name}: error '{}' did not include '{err_sub}'",
                            err.message
                        ));
                    }
                }
                Ok(_) => failures.push(format!(
                    "{file_name}: expected error containing '{err_sub}', got Ok"
                )),
            }
            continue;
        }

        let parsed = match outcome {
            Ok(Ok(res)) => res,
            Ok(Err(reason)) => {
                failures.push(format!("{file_name}: unexpectedly fell back: {reason}"));
                continue;
            }
            Err(err) => {
                failures.push(format!("{file_name}: unexpected err: {:?}", err));
                continue;
            }
        };

        if let Some(exp_sheets) = &expect.sheets {
            if parsed.sheets.len() != exp_sheets.len() {
                failures.push(format!(
                    "{file_name}: sheet count {} != {}",
                    parsed.sheets.len(),
                    exp_sheets.len()
                ));
                continue;
            }
            for (got, want) in parsed.sheets.iter().zip(exp_sheets.iter()) {
                if got.name != want.name {
                    failures.push(format!(
                        "{file_name}: sheet name '{}' != '{}'",
                        got.name, want.name
                    ));
                }
                if got.headers != want.headers {
                    failures.push(format!(
                        "{file_name}/{}: headers {:?} != {:?}",
                        got.name, got.headers, want.headers
                    ));
                }
                if got.rows != want.rows {
                    failures.push(format!(
                        "{file_name}/{}: rows {:?} != {:?}",
                        got.name, got.rows, want.rows
                    ));
                }
                if let Some(want_formulas) = &want.formulas {
                    let mut got_map: HashMap<(usize, usize), &str> = HashMap::new();
                    for (r, c, f) in &got.formulas {
                        got_map.insert((*r, *c), f.as_str());
                    }
                    for (r, row) in want_formulas.iter().enumerate() {
                        for (c, wf) in row.iter().enumerate() {
                            let gf = got_map.get(&(r, c)).copied();
                            if gf != wf.as_deref() {
                                failures.push(format!(
                                    "{file_name}/{}: formula at ({r},{c}) got {:?} != {:?}",
                                    got.name, gf, wf
                                ));
                            }
                        }
                    }
                }
            }
        }

        if let Some(want_notices) = &expect.notices_include {
            let joined = parsed.notices.join("\n");
            for needle in want_notices {
                if !joined.contains(needle) {
                    failures.push(format!(
                        "{file_name}: notices {:?} missing '{needle}'",
                        parsed.notices
                    ));
                }
            }
        }
    }

    assert!(
        failures.is_empty(),
        "Import corpus mismatches ({}):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[derive(Debug, Deserialize)]
struct ExcelRefFile {
    #[allow(dead_code)]
    file: String,
    sheets: Vec<ExcelRefSheet>,
}

#[derive(Debug, Deserialize)]
struct ExcelRefSheet {
    name: String,
    cells: Vec<(u32, u32, String, String, String, String)>,
}

fn excel_ref_raw_to_expected(raw: &str, fmt: &str, text: &str, typ: &str) -> String {
    match typ {
        "e" => text.to_string(),
        "n" => {
            if let Ok(n) = raw.parse::<f64>() {
                if is_date_format(fmt) && (0.0..2_958_466.0).contains(&n) {
                    excel_serial_to_text(n, false).unwrap_or_else(|| format_f64_raw(n))
                } else {
                    format_f64_raw(n)
                }
            } else {
                raw.to_string()
            }
        }
        "d" => {
            if let Ok(n) = raw.parse::<f64>() {
                excel_serial_to_text(n, false).unwrap_or_else(|| raw.to_string())
            } else {
                raw.to_string()
            }
        }
        "b" => {
            if raw.eq_ignore_ascii_case("true") {
                "TRUE".to_string()
            } else if raw.eq_ignore_ascii_case("false") {
                "FALSE".to_string()
            } else {
                raw.to_string()
            }
        }
        _ => raw.to_string(),
    }
}

#[test]
fn raw_values_equal_excel() {
    let ref_dir = sample_data_dir().join("excel-reference");
    let edge_dir = sample_data_dir().join("edge-cases");

    let pairs = [
        ("number_formats.xlsx", "number_formats.xlsx.json"),
        ("text_whitespace.xlsx", "text_whitespace.xlsx.json"),
        ("builtin_format_ids.xlsx", "builtin_format_ids.xlsx.json"),
        ("number_formats_excel.xls", "number_formats_excel.xls.json"),
        (
            "number_formats_excel.xlsb",
            "number_formats_excel.xlsb.json",
        ),
    ];

    let mut mismatches = Vec::new();
    let mut checked_cells = 0usize;

    for (xlsx_name, json_name) in pairs {
        let xlsx_path = edge_dir.join(xlsx_name);
        let json_path = ref_dir.join(json_name);
        if !xlsx_path.exists() || !json_path.exists() {
            continue;
        }
        let ref_data: ExcelRefFile =
            serde_json::from_str(&std::fs::read_to_string(&json_path).expect("read ref json"))
                .expect("parse ref json");
        let wb = match crate::import::excel::read_binary_workbook(&xlsx_path)
            .expect("read binary edge workbook")
        {
            crate::import::excel::ExcelReadOutcome::Parsed(wb) => wb,
            crate::import::excel::ExcelReadOutcome::NeedsFallback(reason) => {
                panic!("{xlsx_name} fell back unexpectedly: {reason}");
            }
        };

        for raw_sheet in &wb.sheets {
            let Some(ref_sheet) = ref_data.sheets.iter().find(|s| s.name == raw_sheet.name) else {
                continue;
            };
            let mut notes = Vec::new();
            let detailed = crate::import::normalize::normalize_sheet_detailed(
                raw_sheet,
                &mut notes,
                true,
                wb.date1904,
            )
            .expect("normalize detailed");
            let origin_r = raw_sheet.origin[0] as usize;
            let origin_c = raw_sheet.origin[1] as usize;

            // Build exact (excel_r, excel_c) -> normalized raw value map
            let mut got_at: HashMap<(u32, u32), &str> = HashMap::new();
            for tbl in &detailed {
                for (out_r, &src_r) in tbl.source_rows.iter().enumerate() {
                    for (out_c, &src_c) in tbl.source_cols.iter().enumerate() {
                        if let Some(val) = tbl.sheet.rows.get(out_r).and_then(|r| r.get(out_c)) {
                            got_at.insert(
                                ((src_r + origin_r) as u32, (src_c + origin_c) as u32),
                                val.as_str(),
                            );
                        }
                    }
                }
            }

            for (r, c, raw, fmt, text, typ) in &ref_sheet.cells {
                let Some(&got_val) = got_at.get(&(*r, *c)) else {
                    continue;
                };
                let want_val = excel_ref_raw_to_expected(raw, fmt, text, typ);
                checked_cells += 1;
                if got_val != want_val {
                    mismatches.push(format!(
                        "{xlsx_name}/{}: ({r},{c}) raw got '{got_val}' != want '{want_val}' (excel raw='{raw}', typ='{typ}')",
                        ref_sheet.name
                    ));
                }
            }
        }
    }

    let c03 = sample_data_dir()
        .join("import-corpus")
        .join("c03_text_formulas.csv");
    if let Ok(Ok(res)) = parse_file_to_sheets(&c03) {
        assert_eq!(
            res.sheets[0].rows[0][0], "00123",
            "leading zero must survive"
        );
        assert_eq!(
            res.sheets[0].rows[1][0], "0042",
            "leading zero must survive"
        );
    }

    let wb = crate::types::RawWorkbook {
        sheets: vec![crate::types::RawSheet {
            name: "Guard".to_string(),
            hidden: false,
            origin: [0, 0],
            cells: vec![
                vec![
                    crate::types::GridCell::Text("code".to_string()),
                    crate::types::GridCell::Text("amount".to_string()),
                    crate::types::GridCell::Text("dt".to_string()),
                ],
                vec![
                    crate::types::GridCell::Text("00892".to_string()),
                    crate::types::GridCell::Number(28975557.700000003),
                    crate::types::GridCell::Date {
                        date: "2024-01-31".to_string(),
                        serial: Some(45322.0),
                    },
                ],
            ],
            merges: Vec::new(),
            uncached_formulas: 0,
            formats: vec!["$#,##0".to_string(), "yyyy-mm-dd".to_string()],
            cell_formats: vec![vec![-1, -1, -1], vec![-1, 0, 1]],
            formulas: Vec::new(),
        }],
        notices: Vec::new(),
        date1904: false,
        formulas_pending: Some(false),
        recalc_on_open: Some(false),
    };
    let (norm, _) =
        crate::import::normalize::normalize_workbook(&wb, true).expect("normalize guard");
    assert_eq!(norm[0].rows[0][0], "00892", "leading zero preserved");
    assert_eq!(
        norm[0].rows[0][1], "28975557.700000003",
        "long IEEE-754 decimal preserved"
    );
    assert_eq!(
        norm[0].rows[0][2], "2024-01-31",
        "exact Excel date preserved"
    );
    assert!(
        norm[0]
            .display
            .iter()
            .any(|(r, c, d)| *r == 0 && *c == 1 && d == "$28,975,558"),
        "display channel preserves formatted text separately from raw"
    );

    assert!(
        checked_cells > 100,
        "expected >100 Excel ref cells checked, got {checked_cells}"
    );
    assert!(
        mismatches.is_empty(),
        "Raw value mismatches ({}):\n{}",
        mismatches.len(),
        mismatches
            .iter()
            .take(25)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn numfmt_matches_excel_reference_display_text() {
    let ref_dir = sample_data_dir().join("excel-reference");
    let json_path = ref_dir.join("number_formats.xlsx.json");
    if !json_path.exists() {
        return;
    }
    let ref_data: ExcelRefFile =
        serde_json::from_str(&std::fs::read_to_string(&json_path).expect("read ref json"))
            .expect("parse ref json");

    let mut checked = 0usize;
    let mut mismatches = Vec::new();

    for sheet in &ref_data.sheets {
        for (r, c, raw, fmt, text, typ) in &sheet.cells {
            if *r == 0 || *c != 2 || typ != "n" {
                continue;
            }
            let Ok(v) = raw.parse::<f64>() else { continue };
            if fmt == "G/通用格式" || fmt == "General" {
                continue;
            }
            checked += 1;
            let got = format_number(v, fmt, false).unwrap_or_default();
            let norm_got = got.split_whitespace().collect::<Vec<_>>().join(" ");
            let norm_want = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let both_overflow = norm_got.len() >= 4
                && norm_want.len() >= 4
                && norm_got.bytes().all(|b| b == b'#')
                && norm_want.bytes().all(|b| b == b'#');
            if norm_got != norm_want && !both_overflow {
                mismatches.push(format!(
                    "row {r}: val={raw} fmt='{fmt}' got='{norm_got}' != excel='{norm_want}'"
                ));
            }
        }
    }
    assert!(
        checked > 100,
        "expected >100 formatted cells checked, got {checked}"
    );
    assert!(
        mismatches.is_empty(),
        "numfmt mismatches ({}/{checked}):\n{}",
        mismatches.len(),
        mismatches
            .iter()
            .take(30)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
