use std::collections::{HashMap, HashSet};

use crate::engine::ingest::NormalizedSheet;
use crate::engine::schema::{MAX_COLUMNS, MAX_ROWS};
use crate::error::{AppError, AppResult};
use crate::import::normalize::unique_headers;

pub const MAX_JSON_DEPTH: usize = 512;
const FLATTEN_DEPTH: usize = 4;
const SEARCH_DEPTH: usize = 4;
pub const META_SHEET_NAME: &str = "元信息";

/// Lossless JSON value tree: numbers keep their verbatim source literal text (`1.50`,
/// `12345678901234567890`, `9007199254740993`, `1e400`, `-0`), and objects preserve key order.
#[derive(Debug, Clone)]
pub enum JsonVal {
    Null,
    Bool(bool),
    Number(String),
    Str(String),
    Array(Vec<JsonVal>),
    Object(Vec<(String, JsonVal)>),
}

fn line_col(text: &str, byte_offset: usize) -> (usize, usize) {
    let mut line = 1usize;
    let mut line_start = 0usize;
    let limit = byte_offset.min(text.len());
    for (idx, b) in text.as_bytes()[..limit].iter().enumerate() {
        if *b == b'\n' {
            line += 1;
            line_start = idx + 1;
        }
    }
    let col = text[line_start..limit].chars().count() + 1;
    (line, col)
}

enum Frame {
    Array(Vec<JsonVal>),
    Object {
        entries: Vec<(String, JsonVal)>,
        index_by_key: HashMap<String, usize>,
        pending_key: Option<String>,
    },
}

