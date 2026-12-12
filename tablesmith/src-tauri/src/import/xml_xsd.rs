use std::collections::{HashMap, HashSet};

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use crate::engine::ingest::NormalizedSheet;
use crate::engine::schema::{MAX_COLUMNS, MAX_ROWS};
use crate::error::{AppError, AppResult};
use crate::import::json_stream::META_SHEET_NAME;
use crate::import::normalize::unique_headers;

const MAX_ENTITY_DEPTH: usize = 64;

#[derive(Debug, Clone)]
pub struct XmlElement {
    pub tag: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<XmlElement>,
    pub text: String,
}

fn strip_ns(name: &str) -> &str {
    name.rsplit_once(':').map_or(name, |(_, local)| local)
}

/// Inspect `<!DOCTYPE ...>` declarations:
/// - Immediately reject ANY `SYSTEM` or `PUBLIC` external entity / DTD reference (`MALICIOUS_CONTENT`)
/// - Extract internal `<!ENTITY name "value">` definitions for budgeted expansion.
fn inspect_doctype(raw_doctype: &str, entities: &mut HashMap<String, String>) -> AppResult<()> {
    let upper = raw_doctype.to_ascii_uppercase();
    if upper.contains("SYSTEM") || upper.contains("PUBLIC") {
        return Err(AppError::malicious(
            "XML 引用了外部实体（DOCTYPE SYSTEM / PUBLIC），出于安全策略已阻断读取",
        ));
    }
    // Extract internal `<!ENTITY name "val">` or `<!ENTITY name 'val'>`
    let mut rest = raw_doctype;
    while let Some(pos) = rest.to_ascii_uppercase().find("<!ENTITY") {
        rest = &rest[pos + 8..];
        let trimmed = rest.trim_start();
        let name_end = trimmed
            .find(|c: char| c.is_whitespace())
            .unwrap_or(trimmed.len());
        let name = trimmed[..name_end].trim();
        let after_name = trimmed[name_end..].trim_start();
        if let Some(quote) = after_name.chars().next().filter(|&c| c == '"' || c == '\'') {
            let body = &after_name[1..];
            if let Some(end_q) = body.find(quote) {
                let val = &body[..end_q];
                if !name.is_empty() && !name.starts_with('%') {
                    entities.insert(name.to_string(), val.to_string());
                }
                rest = &body[end_q + 1..];
                continue;
            }
        }
        break;
    }
    Ok(())
}

