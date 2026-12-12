use std::io::Write;

use crate::error::AppResult;
use crate::ops::numeric_date::parse_lossless_numeric_literal;
use crate::types::{ColumnProfile, ExportOptions, ValueMode};

// ==================== 1. CSV Streaming Writer ====================

pub fn write_csv_header<W: Write>(
    w: &mut W,
    headers: &[String],
    opts: &ExportOptions,
) -> AppResult<()> {
    if opts.csv_bom.unwrap_or(true) {
        w.write_all(&[0xEF, 0xBB, 0xBF])?;
    }
    let delim = opts.csv_delimiter.as_deref().unwrap_or(",");
    let delim_ch = delim.chars().next().unwrap_or(',');
    let escape_formula = opts.csv_escape_formula_prefix.unwrap_or(false);
    write_csv_row(w, headers, delim_ch, escape_formula)
}

pub fn write_csv_row<W: Write>(
    w: &mut W,
    cells: &[String],
    delim: char,
    escape_formula: bool,
) -> AppResult<()> {
    for (idx, cell) in cells.iter().enumerate() {
        if idx > 0 {
            let mut buf = [0u8; 4];
            w.write_all(delim.encode_utf8(&mut buf).as_bytes())?;
        }
        let owned;
        let val: &str = if escape_formula && starts_with_formula_trigger(cell) {
            owned = format!("'{cell}");
            &owned
        } else {
            cell.as_str()
        };
        let needs_quote = val.contains(delim)
            || val.contains('"')
            || val.contains('\n')
            || val.contains('\r');
        if needs_quote {
            w.write_all(b"\"")?;
            for ch in val.chars() {
                if ch == '"' {
                    w.write_all(b"\"\"")?;
                } else {
                    let mut buf = [0u8; 4];
                    w.write_all(ch.encode_utf8(&mut buf).as_bytes())?;
                }
            }
            w.write_all(b"\"")?;
        } else {
            w.write_all(val.as_bytes())?;
        }
    }
    w.write_all(b"\r\n")?;
    Ok(())
}

fn starts_with_formula_trigger(s: &str) -> bool {
    matches!(s.bytes().next(), Some(b'=' | b'+' | b'-' | b'@'))
}

// ==================== 2. JSON Streaming Writer ====================

pub fn write_json_start<W: Write>(w: &mut W, pretty: bool) -> AppResult<()> {
    if pretty {
        w.write_all(b"[\n")?;
    } else {
        w.write_all(b"[")?;
    }
    Ok(())
}

pub fn write_json_row<W: Write>(
    w: &mut W,
    headers: &[String],
    cells: &[String],
    row_index: u64,
    pretty: bool,
    value_mode: ValueMode,
) -> AppResult<()> {
    if row_index > 0 {
        w.write_all(if pretty { b",\n" } else { b"," })?;
    }
    if pretty {
        w.write_all(b"  {\n")?;
    } else {
        w.write_all(b"{")?;
    }
    for (i, h) in headers.iter().enumerate() {
        if i > 0 {
            w.write_all(if pretty { b",\n" } else { b"," })?;
        }
        if pretty {
            w.write_all(b"    ")?;
        }
        write_json_string(w, h)?;
        w.write_all(if pretty { b": " } else { b":" })?;
        let val = cells.get(i).map(String::as_str).unwrap_or("");
        write_json_cell_value(w, val, value_mode)?;
    }
    if pretty {
        w.write_all(b"\n  }")?;
    } else {
        w.write_all(b"}")?;
    }
    Ok(())
}

pub fn write_json_end<W: Write>(w: &mut W, row_count: u64, pretty: bool) -> AppResult<()> {
    if pretty && row_count > 0 {
        w.write_all(b"\n]\n")?;
    } else if pretty {
        w.write_all(b"]\n")?;
    } else {
        w.write_all(b"]")?;
    }
    Ok(())
}

fn write_json_cell_value<W: Write>(w: &mut W, s: &str, value_mode: ValueMode) -> AppResult<()> {
    if value_mode == ValueMode::Raw {
        if let Some(_n) = parse_lossless_numeric_literal(s) {
            // `s` is already proven lossless decimal literal matching `format_f64_raw` (SDD §4.5 #1)
            w.write_all(s.as_bytes())?;
            return Ok(());
        }
    }
    write_json_string(w, s)
}