/// Iterative (non-recursive) state-machine JSON parser enforcing `MAX_JSON_DEPTH = 512`,
/// preserving verbatim numeric literals and object key order with zero stack-overflow risk.
pub fn parse_json_lossless(text: &str) -> AppResult<JsonVal> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    let fail = |pos: usize, msg: &str| -> AppError {
        let (l, c) = line_col(text, pos);
        AppError::invalid_input(format!("JSON 解析失败（第 {l} 行，第 {c} 列）：{msg}"))
    };

    let skip_ws = |idx: &mut usize| {
        while *idx < len && matches!(bytes[*idx], b' ' | b'\t' | b'\r' | b'\n') {
            *idx += 1;
        }
    };

    let parse_str = |idx: &mut usize| -> AppResult<String> {
        let start_pos = *idx;
        if *idx >= len || bytes[*idx] != b'"' {
            return Err(fail(start_pos, "期望双引号字符串"));
        }
        *idx += 1;
        let mut out = String::new();
        let mut run_start = *idx;
        while *idx < len {
            let b = bytes[*idx];
            if b == b'"' {
                out.push_str(&text[run_start..*idx]);
                *idx += 1;
                return Ok(out);
            }
            if b < 0x20 {
                return Err(fail(*idx, "字符串包含未转义的控制字符"));
            }
            if b == b'\\' {
                out.push_str(&text[run_start..*idx]);
                *idx += 1;
                if *idx >= len {
                    return Err(fail(*idx, "字符串缺少闭合引号"));
                }
                match bytes[*idx] {
                    b'"' => {
                        out.push('"');
                        *idx += 1;
                    }
                    b'\\' => {
                        out.push('\\');
                        *idx += 1;
                    }
                    b'/' => {
                        out.push('/');
                        *idx += 1;
                    }
                    b'b' => {
                        out.push('\u{0008}');
                        *idx += 1;
                    }
                    b'f' => {
                        out.push('\u{000C}');
                        *idx += 1;
                    }
                    b'n' => {
                        out.push('\n');
                        *idx += 1;
                    }
                    b'r' => {
                        out.push('\r');
                        *idx += 1;
                    }
                    b't' => {
                        out.push('\t');
                        *idx += 1;
                    }
                    b'u' => {
                        if *idx + 5 > len {
                            return Err(fail(*idx, "无效的 Unicode 转义序列"));
                        }
                        let hex = &text[*idx + 1..*idx + 5];
                        let code = u16::from_str_radix(hex, 16)
                            .map_err(|_| fail(*idx, "无效的 Unicode 转义序列"))?;
                        *idx += 5;
                        // Handle UTF-16 surrogate pairs (`\uD83D\uDE00`)
                        if (0xD800..=0xDBFF).contains(&code)
                            && *idx + 6 <= len
                            && bytes[*idx] == b'\\'
                            && bytes[*idx + 1] == b'u'
                        {
                            let low_hex = &text[*idx + 2..*idx + 6];
                            if let Ok(low) = u16::from_str_radix(low_hex, 16)
                                && (0xDC00..=0xDFFF).contains(&low)
                            {
                                let cp = 0x10000
                                    + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                if let Some(ch) = char::from_u32(cp) {
                                    out.push(ch);
                                    *idx += 6;
                                    run_start = *idx;
                                    continue;
                                }
                            }
                        }
                        out.push(char::from_u32(code as u32).unwrap_or('\u{FFFD}'));
                    }
                    _ => return Err(fail(*idx, "无效的转义字符")),
                }
                run_start = *idx;
                continue;
            }
            *idx += 1;
        }
        Err(fail(start_pos, "缺少闭合引号"))
    };

    let parse_number = |idx: &mut usize| -> AppResult<String> {
        let start = *idx;
        if *idx < len && bytes[*idx] == b'-' {
            *idx += 1;
        }
        if *idx >= len {
            return Err(fail(start, "无效的数字字面量"));
        }
        if bytes[*idx] == b'0' {
            *idx += 1;
        } else if bytes[*idx].is_ascii_digit() {
            while *idx < len && bytes[*idx].is_ascii_digit() {
                *idx += 1;
            }
        } else {
            return Err(fail(start, "无效的数字字面量"));
        }
        if *idx < len && bytes[*idx] == b'.' {
            *idx += 1;
            let frac_start = *idx;
            while *idx < len && bytes[*idx].is_ascii_digit() {
                *idx += 1;
            }
            if *idx == frac_start {
                return Err(fail(*idx, "小数点后缺少数字"));
            }
        }
        if *idx < len && (bytes[*idx] == b'e' || bytes[*idx] == b'E') {
            *idx += 1;
            if *idx < len && (bytes[*idx] == b'+' || bytes[*idx] == b'-') {
                *idx += 1;
            }
            let exp_start = *idx;
            while *idx < len && bytes[*idx].is_ascii_digit() {
                *idx += 1;
            }
            if *idx == exp_start {
                return Err(fail(*idx, "科学计数法指数缺少数字"));
            }
        }
        Ok(text[start..*idx].to_string())
    };

    let mut stack: Vec<Frame> = Vec::new();
    let mut expecting_value = true;
    let mut root_value: Option<JsonVal> = None;

    loop {
        skip_ws(&mut i);
        if expecting_value {
            if i >= len {
                return Err(fail(i, "JSON 内容意外结束"));
            }
            let b = bytes[i];
            let completed_val = match b {
                b'{' => {
                    if stack.len() >= MAX_JSON_DEPTH {
                        return Err(AppError::malicious(format!(
                            "JSON 嵌套超过 {MAX_JSON_DEPTH} 层安全上限"
                        )));
                    }
                    i += 1;
                    skip_ws(&mut i);
                    if i < len && bytes[i] == b'}' {
                        i += 1;
                        Some(JsonVal::Object(Vec::new()))
                    } else {
                        let key = parse_str(&mut i)?;
                        skip_ws(&mut i);
                        if i >= len || bytes[i] != b':' {
                            return Err(fail(i, "键名后期望冒号"));
                        }
                        i += 1;
                        stack.push(Frame::Object {
                            entries: Vec::new(),
                            index_by_key: HashMap::new(),
                            pending_key: Some(key),
                        });
                        None
                    }
                }
                b'[' => {
                    if stack.len() >= MAX_JSON_DEPTH {
                        return Err(AppError::malicious(format!(
                            "JSON 嵌套超过 {MAX_JSON_DEPTH} 层安全上限"
                        )));
                    }
                    i += 1;
                    skip_ws(&mut i);
                    if i < len && bytes[i] == b']' {
                        i += 1;
                        Some(JsonVal::Array(Vec::new()))
                    } else {
                        stack.push(Frame::Array(Vec::new()));
                        None
                    }
                }
                b'"' => Some(JsonVal::Str(parse_str(&mut i)?)),
                b't' => {
                    if text[i..].starts_with("true") {
                        i += 4;
                        Some(JsonVal::Bool(true))
                    } else {
                        return Err(fail(i, "无法识别的关键字"));
                    }
                }
                b'f' => {
                    if text[i..].starts_with("false") {
                        i += 5;
                        Some(JsonVal::Bool(false))
                    } else {
                        return Err(fail(i, "无法识别的关键字"));
                    }
                }
                b'n' => {
                    if text[i..].starts_with("null") {
                        i += 4;
                        Some(JsonVal::Null)
                    } else {
                        return Err(fail(i, "无法识别的关键字"));
                    }
                }
                b'-' | b'0'..=b'9' => Some(JsonVal::Number(parse_number(&mut i)?)),
                _ => return Err(fail(i, "无法识别的字符")),
            };

            if let Some(val) = completed_val {
                if let Some(frame) = stack.last_mut() {
                    match frame {
                        Frame::Array(arr) => arr.push(val),
                        Frame::Object {
                            entries,
                            index_by_key,
                            pending_key,
                        } => {
                            let k = pending_key.take().unwrap_or_default();
                            if let Some(&pos) = index_by_key.get(&k) {
                                entries[pos].1 = val;
                            } else {
                                index_by_key.insert(k.clone(), entries.len());
                                entries.push((k, val));
                            }
                        }
                    }
                    expecting_value = false;
                } else {
                    root_value = Some(val);
                    break;
                }
            }
        } else {
            // We just pushed a value into the top frame; expect `,` or closing delimiter
            if i >= len {
                return Err(fail(i, "JSON 括号未闭合"));
            }
            match stack.last_mut() {
                Some(Frame::Array(_)) => match bytes[i] {
                    b',' => {
                        i += 1;
                        expecting_value = true;
                    }
                    b']' => {
                        i += 1;
                        let completed = match stack.pop() {
                            Some(Frame::Array(arr)) => JsonVal::Array(arr),
                            _ => unreachable!(),
                        };
                        if let Some(parent) = stack.last_mut() {
                            match parent {
                                Frame::Array(arr) => arr.push(completed),
                                Frame::Object {
                                    entries,
                                    index_by_key,
                                    pending_key,
                                } => {
                                    let k = pending_key.take().unwrap_or_default();
                                    if let Some(&pos) = index_by_key.get(&k) {
                                        entries[pos].1 = completed;
                                    } else {
                                        index_by_key.insert(k.clone(), entries.len());
                                        entries.push((k, completed));
                                    }
                                }
                            }
                        } else {
                            root_value = Some(completed);
                            break;
                        }
                    }
                    _ => return Err(fail(i, "期望逗号或右方括号")),
                },
                Some(Frame::Object { pending_key, .. }) => match bytes[i] {
                    b',' => {
                        i += 1;
                        skip_ws(&mut i);
                        let key = parse_str(&mut i)?;
                        skip_ws(&mut i);
                        if i >= len || bytes[i] != b':' {
                            return Err(fail(i, "键名后期望冒号"));
                        }
                        i += 1;
                        *pending_key = Some(key);
                        expecting_value = true;
                    }
                    b'}' => {
                        i += 1;
                        let completed = match stack.pop() {
                            Some(Frame::Object { entries, .. }) => JsonVal::Object(entries),
                            _ => unreachable!(),
                        };
                        if let Some(parent) = stack.last_mut() {
                            match parent {
                                Frame::Array(arr) => arr.push(completed),
                                Frame::Object {
                                    entries,
                                    index_by_key,
                                    pending_key,
                                } => {
                                    let k = pending_key.take().unwrap_or_default();
                                    if let Some(&pos) = index_by_key.get(&k) {
                                        entries[pos].1 = completed;
                                    } else {
                                        index_by_key.insert(k.clone(), entries.len());
                                        entries.push((k, completed));
                                    }
                                }
                            }
                        } else {
                            root_value = Some(completed);
                            break;
                        }
                    }
                    _ => return Err(fail(i, "期望逗号或右花括号")),
                },
                None => break,
            }
        }
    }

    skip_ws(&mut i);
    if i < len {
        return Err(fail(i, "JSON 值之后存在多余内容"));
    }

    root_value.ok_or_else(|| fail(i, "JSON 内容为空"))
}

