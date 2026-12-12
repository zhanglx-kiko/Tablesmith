use std::collections::HashMap;

use saphyr_parser::{Event, Parser, ScalarStyle, SpannedEventReceiver, Span};

use crate::engine::ingest::NormalizedSheet;
use crate::error::{AppError, AppResult};
use crate::import::json_stream::{document_to_sheets, JsonVal};

/// Clone a `JsonVal` while decrementing the expansion node budget to defeat billion-laughs alias bombs.
fn clone_with_budget(val: &JsonVal, budget: &mut i64, depth: usize) -> AppResult<JsonVal> {
    *budget -= 1;
    if *budget < 0 || depth > 512 {
        return Err(AppError::malicious(
            "YAML 锚点别名展开规模超出安全上限，已安全拦截",
        ));
    }
    match val {
        JsonVal::Null => Ok(JsonVal::Null),
        JsonVal::Bool(b) => Ok(JsonVal::Bool(*b)),
        JsonVal::Number(s) => Ok(JsonVal::Number(s.clone())),
        JsonVal::Str(s) => Ok(JsonVal::Str(s.clone())),
        JsonVal::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(clone_with_budget(item, budget, depth + 1)?);
            }
            Ok(JsonVal::Array(out))
        }
        JsonVal::Object(entries) => {
            let mut out = Vec::with_capacity(entries.len());
            for (k, v) in entries {
                out.push((k.clone(), clone_with_budget(v, budget, depth + 1)?));
            }
            Ok(JsonVal::Object(out))
        }
    }
}

enum YamlFrame {
    Seq {
        anchor: usize,
        items: Vec<JsonVal>,
    },
    Map {
        anchor: usize,
        entries: Vec<(String, JsonVal)>,
        pending_key: Option<String>,
    },
}

struct YamlLoader {
    docs: Vec<JsonVal>,
    anchors: HashMap<usize, JsonVal>,
    stack: Vec<YamlFrame>,
    budget: i64,
    error: Option<AppError>,
}

impl YamlLoader {
    fn new(budget: i64) -> Self {
        Self {
            docs: Vec::new(),
            anchors: HashMap::new(),
            stack: Vec::new(),
            budget,
            error: None,
        }
    }

    fn consume_node(&mut self) -> bool {
        self.budget -= 1;
        if self.budget < 0 {
            self.error = Some(AppError::malicious(
                "YAML 锚点别名展开规模超出安全上限，已安全拦截",
            ));
            false
        } else {
            true
        }
    }

    fn push_value(&mut self, anchor: usize, val: JsonVal) {
        if anchor != 0 {
            self.anchors.insert(anchor, val.clone());
        }
        if let Some(frame) = self.stack.last_mut() {
            match frame {
                YamlFrame::Seq { items, .. } => items.push(val),
                YamlFrame::Map {
                    entries,
                    pending_key,
                    ..
                } => {
                    if let Some(key) = pending_key.take() {
                        if key == "<<" {
                            // YAML 1.2 merge key support (`<<: *defaults` or `<<: [*a, *b]`)
                            let merge_objs: Vec<Vec<(String, JsonVal)>> = match val {
                                JsonVal::Object(m) => vec![m],
                                JsonVal::Array(arr) => arr
                                    .into_iter()
                                    .filter_map(|x| match x {
                                        JsonVal::Object(m) => Some(m),
                                        _ => None,
                                    })
                                    .collect(),
                                _ => Vec::new(),
                            };
                            for obj in merge_objs {
                                for (mk, mv) in obj {
                                    if !entries.iter().any(|(ek, _)| ek == &mk) {
                                        entries.push((mk, mv));
                                    }
                                }
                            }
                        } else if let Some(pos) = entries.iter().position(|(k, _)| k == &key) {
                            entries[pos].1 = val;
                        } else {
                            entries.push((key, val));
                        }
                    } else {
                        let key_str = match val {
                            JsonVal::Str(s) => s,
                            JsonVal::Number(s) => s,
                            JsonVal::Bool(b) => if b { "true" } else { "false" }.to_string(),
                            JsonVal::Null => String::new(),
                            other => crate::import::json_stream::json_val_to_compact_json(&other),
                        };
                        *pending_key = Some(key_str);
                    }
                }
            }
        } else {
            self.docs.push(val);
        }
    }
}