fn write_json_string<W: Write>(w: &mut W, s: &str) -> AppResult<()> {
    w.write_all(b"\"")?;
    for ch in s.chars() {
        match ch {
            '"' => w.write_all(b"\\\"")?,
            '\\' => w.write_all(b"\\\\")?,
            '\x08' => w.write_all(b"\\b")?,
            '\x0C' => w.write_all(b"\\f")?,
            '\n' => w.write_all(b"\\n")?,
            '\r' => w.write_all(b"\\r")?,
            '\t' => w.write_all(b"\\t")?,
            c if (c as u32) < 0x20 => {
                write!(w, "\\u{:04x}", c as u32)?;
            }
            c => {
                let mut buf = [0u8; 4];
                w.write_all(c.encode_utf8(&mut buf).as_bytes())?;
            }
        }
    }
    w.write_all(b"\"")?;
    Ok(())
}

// ==================== 3. XML Streaming Writer ====================

pub fn is_valid_xml_ncname(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_alphabetic() || first == '_') {
        return false;
    }
    if name.len() >= 3 && name[..3].eq_ignore_ascii_case("xml") {
        return false;
    }
    chars.all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

pub fn sanitize_xml_tag(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if is_valid_xml_ncname(trimmed) {
        return trimmed.to_string();
    }
    let cleaned: String = trimmed
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .collect();
    if is_valid_xml_ncname(&cleaned) {
        cleaned
    } else {
        fallback.to_string()
    }
}

fn write_xml_escaped<W: Write>(w: &mut W, s: &str) -> AppResult<()> {
    for ch in s.chars() {
        match ch {
            '&' => w.write_all(b"&amp;")?,
            '<' => w.write_all(b"&lt;")?,
            '>' => w.write_all(b"&gt;")?,
            '"' => w.write_all(b"&quot;")?,
            '\'' => w.write_all(b"&apos;")?,
            c if (c as u32) < 0x20 && !matches!(c, '\t' | '\n' | '\r') => {}
            c => {
                let mut buf = [0u8; 4];
                w.write_all(c.encode_utf8(&mut buf).as_bytes())?;
            }
        }
    }
    Ok(())
}

pub fn write_xml_start<W: Write>(w: &mut W, root_tag: &str) -> AppResult<()> {
    writeln!(w, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>")?;
    writeln!(w, "<{root_tag}>")?;
    Ok(())
}

pub fn write_xml_row<W: Write>(
    w: &mut W,
    row_tag: &str,
    headers: &[String],
    cells: &[String],
) -> AppResult<()> {
    writeln!(w, "  <{row_tag}>")?;
    for (i, h) in headers.iter().enumerate() {
        let val = cells.get(i).map(String::as_str).unwrap_or("");
        if is_valid_xml_ncname(h) {
            write!(w, "    <{h}>")?;
            write_xml_escaped(w, val)?;
            writeln!(w, "</{h}>")?;
        } else {
            w.write_all(b"    <Field name=\"")?;
            write_xml_escaped(w, h)?;
            w.write_all(b"\">")?;
            write_xml_escaped(w, val)?;
            w.write_all(b"</Field>\n")?;
        }
    }
    writeln!(w, "  </{row_tag}>")?;
    Ok(())
}

pub fn write_xml_end<W: Write>(w: &mut W, root_tag: &str) -> AppResult<()> {
    writeln!(w, "</{root_tag}>")?;
    Ok(())
}

// ==================== 4. YAML Fidelity Streaming Writer ====================

/// Format a YAML scalar with strict quoting so round-tripping through any YAML 1.1/1.2
/// parser never mutates leading zeros, booleans (`yes`/`no`/`on`/`off`/`true`/`false`),
/// `null`/`~`, ISO dates, numeric strings, or multiline text.
fn write_yaml_scalar<W: Write>(w: &mut W, s: &str) -> AppResult<()> {
    if needs_yaml_quoting(s) {
        write_json_string(w, s)
    } else {
        w.write_all(s.as_bytes())?;
        Ok(())
    }
}

fn needs_yaml_quoting(s: &str) -> bool {
    if s.is_empty() {
        return true;
    }
    if s.starts_with(char::is_whitespace) || s.ends_with(char::is_whitespace) {
        return true;
    }
    let lower = s.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "null"
            | "~"
            | "true"
            | "false"
            | "yes"
            | "no"
            | "on"
            | "off"
            | "y"
            | "n"
            | ".inf"
            | "-.inf"
            | "+.inf"
            | ".nan"
    ) {
        return true;
    }
    // Quote any numeric-like, leading-zero, hex, octal, or date-like string so YAML never coerces it
    let first = s.as_bytes()[0];
    if first.is_ascii_digit()
        || matches!(
            first,
            b'-' | b'+'
                | b'.'
                | b'!'
                | b'&'
                | b'*'
                | b'?'
                | b':'
                | b','
                | b'['
                | b']'
                | b'{'
                | b'}'
                | b'#'
                | b'|'
                | b'>'
                | b'\''
                | b'"'
                | b'%'
                | b'@'
                | b'`'
        )
    {
        return true;
    }
    s.chars().any(|c| {
        matches!(c, ':' | '#' | '\n' | '\r' | '\t' | '"' | '\'' | '\\' | '[' | ']' | '{' | '}')
            || (c as u32) < 0x20
    })
}