pub fn json_val_to_compact_json(v: &JsonVal) -> String {
    match v {
        JsonVal::Null => "null".to_string(),
        JsonVal::Bool(b) => if *b { "true" } else { "false" }.to_string(),
        JsonVal::Number(s) => s.clone(),
        JsonVal::Str(s) => serde_json::to_string(s).unwrap_or_else(|_| format!("\"{s}\"")),
        JsonVal::Array(arr) => {
            let parts: Vec<String> = arr.iter().map(json_val_to_compact_json).collect();
            format!("[{}]", parts.join(","))
        }
        JsonVal::Object(entries) => {
            let parts: Vec<String> = entries
                .iter()
                .map(|(k, val)| {
                    let ks = serde_json::to_string(k).unwrap_or_else(|_| format!("\"{k}\""));
                    format!("{ks}:{}", json_val_to_compact_json(val))
                })
                .collect();
            format!("{{{}}}", parts.join(","))
        }
    }
}

fn value_text(v: &JsonVal) -> String {
    match v {
        JsonVal::Null => String::new(),
        JsonVal::Bool(b) => if *b { "true" } else { "false" }.to_string(),
        JsonVal::Number(s) => s.clone(),
        JsonVal::Str(s) => s.clone(),
        JsonVal::Array(arr) => {
            if arr
                .iter()
                .all(|x| !matches!(x, JsonVal::Object(_) | JsonVal::Array(_)))
            {
                arr.iter().map(value_text).collect::<Vec<_>>().join(", ")
            } else {
                json_val_to_compact_json(v)
            }
        }
        JsonVal::Object(_) => json_val_to_compact_json(v),
    }
}

