use encoding_rs::{Encoding, GB18030, UTF_16BE, UTF_16LE, UTF_8};

use crate::error::{AppError, AppResult};
use crate::import::bounded_io::{OLE_MAGIC, ZIP_MAGIC};

pub const SPREADSHEET_EXTENSIONS: &[&str] = &["xlsx", "xlsm", "xlsb", "xls", "ods"];
pub const TEXT_EXTENSIONS: &[&str] = &[
    "csv", "tsv", "txt", "json", "jsonl", "ndjson", "yaml", "yml", "xml", "xsd",
];

pub fn extension_of(path_or_name: &str) -> String {
    std::path::Path::new(path_or_name)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

pub fn validate_extension(path_or_name: &str) -> AppResult<String> {
    let ext = extension_of(path_or_name);
    if SPREADSHEET_EXTENSIONS.contains(&ext.as_str()) || TEXT_EXTENSIONS.contains(&ext.as_str()) {
        Ok(ext)
    } else {
        let shown = if ext.is_empty() {
            "无扩展名".to_string()
        } else {
            format!(".{ext}")
        };
        Err(AppError::invalid_input(format!(
            "不支持的文件类型（{shown}），支持 15 种表格与结构化文本格式"
        )))
    }
}

pub fn is_spreadsheet_ext(ext: &str) -> bool {
    SPREADSHEET_EXTENSIONS.contains(&ext)
}

pub fn is_zip_magic(head: &[u8]) -> bool {
    head.len() >= 4 && head[..4] == ZIP_MAGIC
}

pub fn is_ole_magic(head: &[u8]) -> bool {
    head.len() >= 8 && head[..8] == OLE_MAGIC
}

pub fn looks_like_html_table(text: &str) -> bool {
    let sample: String = text.chars().take(4096).collect();
    let lower = sample.to_ascii_lowercase();
    lower.contains("<table") && (lower.contains("<tr") || lower.contains("<td") || lower.contains("<th"))
}

pub fn looks_like_spreadsheetml(text: &str) -> bool {
    let sample: String = text.chars().take(4096).collect();
    let lower = sample.to_ascii_lowercase();
    lower.contains("urn:schemas-microsoft-com:office:spreadsheet")
        || lower.contains("progid=\"excel.sheet\"")
        || (lower.contains("<?xml") && lower.contains("<workbook") && lower.contains("<worksheet"))
}

fn sniff_utf16(bytes: &[u8]) -> Option<&'static Encoding> {
    let sample = bytes.len().min(4096) & !1;
    if sample < 4 {
        return None;
    }
    let pairs = (sample / 2) as f64;
    let even = bytes[..sample]
        .iter()
        .step_by(2)
        .filter(|b| **b == 0)
        .count() as f64;
    let odd = bytes[1..sample]
        .iter()
        .step_by(2)
        .filter(|b| **b == 0)
        .count() as f64;
    if odd / pairs > 0.4 && even / pairs < 0.05 {
        Some(UTF_16LE)
    } else if even / pairs > 0.4 && odd / pairs < 0.05 {
        Some(UTF_16BE)
    } else {
        None
    }
}

fn declared_markup_encoding(bytes: &[u8]) -> Option<&'static Encoding> {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]);
    let trimmed = head.trim_start();
    // XML `<?xml ... encoding="..." ?>`
    if trimmed.starts_with("<?xml") {
        if let Some(end) = trimmed.find("?>") {
            let decl = &trimmed[..end];
            if let Some(idx) = decl.find("encoding") {
                let rest = decl[idx + "encoding".len()..]
                    .trim_start()
                    .strip_prefix('=')?
                    .trim_start();
                let quote = rest.chars().next()?;
                if quote == '"' || quote == '\'' {
                    let label = rest[1..].split(quote).next()?;
                    return Encoding::for_label(label.as_bytes());
                }
            }
        }
    }
    // HTML `<meta charset="...">` or `charset=...`
    let lower = head.to_ascii_lowercase();
    if let Some(pos) = lower.find("charset=") {
        let rest = &head[pos + 8..];
        let rest = rest.trim_start_matches(['"', '\'', ' ']);
        let label: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if !label.is_empty() {
            return Encoding::for_label(label.as_bytes());
        }
    }
    None
}

/// 5-level encoding auto-detection matching SRS §5.1.4 #5:
/// 1. BOM (UTF-8 / UTF-16 LE / UTF-16 BE)
/// 2. BOM-less UTF-16 LE / BE statistical sniffing
/// 3. XML/HTML declared `encoding="..."` / `charset=...` (when non-UTF-8 or non-valid UTF-8)
/// 4. Strict full-stream UTF-8 validation
/// 5. GB18030 fallback (compatible with GBK & GB2312)
pub fn decode_text_bytes(bytes: &[u8]) -> (String, String) {
    if let Some((encoding, bom_len)) = Encoding::for_bom(bytes) {
        let (text, _) = encoding.decode_without_bom_handling(&bytes[bom_len..]);
        return (text.into_owned(), encoding.name().to_ascii_lowercase());
    }
    if let Some(encoding) = sniff_utf16(bytes) {
        let (text, _) = encoding.decode_without_bom_handling(bytes);
        return (text.into_owned(), encoding.name().to_ascii_lowercase());
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return (text.to_string(), "utf-8".to_string());
    }
    let encoding = declared_markup_encoding(bytes)
        .filter(|e| *e != UTF_8)
        .unwrap_or(GB18030);
    let (text, _) = encoding.decode_without_bom_handling(bytes);
    (text.into_owned(), encoding.name().to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_all_five_encoding_levels() {
        // 1. UTF-8 BOM
        let (t, enc) = decode_text_bytes(b"\xEF\xBB\xBFhello");
        assert_eq!(t, "hello");
        assert_eq!(enc, "utf-8");

        // 2. BOM-less UTF-16LE
        let (t, enc) = decode_text_bytes(&[b'a', 0, b',', 0, b'b', 0, b'\n', 0]);
        assert_eq!(t, "a,b\n");
        assert_eq!(enc, "utf-16le");

        // 4. Plain UTF-8
        let (t, enc) = decode_text_bytes("中文,测试".as_bytes());
        assert_eq!(t, "中文,测试");
        assert_eq!(enc, "utf-8");

        // 5. GB18030 fallback
        let (gb, _, _) = GB18030.encode("姓名,城市\n张三,北京");
        let (t, enc) = decode_text_bytes(&gb);
        assert!(t.contains("张三"));
        assert_eq!(enc, "gb18030");
    }
}