pub fn write_yaml_row<W: Write>(w: &mut W, headers: &[String], cells: &[String]) -> AppResult<()> {
    if headers.is_empty() {
        w.write_all(b"- {}\n")?;
        return Ok(());
    }
    for (i, h) in headers.iter().enumerate() {
        w.write_all(if i == 0 { b"- " } else { b"  " })?;
        write_yaml_scalar(w, h)?;
        w.write_all(b": ")?;
        let val = cells.get(i).map(String::as_str).unwrap_or("");
        write_yaml_scalar(w, val)?;
        w.write_all(b"\n")?;
    }
    Ok(())
}

// ==================== 5. SQL DDL + Batched INSERT Writer ====================

fn quote_sql_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn quote_sql_string(val: &str) -> String {
    format!("'{}'", val.replace('\'', "''"))
}

pub fn write_sql_ddl<W: Write>(
    w: &mut W,
    table_name: &str,
    headers: &[String],
    profiles: &[ColumnProfile],
) -> AppResult<()> {
    writeln!(w, "CREATE TABLE {} (", quote_sql_ident(table_name))?;
    for (i, h) in headers.iter().enumerate() {
        let sql_type = match profiles.get(i) {
            Some(ColumnProfile::Number) => "DOUBLE PRECISION",
            _ => "VARCHAR",
        };
        let comma = if i + 1 < headers.len() { "," } else { "" };
        writeln!(w, "  {} {}{}", quote_sql_ident(h), sql_type, comma)?;
    }
    writeln!(w, ");\n")?;
    Ok(())
}

pub fn write_sql_batch<W: Write>(
    w: &mut W,
    table_name: &str,
    headers: &[String],
    profiles: &[ColumnProfile],
    batch_rows: &[Vec<String>],
    empty_as_null: bool,
    value_mode: ValueMode,
) -> AppResult<()> {
    if batch_rows.is_empty() {
        return Ok(());
    }
    let cols: Vec<String> = headers.iter().map(|h| quote_sql_ident(h)).collect();
    writeln!(
        w,
        "INSERT INTO {} ({}) VALUES",
        quote_sql_ident(table_name),
        cols.join(", ")
    )?;
    for (r_idx, row) in batch_rows.iter().enumerate() {
        w.write_all(b"  (")?;
        for (c_idx, _) in headers.iter().enumerate() {
            if c_idx > 0 {
                w.write_all(b", ")?;
            }
            let val = row.get(c_idx).map(String::as_str).unwrap_or("");
            if val.is_empty() && empty_as_null {
                w.write_all(b"NULL")?;
            } else if value_mode == ValueMode::Raw
                && profiles.get(c_idx) == Some(&ColumnProfile::Number)
                && parse_lossless_numeric_literal(val).is_some()
            {
                w.write_all(val.as_bytes())?;
            } else {
                w.write_all(quote_sql_string(val).as_bytes())?;
            }
        }
        let end = if r_idx + 1 < batch_rows.len() {
            "),\n"
        } else {
            ");\n"
        };
        w.write_all(end.as_bytes())?;
    }
    Ok(())
}