/// Decode standard XML entities, decimal/hex numeric char refs (`&#20013;`, `&#x4E2D;`, `&#x1F600;`),
/// and budgeted internal DTD entities (depth <= 64, total budget <= `200,000 + len * 20`).
pub fn decode_xml_entities(
    input: &str,
    entities: &HashMap<String, String>,
    budget: &mut i64,
    depth: usize,
) -> AppResult<String> {
    if depth > MAX_ENTITY_DEPTH {
        return Err(AppError::malicious(
            "XML 内部实体嵌套深度超过 64 层安全上限，已拦截",
        ));
    }
    if !input.contains('&') {
        return Ok(input.to_string());
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            let token = &after[..semi];
            let replacement = match token {
                "lt" => Some("<".to_string()),
                "gt" => Some(">".to_string()),
                "amp" => Some("&".to_string()),
                "quot" => Some("\"".to_string()),
                "apos" => Some("'".to_string()),
                "nbsp" => Some("\u{00A0}".to_string()),
                t if t.starts_with("#x") || t.starts_with("#X") => u32::from_str_radix(&t[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string()),
                t if t.starts_with('#') => t[1..]
                    .parse::<u32>()
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string()),
                custom => {
                    if let Some(raw_val) = entities.get(custom) {
                        *budget -= raw_val.len().max(1) as i64;
                        if *budget < 0 {
                            return Err(AppError::malicious(
                                "XML 内部实体展开规模超出安全上限（防实体炸弹），已拦截",
                            ));
                        }
                        let expanded = decode_xml_entities(raw_val, entities, budget, depth + 1)?;
                        Some(expanded)
                    } else {
                        None
                    }
                }
            };
            if let Some(rep) = replacement {
                *budget -= rep.len() as i64;
                if *budget < 0 {
                    return Err(AppError::malicious(
                        "XML 内部实体展开规模超出安全上限（防实体炸弹），已拦截",
                    ));
                }
                out.push_str(&rep);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    Ok(out)
}

fn read_attrs(
    e: &BytesStart<'_>,
    entities: &HashMap<String, String>,
    budget: &mut i64,
) -> AppResult<Vec<(String, String)>> {
    let mut attrs = Vec::new();
    for attr_res in e.attributes() {
        let a =
            attr_res.map_err(|err| AppError::invalid_input(format!("XML 属性格式错误：{err}")))?;
        let key_full = a.key.as_ref();
        if key_full == "xmlns" || key_full.starts_with("xmlns:") {
            continue;
        }
        let key = strip_ns(key_full).to_string();
        let val = decode_xml_entities(a.value.as_ref(), entities, budget, 0)?;
        attrs.push((key, val));
    }
    Ok(attrs)
}

fn byte_pos_to_line_col(text: &str, pos: usize) -> (usize, usize) {
    let mut line = 1usize;
    let mut line_start = 0usize;
    let lim = pos.min(text.len());
    for (idx, b) in text.as_bytes()[..lim].iter().enumerate() {
        if *b == b'\n' {
            line += 1;
            line_start = idx + 1;
        }
    }
    (line, text[line_start..lim].chars().count() + 1)
}

pub fn parse_xml_tree(text: &str) -> AppResult<XmlElement> {
    if text.trim().is_empty() {
        return Err(AppError::invalid_input("XML 文件内容为空"));
    }
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(false);
    reader.config_mut().check_end_names = true;

    let mut entities: HashMap<String, String> = HashMap::new();
    let mut budget: i64 = 200_000_i64.saturating_add((text.len() as i64).saturating_mul(20));
    let mut stack: Vec<(XmlElement, Vec<String>, String)> = Vec::new();
    let mut root: Option<XmlElement> = None;

    let flush_text_run = |texts: &mut Vec<String>, cur_run: &mut String| {
        if !cur_run.is_empty() {
            let trimmed = cur_run.trim();
            if !trimmed.is_empty() {
                texts.push(trimmed.to_string());
            }
            cur_run.clear();
        }
    };

    loop {
        let pos = reader.buffer_position() as usize;
        match reader.read_event() {
            Ok(Event::DocType(dt)) => {
                inspect_doctype(dt.as_ref(), &mut entities)?;
            }
            Ok(Event::Start(e)) => {
                if stack.len() >= 512 {
                    return Err(AppError::malicious("XML 嵌套层级超过 512 层安全上限"));
                }
                if let Some((_, texts, cur_run)) = stack.last_mut() {
                    flush_text_run(texts, cur_run);
                }
                let tag = strip_ns(e.name().as_ref()).to_string();
                let attrs = read_attrs(&e, &entities, &mut budget)?;
                stack.push((
                    XmlElement {
                        tag,
                        attrs,
                        children: Vec::new(),
                        text: String::new(),
                    },
                    Vec::new(),
                    String::new(),
                ));
            }
            Ok(Event::Empty(e)) => {
                let tag = strip_ns(e.name().as_ref()).to_string();
                let attrs = read_attrs(&e, &entities, &mut budget)?;
                let el = XmlElement {
                    tag,
                    attrs,
                    children: Vec::new(),
                    text: String::new(),
                };
                if let Some((parent, texts, cur_run)) = stack.last_mut() {
                    flush_text_run(texts, cur_run);
                    parent.children.push(el);
                } else {
                    root = Some(el);
                }
            }
            Ok(Event::Text(t)) => {
                if let Some((_, _, cur_run)) = stack.last_mut() {
                    let decoded = decode_xml_entities(t.as_ref(), &entities, &mut budget, 0)?;
                    cur_run.push_str(&decoded);
                }
            }
            Ok(Event::GeneralRef(gr)) => {
                if let Some((_, _, cur_run)) = stack.last_mut() {
                    let token = format!("&{};", gr.as_ref());
                    let decoded = decode_xml_entities(&token, &entities, &mut budget, 0)?;
                    cur_run.push_str(&decoded);
                }
            }
            Ok(Event::CData(c)) => {
                if let Some((_, _, cur_run)) = stack.last_mut() {
                    cur_run.push_str(c.as_ref());
                }
            }
            Ok(Event::End(_)) => {
                if let Some((mut el, mut texts, mut cur_run)) = stack.pop() {
                    flush_text_run(&mut texts, &mut cur_run);
                    el.text = texts.join(" ").trim().to_string();
                    if let Some((parent, _, _)) = stack.last_mut() {
                        parent.children.push(el);
                    } else {
                        root = Some(el);
                    }
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(err) => {
                let (l, c) = byte_pos_to_line_col(text, pos);
                return Err(AppError::invalid_input(format!(
                    "XML 解析失败（第 {l} 行，第 {c} 列）：{err}"
                )));
            }
        }
    }

    if !stack.is_empty() {
        return Err(AppError::invalid_input("XML 存在未闭合的标签"));
    }
    root.ok_or_else(|| AppError::invalid_input("XML 文件中没有有效元素"))
}

struct XmlTable {
    columns: Vec<String>,
    seen: HashSet<String>,
    rows: Vec<HashMap<String, String>>,
}

struct XmlTableBuilder {
    tables: Vec<(String, XmlTable)>,
    table_idx: HashMap<String, usize>,
    meta: Vec<(String, String)>,
}

impl XmlTableBuilder {
    fn new() -> Self {
        Self {
            tables: Vec::new(),
            table_idx: HashMap::new(),
            meta: Vec::new(),
        }
    }

    fn get_table_mut(&mut self, tag: &str) -> &mut XmlTable {
        if let Some(&idx) = self.table_idx.get(tag) {
            return &mut self.tables[idx].1;
        }
        let idx = self.tables.len();
        self.table_idx.insert(tag.to_string(), idx);
        self.tables.push((
            tag.to_string(),
            XmlTable {
                columns: Vec::new(),
                seen: HashSet::new(),
                rows: Vec::new(),
            },
        ));
        &mut self.tables[idx].1
    }

    fn add_record(
        &mut self,
        el: &XmlElement,
        parent_ref: Option<&(String, String)>,
    ) -> AppResult<()> {
        let mut row_order: Vec<String> = Vec::new();
        let mut row: HashMap<String, String> = HashMap::new();
        let mut put = |k: String, v: String| {
            if let Some(existing) = row.get_mut(&k) {
                if !existing.is_empty() {
                    existing.push_str(", ");
                }
                existing.push_str(&v);
            } else {
                row_order.push(k.clone());
                row.insert(k, v);
            }
        };

        if let Some((pk, pv)) = parent_ref {
            put(pk.clone(), pv.clone());
        }
        for (k, v) in &el.attrs {
            put(k.clone(), v.clone());
        }
        if !el.text.is_empty() {
            let key = if !el.attrs.is_empty() || !el.children.is_empty() {
                "#text".to_string()
            } else {
                el.tag.clone()
            };
            put(key, el.text.clone());
        }

        let mut nested: Vec<&XmlElement> = Vec::new();
        for child in &el.children {
            // Support <Field name="...">val</Field> round-trip encoding from text_writers.rs
            if child.tag == "Field"
                && child.children.is_empty()
                && let Some((_, field_name)) = child.attrs.iter().find(|(k, _)| k == "name")
            {
                put(field_name.clone(), child.text.clone());
                continue;
            }
            for (k, v) in &child.attrs {
                put(format!("{}@{k}", child.tag), v.clone());
            }
            if !child.text.is_empty() || (child.children.is_empty() && child.attrs.is_empty()) {
                put(child.tag.clone(), child.text.clone());
            }
            if !child.children.is_empty() {
                nested.push(child);
            }
        }

        {
            let t = self.get_table_mut(&el.tag);
            for k in &row_order {
                if !t.seen.contains(k) {
                    if t.columns.len() >= MAX_COLUMNS {
                        return Err(AppError::invalid_input(format!(
                            "XML 工作表「{}」列数超过 {MAX_COLUMNS} 列安全上限",
                            el.tag
                        )));
                    }
                    t.seen.insert(k.clone());
                    t.columns.push(k.clone());
                }
            }
            if t.rows.len() as u64 >= MAX_ROWS {
                return Err(AppError::invalid_input(format!(
                    "XML 工作表「{}」行数超过 {MAX_ROWS} 行安全上限",
                    el.tag
                )));
            }
            t.rows.push(row);
        }

        let key_attr = el
            .attrs
            .iter()
            .find(|(k, _)| {
                matches!(
                    k.to_ascii_lowercase().as_str(),
                    "id" | "key" | "code" | "name"
                )
            })
            .or_else(|| el.attrs.first());
        let next_ref = key_attr.map(|(k, v)| (format!("{}.{k}", el.tag), v.clone()));

        for child in nested {
            self.visit(
                child,
                next_ref.as_ref(),
                &format!("{}.{}", el.tag, child.tag),
            )?;
        }
        Ok(())
    }

    fn visit(
        &mut self,
        el: &XmlElement,
        parent_ref: Option<&(String, String)>,
        path: &str,
    ) -> AppResult<()> {
        let mut group_order: Vec<String> = Vec::new();
        let mut groups: HashMap<String, Vec<&XmlElement>> = HashMap::new();
        for child in &el.children {
            if !groups.contains_key(&child.tag) {
                group_order.push(child.tag.clone());
            }
            groups.entry(child.tag.clone()).or_default().push(child);
        }

        let is_container = group_order.len() == 1 && el.attrs.is_empty() && el.text.is_empty();

        for tag in group_order {
            let Some(list) = groups.get(&tag) else {
                continue;
            };
            let child_path = format!("{path}.{tag}");
            let record_like = list
                .iter()
                .any(|c| !c.attrs.is_empty() || !c.children.is_empty());
            if record_like && (list.len() >= 2 || is_container) {
                for c in list {
                    self.add_record(c, parent_ref)?;
                }
            } else if list.len() >= 2 {
                let joined = list
                    .iter()
                    .map(|c| c.text.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                self.meta.push((child_path, joined));
            } else if let Some(child) = list.first() {
                for (k, v) in &child.attrs {
                    self.meta.push((format!("{child_path}@{k}"), v.clone()));
                }
                if !child.text.is_empty() || (child.children.is_empty() && child.attrs.is_empty()) {
                    self.meta.push((child_path.clone(), child.text.clone()));
                }
                if !child.children.is_empty() {
                    self.visit(child, parent_ref, &child_path)?;
                }
            }
        }
        Ok(())
    }
}

pub fn parse_xml_sheets(text: &str) -> AppResult<Vec<NormalizedSheet>> {
    let root = parse_xml_tree(text)?;
    let mut builder = XmlTableBuilder::new();
    for (k, v) in &root.attrs {
        builder.meta.push((format!("{}@{k}", root.tag), v.clone()));
    }
    if !root.text.is_empty() {
        builder.meta.push((root.tag.clone(), root.text.clone()));
    }
    builder.visit(&root, None, &root.tag)?;

    let mut sheets: Vec<NormalizedSheet> = builder
        .tables
        .into_iter()
        .map(|(tag, t)| {
            let raw_headers: Vec<String> = t
                .columns
                .iter()
                .map(|c| {
                    if c == "#text" {
                        format!("{tag}（文本）")
                    } else {
                        c.clone()
                    }
                })
                .collect();
            let headers = unique_headers(raw_headers);
            let rows: Vec<Vec<String>> = t
                .rows
                .iter()
                .map(|r| {
                    t.columns
                        .iter()
                        .map(|c| r.get(c).cloned().unwrap_or_default())
                        .collect()
                })
                .collect();
            NormalizedSheet {
                name: tag,
                headers,
                rows,
                display: Vec::new(),
                formulas: Vec::new(),
            }
        })
        .collect();

    sheets.sort_by_key(|a| std::cmp::Reverse(a.rows.len()));
    if !builder.meta.is_empty() {
        sheets.push(NormalizedSheet {
            name: META_SHEET_NAME.to_string(),
            headers: vec!["字段".to_string(), "值".to_string()],
            rows: builder.meta.into_iter().map(|(k, v)| vec![k, v]).collect(),
            display: Vec::new(),
            formulas: Vec::new(),
        });
    }
    if sheets.is_empty() {
        return Err(AppError::invalid_input("XML 中没有可转换为表格的数据"));
    }
    Ok(sheets)
}

/// Specialized XSD parser extracting up to 5 standard sheets per SRS §5.1.2.
pub fn parse_xsd_sheets(text: &str) -> AppResult<Vec<NormalizedSheet>> {
    let root = parse_xml_tree(text)?;
    let mut elements: Vec<Vec<String>> = Vec::new();
    let mut attributes: Vec<Vec<String>> = Vec::new();
    let mut simple_types: Vec<Vec<String>> = Vec::new();
    let mut constraints: Vec<Vec<String>> = Vec::new();
    let mut summary: Vec<Vec<String>> = Vec::new();

    for (k, v) in &root.attrs {
        summary.push(vec![k.clone(), v.clone()]);
    }

    let get_attr = |el: &XmlElement, name: &str| -> String {
        el.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };

    fn scan_xsd(
        node: &XmlElement,
        parent_scope: &str,
        elements: &mut Vec<Vec<String>>,
        attributes: &mut Vec<Vec<String>>,
        simple_types: &mut Vec<Vec<String>>,
        constraints: &mut Vec<Vec<String>>,
        get_attr: &dyn Fn(&XmlElement, &str) -> String,
    ) {
        let mut next_scope = parent_scope.to_string();
        match node.tag.as_str() {
            "simpleType" => {
                let name = get_attr(node, "name");
                let restriction = node.children.iter().find(|c| c.tag == "restriction");
                let base_type = restriction
                    .map(|r| strip_ns(&get_attr(r, "base")).to_string())
                    .unwrap_or_default();
                let enums: Vec<String> = restriction
                    .map(|r| {
                        r.children
                            .iter()
                            .filter(|c| c.tag == "enumeration")
                            .map(|e| get_attr(e, "value"))
                            .filter(|v| !v.is_empty())
                            .collect()
                    })
                    .unwrap_or_default();
                if !name.is_empty() || !enums.is_empty() {
                    simple_types.push(vec![name, base_type, enums.join(" | ")]);
                }
            }
            "element" => {
                let name = get_attr(node, "name");
                if !name.is_empty() {
                    next_scope = name.clone();
                    let typ_raw = get_attr(node, "type");
                    let typ = if typ_raw.is_empty() {
                        "complexType".to_string()
                    } else {
                        strip_ns(&typ_raw).to_string()
                    };
                    let min_occ = {
                        let v = get_attr(node, "minOccurs");
                        if v.is_empty() { "1".to_string() } else { v }
                    };
                    let max_occ = {
                        let v = get_attr(node, "maxOccurs");
                        if v.is_empty() { "1".to_string() } else { v }
                    };
                    elements.push(vec![name, parent_scope.to_string(), typ, min_occ, max_occ]);
                }
            }
            "attribute" => {
                let name = get_attr(node, "name");
                if !name.is_empty() {
                    let typ_raw = get_attr(node, "type");
                    let typ = if typ_raw.is_empty() {
                        "string".to_string()
                    } else {
                        strip_ns(&typ_raw).to_string()
                    };
                    let use_val = {
                        let v = get_attr(node, "use");
                        if v.is_empty() {
                            "optional".to_string()
                        } else {
                            v
                        }
                    };
                    let def_val = get_attr(node, "default");
                    attributes.push(vec![name, parent_scope.to_string(), typ, use_val, def_val]);
                }
            }
            "key" | "keyref" => {
                let is_ref = node.tag == "keyref";
                let name = get_attr(node, "name");
                let selector = node
                    .children
                    .iter()
                    .find(|c| c.tag == "selector")
                    .map(|c| get_attr(c, "xpath"))
                    .unwrap_or_default();
                let field = node
                    .children
                    .iter()
                    .find(|c| c.tag == "field")
                    .map(|c| get_attr(c, "xpath"))
                    .unwrap_or_default();
                let refer = if is_ref {
                    get_attr(node, "refer")
                } else {
                    String::new()
                };
                constraints.push(vec![
                    name,
                    if is_ref {
                        "外键 (KeyRef)".to_string()
                    } else {
                        "主键 (Key)".to_string()
                    },
                    selector,
                    field,
                    refer,
                ]);
            }
            _ => {}
        }

        for child in &node.children {
            scan_xsd(
                child,
                &next_scope,
                elements,
                attributes,
                simple_types,
                constraints,
                get_attr,
            );
        }
    }

    scan_xsd(
        &root,
        "Root",
        &mut elements,
        &mut attributes,
        &mut simple_types,
        &mut constraints,
        &get_attr,
    );

    let mut sheets = Vec::new();
    if !elements.is_empty() {
        sheets.push(NormalizedSheet {
            name: "Elements (元素结构)".to_string(),
            headers: vec![
                "元素名称".to_string(),
                "所属父节点".to_string(),
                "数据类型".to_string(),
                "最小出现".to_string(),
                "最大出现".to_string(),
            ],
            rows: elements,
            display: Vec::new(),
            formulas: Vec::new(),
        });
    }
    if !attributes.is_empty() {
        sheets.push(NormalizedSheet {
            name: "Attributes (字段属性)".to_string(),
            headers: vec![
                "属性名称".to_string(),
                "所属元素".to_string(),
                "数据类型".to_string(),
                "约束 (Use)".to_string(),
                "默认值".to_string(),
            ],
            rows: attributes,
            display: Vec::new(),
            formulas: Vec::new(),
        });
    }
    if !simple_types.is_empty() {
        sheets.push(NormalizedSheet {
            name: "SimpleTypes (枚举与类型)".to_string(),
            headers: vec![
                "类型名称".to_string(),
                "基础数据类型".to_string(),
                "枚举候选值".to_string(),
            ],
            rows: simple_types,
            display: Vec::new(),
            formulas: Vec::new(),
        });
    }
    if !constraints.is_empty() {
        sheets.push(NormalizedSheet {
            name: "Constraints (主外键约束)".to_string(),
            headers: vec![
                "约束名称".to_string(),
                "约束类型".to_string(),
                "目标选择器 (Selector)".to_string(),
                "对应字段 (Field)".to_string(),
                "引用主键 (Refer)".to_string(),
            ],
            rows: constraints,
            display: Vec::new(),
            formulas: Vec::new(),
        });
    }
    if !summary.is_empty() {
        sheets.push(NormalizedSheet {
            name: "SchemaSummary (元信息)".to_string(),
            headers: vec!["属性名".to_string(), "属性值".to_string()],
            rows: summary,
            display: Vec::new(),
            formulas: Vec::new(),
        });
    }
    if sheets.is_empty() {
        return Err(AppError::invalid_input(
            "XSD 中未检测到元素、属性或类型定义",
        ));
    }
    Ok(sheets)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_xxe_and_internal_entity_bomb() {
        let xxe = r#"<?xml version="1.0"?><!DOCTYPE foo [<!ENTITY xxe SYSTEM "file:///etc/passwd">]><r><x>&xxe;</x></r>"#;
        assert_eq!(
            parse_xml_sheets(xxe).err().map(|e| e.code),
            Some(crate::error::AppErrorCode::MaliciousContent)
        );

        let bomb = r#"<?xml version="1.0"?>
        <!DOCTYPE lolz [
          <!ENTITY lol "lol">
          <!ENTITY lol2 "&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;">
          <!ENTITY lol3 "&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;">
          <!ENTITY lol4 "&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;&lol3;">
          <!ENTITY lol5 "&lol4;&lol4;&lol4;&lol4;&lol4;&lol4;&lol4;&lol4;&lol4;&lol4;">
          <!ENTITY lol6 "&lol5;&lol5;&lol5;&lol5;&lol5;&lol5;&lol5;&lol5;&lol5;&lol5;">
        ]><root><item>&lol6;</item></root>"#;
        assert_eq!(
            parse_xml_sheets(bomb).err().map(|e| e.code),
            Some(crate::error::AppErrorCode::MaliciousContent)
        );
    }

    #[test]
    fn decodes_numeric_char_refs() {
        let xml = r#"<orders><order id="&#x4E00;"><name>&#20013;&#25991;</name><memo>a &lt; b &amp; c</memo></order><order id="2"><name>ok</name><memo>&#x1F600;</memo></order></orders>"#;
        let sheets = parse_xml_sheets(xml).ok();
        assert!(sheets.is_some());
        if let Some(s) = sheets {
            assert_eq!(s[0].rows[0], vec!["一", "中文", "a < b & c"]);
            assert_eq!(s[0].rows[1], vec!["2", "ok", "😀"]);
        }
    }
}
