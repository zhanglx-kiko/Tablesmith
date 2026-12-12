"""Mutation check for the raw-value red line (src-tauri/src/import/parity_tests.rs):
apply one corrupting change at a time to src-tauri/src/import/normalize.rs, run
`cargo test --lib --offline raw_values_equal_excel`, restore. Every mutation must
make the suite fail; run after changing the import pipeline:
    python -I scripts/check-raw-value-guard.py
"""
import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
target = ROOT / "src-tauri" / "src" / "import" / "normalize.rs"
original = target.read_bytes()
anchor = "                let raw_text = cell_to_raw_text(cell);"
assert anchor.encode("utf-8") in original, f"anchor not found in {target}"

mutations = {
    "round long decimals to 2 places": (
        "                let raw_text = {\n"
        "                    let t = cell_to_raw_text(cell);\n"
        "                    if let Ok(n) = t.parse::<f64>() {\n"
        "                        if t.contains('.') && t.split('.').nth(1).map(|f| f.len() >= 6).unwrap_or(false) {\n"
        "                            format!(\"{:.2}\", n)\n"
        "                        } else { t }\n"
        "                    } else { t }\n"
        "                };"
    ),
    "trim leading zeros of text": (
        "                let raw_text = {\n"
        "                    let t = cell_to_raw_text(cell);\n"
        "                    if t.len() > 1 && t.starts_with('0') && t.chars().all(|ch| ch.is_ascii_digit()) {\n"
        "                        t.trim_start_matches('0').to_string()\n"
        "                    } else { t }\n"
        "                };"
    ),
    "use display text as raw": (
        "                let raw_text = {\n"
        "                    let fmt_i = cell_formats.get(src_r).and_then(|fr| fr.get(src_c)).copied().unwrap_or(-1);\n"
        "                    let cd = if fmt_i >= 0 { resolved_codes.get(fmt_i as usize).map(String::as_str) } else { None };\n"
        "                    display_text_for_cell(cell, cd, spreadsheet, date1904).unwrap_or_else(|| cell_to_raw_text(cell))\n"
        "                };"
    ),
    "shift dates by one day": (
        "                let raw_text = match cell {\n"
        "                    GridCell::Date { serial: Some(s), .. } => crate::ops::numeric_date::excel_serial_to_text(*s + 1.0, date1904).unwrap_or_default(),\n"
        "                    _ => cell_to_raw_text(cell),\n"
        "                };"
    ),
}

failed_to_catch = []
try:
    for name, replacement in mutations.items():
        mutated = original.replace(anchor.encode("utf-8"), replacement.encode("utf-8"), 1)
        target.write_bytes(mutated)
        r = subprocess.run(
            ["cargo", "test", "--lib", "--offline", "raw_values_equal_excel"],
            cwd=str(ROOT / "src-tauri"),
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
        caught = r.returncode != 0
        print(f"{'CAUGHT ' if caught else 'MISSED '} {name}")
        if not caught:
            failed_to_catch.append(name)
finally:
    target.write_bytes(original)

sys.exit(1 if failed_to_catch else 0)