impl<'input> SpannedEventReceiver<'input> for YamlLoader {
    fn on_event(&mut self, ev: Event<'input>, _span: Span) {
        if self.error.is_some() {
            return;
        }
        match ev {
            Event::StreamStart | Event::StreamEnd | Event::Nothing => {}
            Event::DocumentStart(_) => {
                self.anchors.clear();
                self.stack.clear();
            }
            Event::DocumentEnd => {
                self.anchors.clear();
            }
            Event::Scalar(val, style, anchor, tag) => {
                if !self.consume_node() {
                    return;
                }
                let text = val.into_owned();
                let explicit_tag = tag.as_deref().map(|t| t.suffix.as_str());
                let json_val = if style == ScalarStyle::Plain && explicit_tag.is_none() {
                    // Failsafe + YAML null: ONLY plain `~`, `null`, `Null`, `NULL`, or empty scalar becomes Null.
                    // All other scalars (`yes`, `no`, `01234`, `0x1F`, `2024-01-31`, `1.10`, `.inf`, `1_000`)
                    // stay verbatim source strings!
                    if text.is_empty() || matches!(text.as_str(), "~" | "null" | "Null" | "NULL") {
                        JsonVal::Null
                    } else {
                        JsonVal::Str(text)
                    }
                } else if let Some(t) = explicit_tag {
                    match t {
                        "bool" => match text.to_ascii_lowercase().as_str() {
                            "true" => JsonVal::Bool(true),
                            "false" => JsonVal::Bool(false),
                            _ => JsonVal::Str(text),
                        },
                        "int" | "float" => JsonVal::Number(text),
                        "null" => JsonVal::Null,
                        _ => JsonVal::Str(text),
                    }
                } else {
                    // Quoted / block scalars ALWAYS remain exact literal strings (e.g. `"~"` stays `"~"`!)
                    JsonVal::Str(text)
                };
                self.push_value(anchor, json_val);
            }
            Event::Alias(anchor_id) => {
                if let Some(target) = self.anchors.get(&anchor_id).cloned() {
                    match clone_with_budget(&target, &mut self.budget, 0) {
                        Ok(cloned) => self.push_value(0, cloned),
                        Err(e) => self.error = Some(e),
                    }
                } else {
                    self.error = Some(AppError::invalid_input("YAML 包含未定义的别名引用"));
                }
            }
            Event::SequenceStart(anchor, _) => {
                if !self.consume_node() {
                    return;
                }
                if self.stack.len() >= 512 {
                    self.error = Some(AppError::malicious("YAML 嵌套超过 512 层安全上限"));
                    return;
                }
                self.stack.push(YamlFrame::Seq {
                    anchor,
                    items: Vec::new(),
                });
            }
            Event::SequenceEnd => {
                if let Some(YamlFrame::Seq { anchor, items }) = self.stack.pop() {
                    self.push_value(anchor, JsonVal::Array(items));
                }
            }
            Event::MappingStart(anchor, _) => {
                if !self.consume_node() {
                    return;
                }
                if self.stack.len() >= 512 {
                    self.error = Some(AppError::malicious("YAML 嵌套超过 512 层安全上限"));
                    return;
                }
                self.stack.push(YamlFrame::Map {
                    anchor,
                    entries: Vec::new(),
                    pending_key: None,
                });
            }
            Event::MappingEnd => {
                if let Some(YamlFrame::Map {
                    anchor, entries, ..
                }) = self.stack.pop()
                {
                    self.push_value(anchor, JsonVal::Object(entries));
                }
            }
        }
    }
}