fn is_record_array(v: &JsonVal) -> bool {
    match v {
        JsonVal::Array(arr) if !arr.is_empty() => {
            let objs = arr
                .iter()
                .filter(|x| matches!(x, JsonVal::Object(_)))
                .count();
            (objs as f64 / arr.len() as f64) >= 0.5
        }
        _ => false,
    }
}

fn flatten_into(
    target: &mut Vec<(Vec<String>, String)>,
    seen_keys: &mut HashMap<Vec<String>, usize>,
    value: &JsonVal,
    path: &mut Vec<String>,
    depth: usize,
) {
    if let JsonVal::Object(entries) = value
        && depth < FLATTEN_DEPTH
        && !entries.is_empty()
    {
        for (k, child) in entries {
            path.push(k.clone());
            flatten_into(target, seen_keys, child, path, depth + 1);
            path.pop();
        }
        return;
    }
    let key = if path.is_empty() {
        vec!["值".to_string()]
    } else {
        path.clone()
    };
    let text = value_text(value);
    if let Some(&pos) = seen_keys.get(&key) {
        target[pos].1 = text;
    } else {
        seen_keys.insert(key.clone(), target.len());
        target.push((key, text));
    }
}

fn records_to_sheet(name: String, items: &[JsonVal]) -> AppResult<NormalizedSheet> {
    if items.len() as u64 > MAX_ROWS {
        return Err(AppError::invalid_input(format!(
            "工作表「{name}」行数（{}）超过 {MAX_ROWS} 行安全上限",
            items.len()
        )));
    }
    let mut columns: Vec<Vec<String>> = Vec::new();
    let mut col_idx_map: HashMap<Vec<String>, usize> = HashMap::new();
    let mut flat_rows: Vec<Vec<(usize, String)>> = Vec::with_capacity(items.len());

    for item in items {
        let mut pairs = Vec::new();
        let mut seen = HashMap::new();
        let mut path = Vec::new();
        flatten_into(&mut pairs, &mut seen, item, &mut path, 0);

        let mut indexed = Vec::with_capacity(pairs.len());
        for (path_key, val) in pairs {
            let idx = if let Some(&existing) = col_idx_map.get(&path_key) {
                existing
            } else {
                if columns.len() >= MAX_COLUMNS {
                    return Err(AppError::invalid_input(format!(
                        "工作表「{name}」展开列数超过 {MAX_COLUMNS} 列安全上限"
                    )));
                }
                let next = columns.len();
                col_idx_map.insert(path_key.clone(), next);
                columns.push(path_key);
                next
            };
            indexed.push((idx, val));
        }
        flat_rows.push(indexed);
    }

    let raw_headers: Vec<String> = columns.into_iter().map(|p| p.join(".")).collect();
    let headers = unique_headers(raw_headers);
    let col_count = headers.len();

    let mut rows = Vec::with_capacity(flat_rows.len());
    for indexed in flat_rows {
        let mut row = vec![String::new(); col_count];
        for (c, v) in indexed {
            if c < col_count {
                row[c] = v;
            }
        }
        rows.push(row);
    }

    Ok(NormalizedSheet {
        name,
        headers,
        rows,
        display: Vec::new(),
        formulas: Vec::new(),
    })
}

struct FoundTable<'a> {
    path: Vec<String>,
    items: &'a [JsonVal],
}

fn collect_tables<'a>(
    entries: &'a [(String, JsonVal)],
    path: &mut Vec<String>,
    depth: usize,
    tables: &mut Vec<FoundTable<'a>>,
    meta: &mut Vec<(String, String)>,
    meta_seen: &mut HashSet<String>,
) {
    for (k, child) in entries {
        path.push(k.clone());
        if is_record_array(child) {
            if let JsonVal::Array(arr) = child {
                tables.push(FoundTable {
                    path: path.clone(),
                    items: arr,
                });
            }
        } else if let JsonVal::Object(sub) = child {
            if depth < SEARCH_DEPTH && !sub.is_empty() {
                collect_tables(sub, path, depth + 1, tables, meta, meta_seen);
            } else {
                let key = path.join(".");
                if meta_seen.insert(key.clone()) {
                    meta.push((key, value_text(child)));
                }
            }
        } else {
            let key = path.join(".");
            if meta_seen.insert(key.clone()) {
                meta.push((key, value_text(child)));
            }
        }
        path.pop();
    }
}

pub fn document_to_sheets(value: &JsonVal, root_name: &str) -> AppResult<Vec<NormalizedSheet>> {
    match value {
        JsonVal::Array(arr) => {
            if arr.is_empty() {
                return Ok(Vec::new());
            }
            let wrapped: Vec<JsonVal> = arr
                .iter()
                .map(|v| match v {
                    JsonVal::Object(_) => v.clone(),
                    other => JsonVal::Object(vec![("值".to_string(), other.clone())]),
                })
                .collect();
            Ok(vec![records_to_sheet(root_name.to_string(), &wrapped)?])
        }
        JsonVal::Object(entries) => {
            let mut tables = Vec::new();
            let mut meta = Vec::new();
            let mut meta_seen = HashSet::new();
            let mut path = Vec::new();
            collect_tables(
                entries,
                &mut path,
                0,
                &mut tables,
                &mut meta,
                &mut meta_seen,
            );
            if tables.is_empty() {
                return Ok(vec![records_to_sheet(
                    root_name.to_string(),
                    std::slice::from_ref(value),
                )?]);
            }

            let mut sheets = Vec::with_capacity(tables.len() + 1);
            for t in &tables {
                let last = t
                    .path
                    .last()
                    .cloned()
                    .unwrap_or_else(|| root_name.to_string());
                let clash = tables
                    .iter()
                    .filter(|other| other.path.last() == t.path.last())
                    .count()
                    > 1;
                let name = if clash { t.path.join(".") } else { last };
                sheets.push(records_to_sheet(name, t.items)?);
            }
            if !meta.is_empty() {
                sheets.push(NormalizedSheet {
                    name: META_SHEET_NAME.to_string(),
                    headers: vec!["字段".to_string(), "值".to_string()],
                    rows: meta.into_iter().map(|(k, v)| vec![k, v]).collect(),
                    display: Vec::new(),
                    formulas: Vec::new(),
                });
            }
            Ok(sheets)
        }
        other => Ok(vec![NormalizedSheet {
            name: root_name.to_string(),
            headers: vec!["值".to_string()],
            rows: vec![vec![value_text(other)]],
            display: Vec::new(),
            formulas: Vec::new(),
        }]),
    }
}