/// Parse YAML 1.2 text in strict failsafe scalar mode with alias expansion budget protection.
pub fn parse_yaml_safe(text: &str, root_name: &str) -> AppResult<Vec<NormalizedSheet>> {
    if text.trim().is_empty() {
        return Err(AppError::invalid_input("文件内容为空，未检测到有效数据行"));
    }
    let budget = 200_000_i64.saturating_add((text.len() as i64).saturating_mul(20));
    let mut loader = YamlLoader::new(budget);
    let mut parser = Parser::new_from_str(text);
    if let Err(err) = parser.load(&mut loader, true) {
        if let Some(app_err) = loader.error {
            return Err(app_err);
        }
        let m = err.marker();
        return Err(AppError::invalid_input(format!(
            "YAML 解析失败（第 {} 行，第 {} 列）：{}",
            m.line(),
            m.col() + 1,
            err.info()
        )));
    }
    if let Some(app_err) = loader.error {
        return Err(app_err);
    }

    let non_empty: Vec<JsonVal> = loader
        .docs
        .into_iter()
        .filter(|d| !matches!(d, JsonVal::Null))
        .collect();
    if non_empty.is_empty() {
        return Err(AppError::invalid_input("文件内容为空，未检测到有效数据行"));
    }

    if non_empty.len() == 1 {
        document_to_sheets(&non_empty[0], root_name)
    } else {
        // Multi-document YAML: prefix sheets with `Doc1 · `, `Doc2 · ` when docs are complex objects,
        // or combine scalar/record docs cleanly per SRS §5.1.2.
        let mut all_sheets = Vec::new();
        for (idx, doc) in non_empty.iter().enumerate() {
            let mut sub = document_to_sheets(doc, root_name)?;
            for s in &mut sub {
                s.name = format!("Doc{} · {}", idx + 1, s.name);
            }
            all_sheets.extend(sub);
        }
        Ok(all_sheets)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_failsafe_scalars_and_blocks_alias_bomb() {
        let yaml = r#"
defaults: &def
  region: 华东
  active: yes
items:
  - <<: *def
    zip: 01234
    sku: 0x1F
    price: 1.10
    note: ~
    quoted: "~"
"#;
        let sheets = parse_yaml_safe(yaml, "Sheet1").ok();
        assert!(sheets.is_some());
        if let Some(sheets) = sheets {
            let items = &sheets[0];
            assert_eq!(items.name, "items");
            let idx = |name: &str| items.headers.iter().position(|h| h == name);
            assert_eq!(items.rows[0][idx("active").unwrap_or(0)], "yes");
            assert_eq!(items.rows[0][idx("zip").unwrap_or(0)], "01234");
            assert_eq!(items.rows[0][idx("sku").unwrap_or(0)], "0x1F");
            assert_eq!(items.rows[0][idx("price").unwrap_or(0)], "1.10");
            assert_eq!(items.rows[0][idx("note").unwrap_or(0)], "");
            assert_eq!(items.rows[0][idx("quoted").unwrap_or(0)], "~");
        }

        let bomb = r#"
a: &a ["lol","lol","lol","lol","lol","lol","lol","lol","lol","lol"]
b: &b [*a,*a,*a,*a,*a,*a,*a,*a,*a,*a]
c: &c [*b,*b,*b,*b,*b,*b,*b,*b,*b,*b]
d: &d [*c,*c,*c,*c,*c,*c,*c,*c,*c,*c]
e: &e [*d,*d,*d,*d,*d,*d,*d,*d,*d,*d]
f: &f [*e,*e,*e,*e,*e,*e,*e,*e,*e,*e]
"#;
        let err = parse_yaml_safe(bomb, "Sheet1");
        assert_eq!(
            err.err().map(|e| e.code),
            Some(crate::error::AppErrorCode::MaliciousContent)
        );
    }
}