pub fn parse_json_or_jsonl(
    text: &str,
    root_name: &str,
    prefer_lines: bool,
) -> AppResult<Vec<NormalizedSheet>> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("文件内容为空，未检测到有效数据行"));
    }

    if !prefer_lines {
        match parse_json_lossless(trimmed) {
            Ok(doc) => return document_to_sheets(&doc, root_name),
            Err(err) => {
                if err.code == crate::error::AppErrorCode::MaliciousContent {
                    return Err(err);
                }
                let lines: Vec<&str> = trimmed.lines().filter(|l| !l.trim().is_empty()).collect();
                let looks_jsonl = lines.len() >= 2
                    && lines.iter().all(|l| {
                        l.trim_start().starts_with('{') || l.trim_start().starts_with('[')
                    });
                if !looks_jsonl {
                    return Err(err);
                }
            }
        }
    }

    let mut items = Vec::new();
    for (idx, line) in trimmed.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let val = parse_json_lossless(line).map_err(|e| {
            if e.code == crate::error::AppErrorCode::MaliciousContent {
                e
            } else {
                AppError::invalid_input(format!("第 {} 行不是有效的 JSON：{}", idx + 1, e.message))
            }
        })?;
        items.push(val);
        if items.len() as u64 > MAX_ROWS {
            return Err(AppError::invalid_input(format!(
                "JSONL 行数超过 {MAX_ROWS} 行安全上限"
            )));
        }
    }

    document_to_sheets(&JsonVal::Array(items), root_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_exact_numbers_and_blocks_deep_nesting() {
        let json = r#"[{"id":12345678901234567890,"big":9007199254740993,"price":1.50,"neg":-0}]"#;
        let sheets = parse_json_or_jsonl(json, "Sheet1", false).ok();
        assert!(sheets.is_some());
        if let Some(sheets) = sheets {
            assert_eq!(
                sheets[0].rows[0],
                vec!["12345678901234567890", "9007199254740993", "1.50", "-0"]
            );
        }

        let deep = format!("{}{}", "[".repeat(600), "]".repeat(600));
        let err = parse_json_lossless(&deep);
        assert_eq!(
            err.err().map(|e| e.code),
            Some(crate::error::AppErrorCode::MaliciousContent)
        );
    }

    #[test]
    fn disambiguates_dotted_key_collision() {
        let json = r#"[{"a.b":"literal","a":{"b":"nested"},"c":1}]"#;
        let sheets = parse_json_or_jsonl(json, "Sheet1", false).ok();
        assert!(sheets.is_some());
        if let Some(sheets) = sheets {
            assert_eq!(sheets[0].headers, vec!["a.b", "a.b_2", "c"]);
            assert_eq!(sheets[0].rows[0], vec!["literal", "nested", "1"]);
        }
    }
}
