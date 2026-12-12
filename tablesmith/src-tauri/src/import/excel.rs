use std::collections::HashMap;
use std::io::{BufReader, Read, Seek};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use calamine::{Data, Range, Reader, SheetType, SheetVisible, Sheets};
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader as XmlReader, XmlVersion};
use zip::ZipArchive;

use crate::error::{AppError, AppResult};
use crate::import::bounded_io::{
    open_shared_readonly, read_bounded_to_string, read_bounded_to_vec,
};
use crate::import::xml_xsd::decode_xml_entities;
use crate::types::{GridCell, MergeRange, RawSheet, RawWorkbook};

// ==================== Shared Format Metadata Structs ====================

#[derive(Debug, Default)]
pub struct WorkbookFormats {
    pub sheets: HashMap<String, SheetFormats>,
    pub date1904: bool,
    pub recalc_on_open: bool,
}

#[derive(Debug, Default)]
pub struct SheetFormats {
    pub merges: Vec<(u32, u32, u32, u32)>,
    pub codes: Vec<String>,
    pub cells: HashMap<(u32, u32), u32>,
    pub valued: usize,
    pub errors: Vec<((u32, u32), &'static str)>,
    pub texts: HashMap<(u32, u32), String>,
    pub arrays: Vec<(u32, u32, u32, u32)>,
}

// ==================== OOXML (xlsx / xlsm) Format, Whitespace & Array Formula Reader ====================

fn xml_attr(e: &BytesStart<'_>, name: &str) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == name)
        .and_then(|a| {
            a.normalized_value(XmlVersion::Implicit1_0)
                .ok()
                .map(|v| v.into_owned())
        })
}

fn resolve_general_ref(r: &quick_xml::events::BytesRef<'_>) -> Option<String> {
    if let Some(ch) = r.resolve_char_ref().ok().flatten() {
        return Some(ch.to_string());
    }
    match r.as_ref() {
        "lt" => Some("<".to_string()),
        "gt" => Some(">".to_string()),
        "amp" => Some("&".to_string()),
        "quot" => Some("\"".to_string()),
        "apos" => Some("'".to_string()),
        "nbsp" => Some("\u{00A0}".to_string()),
        _ => None,
    }
}

fn read_zip_str<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    path: &str,
    total_bytes: Arc<AtomicU64>,
) -> Option<String> {
    let f = zip.by_name(path.trim_start_matches('/')).ok()?;
    read_bounded_to_string(f, total_bytes).ok()
}

fn read_zip_vec<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    path: &str,
    total_bytes: Arc<AtomicU64>,
) -> Option<Vec<u8>> {
    let f = zip.by_name(path.trim_start_matches('/')).ok()?;
    read_bounded_to_vec(f, total_bytes).ok()
}

fn parse_cell_ref(r: &str) -> Option<(u32, u32)> {
    let split = r.find(|c: char| c.is_ascii_digit())?;
    let (letters, digits) = r.split_at(split);
    let mut col: u32 = 0;
    for ch in letters.chars() {
        if !ch.is_ascii_alphabetic() {
            return None;
        }
        col = col
            .checked_mul(26)?
            .checked_add(ch.to_ascii_uppercase() as u32 - 'A' as u32 + 1)?;
    }
    let row: u32 = digits.parse().ok()?;
    Some((row.checked_sub(1)?, col.checked_sub(1)?))
}

fn resolve_rel_target(target: &str) -> String {
    if let Some(abs) = target.strip_prefix('/') {
        abs.to_string()
    } else if target.starts_with("xl/") {
        target.to_string()
    } else {
        format!("xl/{target}")
    }
}

fn read_relationships<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    rels_path: &str,
    total_bytes: Arc<AtomicU64>,
) -> HashMap<String, String> {
    let mut rels = HashMap::new();
    if let Some(xml) = read_zip_str(zip, rels_path, total_bytes) {
        let mut reader = XmlReader::from_str(&xml);
        loop {
            match reader.read_event() {
                Ok(Event::Start(e)) | Ok(Event::Empty(e))
                    if e.local_name().as_ref() == "Relationship" =>
                {
                    if let (Some(id), Some(target)) = (xml_attr(&e, "Id"), xml_attr(&e, "Target")) {
                        rels.insert(id, resolve_rel_target(&target));
                    }
                }
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
    }
    rels
}

fn style_codes(styles: &str) -> Vec<String> {
    let mut custom: HashMap<u32, String> = HashMap::new();
    let mut xfs: Vec<String> = Vec::new();
    let mut reader = XmlReader::from_str(styles);
    let mut in_cell_xfs = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => match e.local_name().as_ref() {
                "numFmt" => {
                    if let (Some(id), Some(code)) =
                        (xml_attr(&e, "numFmtId"), xml_attr(&e, "formatCode"))
                        && let Ok(id) = id.parse()
                    {
                        custom.insert(id, code);
                    }
                }
                "cellXfs" => in_cell_xfs = true,
                "xf" if in_cell_xfs => {
                    let id: u32 = xml_attr(&e, "numFmtId")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0);
                    xfs.push(custom.get(&id).cloned().unwrap_or_else(|| format!("#{id}")));
                }
                _ => {}
            },
            Ok(Event::End(e)) if e.local_name().as_ref() == "cellXfs" => in_cell_xfs = false,
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    xfs
}

fn xlsx_sheet_parts<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    total_bytes: Arc<AtomicU64>,
) -> HashMap<String, String> {
    let rels = read_relationships(zip, "xl/_rels/workbook.xml.rels", Arc::clone(&total_bytes));
    let mut out = HashMap::new();
    if let Some(xml) = read_zip_str(zip, "xl/workbook.xml", total_bytes) {
        let mut reader = XmlReader::from_str(&xml);
        loop {
            match reader.read_event() {
                Ok(Event::Start(e)) | Ok(Event::Empty(e)) if e.local_name().as_ref() == "sheet" => {
                    if let (Some(name), Some(rid)) = (xml_attr(&e, "name"), xml_attr(&e, "id"))
                        && let Some(part) = rels.get(&rid)
                    {
                        out.insert(name, part.clone());
                    }
                }
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
        }
    }
    out
}

const XML_WS: &[char] = &[' ', '\t', '\n', '\r'];

fn preserves_space(e: &BytesStart<'_>) -> bool {
    xml_attr(e, "space").as_deref() == Some("preserve")
}

fn excel_ws_text(raw: &str, preserve: bool) -> String {
    if preserve {
        raw.to_string()
    } else {
        raw.trim_matches(XML_WS).to_string()
    }
}

fn read_shared_strings(xml: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut reader = XmlReader::from_str(xml);
    reader.config_mut().trim_text(false);
    let (mut raw, mut excel, mut t_buf) = (String::new(), String::new(), String::new());
    let mut in_t: Option<bool> = None;
    let mut in_rph = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                "si" => {
                    raw.clear();
                    excel.clear();
                }
                "rPh" => in_rph = true,
                "t" if !in_rph => {
                    in_t = Some(preserves_space(&e));
                    t_buf.clear();
                }
                _ => {}
            },
            Ok(Event::Text(t)) => {
                if in_t.is_some() {
                    let text = t.xml_content(XmlVersion::Implicit1_0);
                    t_buf.push_str(&text);
                }
            }
            Ok(Event::GeneralRef(gr)) => {
                if in_t.is_some()
                    && let Some(resolved) = resolve_general_ref(&gr)
                {
                    t_buf.push_str(&resolved);
                }
            }
            Ok(Event::CData(c)) => {
                if in_t.is_some() {
                    t_buf.push_str(c.as_ref());
                }
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                "t" => {
                    if let Some(preserve) = in_t.take() {
                        raw.push_str(&t_buf);
                        excel.push_str(&excel_ws_text(&t_buf, preserve));
                        t_buf.clear();
                    }
                }
                "rPh" => in_rph = false,
                "si" => out.push((std::mem::take(&mut raw), std::mem::take(&mut excel))),
                _ => {}
            },
            Ok(Event::Empty(e)) if e.local_name().as_ref() == "si" => {
                out.push((String::new(), String::new()));
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

fn sheet_cell_styles(xml: &str, xfs: &[String], shared: &[(String, String)]) -> SheetFormats {
    let mut formats = SheetFormats::default();
    let mut index: HashMap<String, u32> = HashMap::new();
    let shared_has_ws_diff = shared.iter().any(|(r, x)| r != x);
    let mut reader = XmlReader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut cur_row: Option<u32> = None;
    let mut next_col: u32 = 0;

    let mut cell: Option<((u32, u32), &'static str)> = None;
    let (mut raw, mut excel, mut t_buf) = (String::new(), String::new(), String::new());
    let mut text_el: Option<bool> = None;
    let mut in_rph = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) if e.local_name().as_ref() == "row" => {
                let r_num = xml_attr(&e, "r")
                    .and_then(|v| v.parse::<u32>().ok())
                    .and_then(|v| v.checked_sub(1))
                    .unwrap_or_else(|| cur_row.map_or(0, |r| r + 1));
                cur_row = Some(r_num);
                next_col = 0;
            }
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) if e.local_name().as_ref() == "c" => {
                // Single-pass attribute scan avoids 3x linear scans and String allocations per cell
                let mut pos: Option<(u32, u32)> = None;
                let mut cell_t: Option<&'static str> = None;
                let mut style_idx: Option<usize> = None;
                for attr in e.attributes().flatten() {
                    match attr.key.local_name().as_ref() {
                        "r" => {
                            pos = parse_cell_ref(attr.value.as_ref());
                        }
                        "t" => {
                            cell_t = match attr.value.as_ref() {
                                "s" => Some("s"),
                                "inlineStr" => Some("inlineStr"),
                                "str" => Some("str"),
                                _ => None,
                            };
                        }
                        "s" => {
                            style_idx = attr.value.as_ref().parse::<usize>().ok();
                        }
                        _ => {}
                    }
                }
                let pos = pos.or_else(|| cur_row.map(|r| (r, next_col)));
                if let Some((r, c)) = pos {
                    cur_row = Some(r);
                    next_col = c + 1;
                }
                if let (Some(pos), Some(t)) = (pos, cell_t)
                    && (t != "s" || shared_has_ws_diff)
                {
                    cell = Some((pos, t));
                    raw.clear();
                    excel.clear();
                }
                let Some(s) = style_idx else {
                    continue;
                };
                let Some(code) = xfs.get(s) else { continue };
                if code == "#0" {
                    continue;
                }
                let Some(pos) = pos else { continue };
                let next = formats.codes.len() as u32;
                let i = *index.entry(code.clone()).or_insert_with(|| {
                    formats.codes.push(code.clone());
                    next
                });
                formats.cells.insert(pos, i);
            }
            Ok(Event::Start(e)) | Ok(Event::Empty(e))
                if e.local_name().as_ref() == "f"
                    && xml_attr(&e, "t").as_deref() == Some("array") =>
            {
                if let Some((a, b)) = xml_attr(&e, "ref")
                    .as_deref()
                    .and_then(|r| r.split_once(':'))
                    && let (Some(a), Some(b)) = (parse_cell_ref(a), parse_cell_ref(b))
                {
                    formats.arrays.push((a.0, a.1, b.0, b.1));
                }
            }
            Ok(Event::Start(e)) if cell.is_some() => match e.local_name().as_ref() {
                "rPh" => in_rph = true,
                "v" | "t" if !in_rph => {
                    text_el = Some(preserves_space(&e));
                    t_buf.clear();
                }
                _ => {}
            },
            Ok(Event::Text(t)) => {
                if text_el.is_some() {
                    let text = t.xml_content(XmlVersion::Implicit1_0);
                    t_buf.push_str(&text);
                }
            }
            Ok(Event::GeneralRef(gr)) => {
                if text_el.is_some()
                    && let Some(resolved) = resolve_general_ref(&gr)
                {
                    t_buf.push_str(&resolved);
                }
            }
            Ok(Event::CData(c)) => {
                if text_el.is_some() {
                    t_buf.push_str(c.as_ref());
                }
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                "v" | "t" => {
                    if let Some(preserve) = text_el.take() {
                        raw.push_str(&t_buf);
                        excel.push_str(&excel_ws_text(&t_buf, preserve));
                        t_buf.clear();
                    }
                }
                "rPh" => in_rph = false,
                "c" => {
                    if let Some((pos, t)) = cell.take() {
                        let pair = if t == "s" {
                            raw.trim()
                                .parse::<usize>()
                                .ok()
                                .and_then(|i| shared.get(i))
                                .cloned()
                        } else {
                            Some((std::mem::take(&mut raw), std::mem::take(&mut excel)))
                        };
                        if let Some((r, x)) = pair
                            && r != x
                        {
                            formats.texts.insert(pos, x);
                        }
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    formats
}

fn xlsx_workbook_flags<R: Read + Seek>(
    zip: &mut ZipArchive<R>,
    total_bytes: Arc<AtomicU64>,
) -> (bool, bool) {
    let Some(xml) = read_zip_str(zip, "xl/workbook.xml", total_bytes) else {
        return (false, false);
    };
    let truthy = |v: Option<String>| matches!(v.as_deref(), Some("1" | "true"));
    let (mut date1904, mut recalc) = (false, false);
    let mut reader = XmlReader::from_str(&xml);
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => match e.local_name().as_ref() {
                "workbookPr" => date1904 = truthy(xml_attr(&e, "date1904")),
                "calcPr" => recalc = truthy(xml_attr(&e, "fullCalcOnLoad")),
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => return (date1904, recalc),
            _ => {}
        }
    }
}

pub fn read_xlsx_formats<R: Read + Seek>(reader: R) -> WorkbookFormats {
    let Ok(mut zip) = ZipArchive::new(reader) else {
        return WorkbookFormats::default();
    };
    let total_bytes = Arc::new(AtomicU64::new(0));
    let (date1904, recalc_on_open) = xlsx_workbook_flags(&mut zip, Arc::clone(&total_bytes));
    let mut out = WorkbookFormats {
        date1904,
        recalc_on_open,
        ..Default::default()
    };
    let xfs = read_zip_str(&mut zip, "xl/styles.xml", Arc::clone(&total_bytes))
        .map(|x| style_codes(&x))
        .unwrap_or_default();
    let shared = read_zip_str(&mut zip, "xl/sharedStrings.xml", Arc::clone(&total_bytes))
        .map(|x| read_shared_strings(&x))
        .unwrap_or_default();
    for (name, part) in xlsx_sheet_parts(&mut zip, Arc::clone(&total_bytes)) {
        if let Some(xml) = read_zip_str(&mut zip, &part, Arc::clone(&total_bytes)) {
            out.sheets
                .insert(name, sheet_cell_styles(&xml, &xfs, &shared));
        }
    }
    out
}

// ==================== XLSB & BIFF8 (.xls) Binary Format Readers ====================

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?]))
}

fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *b.get(i)?,
        *b.get(i + 1)?,
        *b.get(i + 2)?,
        *b.get(i + 3)?,
    ]))
}

#[derive(Default)]
struct FmtBuilder {
    out: SheetFormats,
    index: HashMap<String, u32>,
}

impl FmtBuilder {
    fn put(&mut self, pos: (u32, u32), code: &str) {
        if code == "#0" {
            return;
        }
        let next = self.out.codes.len() as u32;
        let i = *self.index.entry(code.to_string()).or_insert_with(|| {
            self.out.codes.push(code.to_string());
            next
        });
        self.out.cells.insert(pos, i);
    }
}

fn code_for_id(id: u32, custom: &HashMap<u32, String>) -> String {
    custom.get(&id).cloned().unwrap_or_else(|| format!("#{id}"))
}

struct XlsbRecords<'a> {
    b: &'a [u8],
    pos: usize,
}

impl<'a> Iterator for XlsbRecords<'a> {
    type Item = (u16, &'a [u8]);
    fn next(&mut self) -> Option<Self::Item> {
        let mut byte = || {
            let v = *self.b.get(self.pos)?;
            self.pos += 1;
            Some(v)
        };
        let b0 = byte()?;
        let typ = if b0 & 0x80 != 0 {
            (b0 & 0x7F) as u16 | (((byte()? & 0x7F) as u16) << 7)
        } else {
            b0 as u16
        };
        let mut len = 0usize;
        for i in 0..4 {
            let v = byte()?;
            len |= ((v & 0x7F) as usize) << (7 * i);
            if v & 0x80 == 0 {
                break;
            }
        }
        let data = self.b.get(self.pos..self.pos + len)?;
        self.pos += len;
        Some((typ, data))
    }
}

fn wide_str(b: &[u8]) -> Option<String> {
    let n = u32_at(b, 0)? as usize;
    let bytes = b.get(4..4 + n.checked_mul(2)?)?;
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    Some(String::from_utf16_lossy(&units))
}

fn xlsb_error_text(code: u8) -> Option<&'static str> {
    Some(match code {
        0x00 => "#NULL!",
        0x07 => "#DIV/0!",
        0x0F => "#VALUE!",
        0x17 => "#REF!",
        0x1D => "#NAME?",
        0x24 => "#NUM!",
        0x2A => "#N/A",
        0x2B => "#DATA!",
        _ => return None,
    })
}

pub fn read_xlsb_formats<R: Read + Seek>(reader: R) -> WorkbookFormats {
    let Ok(mut zip) = ZipArchive::new(reader) else {
        return WorkbookFormats::default();
    };
    let total_bytes = Arc::new(AtomicU64::new(0));
    let wb_bin = read_zip_vec(&mut zip, "xl/workbook.bin", Arc::clone(&total_bytes));
    let date1904 = wb_bin
        .as_deref()
        .and_then(|wb| {
            (XlsbRecords { b: wb, pos: 0 })
                .find(|(t, _)| *t == 0x0099)
                .and_then(|(_, d)| d.first().copied())
        })
        .is_some_and(|f| f & 0x01 != 0);

    let mut out = WorkbookFormats {
        date1904,
        ..Default::default()
    };

    let Some(styles) = read_zip_vec(&mut zip, "xl/styles.bin", Arc::clone(&total_bytes)) else {
        return out;
    };
    let mut custom = HashMap::new();
    let mut xfs = Vec::new();
    let mut in_cell_xfs = false;
    for (typ, d) in (XlsbRecords { b: &styles, pos: 0 }) {
        match typ {
            0x002C => {
                if let (Some(id), Some(code)) = (u16_at(d, 0), d.get(2..).and_then(wide_str)) {
                    custom.insert(id as u32, code);
                }
            }
            0x0269 => in_cell_xfs = true,
            0x026A => in_cell_xfs = false,
            0x002F if in_cell_xfs => {
                xfs.push(code_for_id(u16_at(d, 2).unwrap_or(0) as u32, &custom))
            }
            _ => {}
        }
    }

    let rels = read_relationships(
        &mut zip,
        "xl/_rels/workbook.bin.rels",
        Arc::clone(&total_bytes),
    );
    let mut parts = Vec::new();
    if let Some(wb) = wb_bin {
        for (typ, d) in (XlsbRecords { b: &wb, pos: 0 }) {
            if typ != 0x009C {
                continue;
            }
            let Some(rel_len) = u32_at(d, 8) else {
                continue;
            };
            if rel_len == 0xFFFF_FFFF {
                continue;
            }
            let Some(rel) = wide_str(&d[8..]) else {
                continue;
            };
            let name_at = 12 + rel_len as usize * 2;
            let Some(name) = d.get(name_at..).and_then(wide_str) else {
                continue;
            };
            if let Some(part) = rels.get(&rel) {
                parts.push((name, part.clone()));
            }
        }
    }

    for (name, part) in parts {
        if let Some(data) = read_zip_vec(&mut zip, &part, Arc::clone(&total_bytes)) {
            let mut b = FmtBuilder::default();
            let mut row = 0u32;
            for (typ, d) in (XlsbRecords { b: &data, pos: 0 }) {
                match typ {
                    0x0000 => row = u32_at(d, 0).unwrap_or(row),
                    0x0001..=0x000B => {
                        let empty_text = typ == 0x0008 && u32_at(d, 8) == Some(0);
                        if typ != 0x0001 && !empty_text {
                            b.out.valued += 1;
                        }
                        if typ == 0x000B
                            && let (Some(col), Some(code)) =
                                (u32_at(d, 0), d.get(8).and_then(|&e| xlsb_error_text(e)))
                        {
                            b.out.errors.push(((row, col), code));
                        }
                        if let (Some(col), Some(lo), Some(hi)) =
                            (u32_at(d, 0), u16_at(d, 4), d.get(6))
                        {
                            let ixfe = lo as usize | ((*hi as usize) << 16);
                            if let Some(code) = xfs.get(ixfe) {
                                b.put((row, col), code);
                            }
                        }
                    }
                    0x00B0 => {
                        if let (Some(r1), Some(r2), Some(c1), Some(c2)) =
                            (u32_at(d, 0), u32_at(d, 4), u32_at(d, 8), u32_at(d, 12))
                        {
                            b.out.merges.push((r1, c1, r2, c2));
                        }
                    }
                    _ => {}
                }
            }
            out.sheets.insert(name, b.out);
        }
    }
    out
}

struct BiffRecords<'a> {
    b: &'a [u8],
    pos: usize,
}

impl<'a> Iterator for BiffRecords<'a> {
    type Item = (u16, &'a [u8]);
    fn next(&mut self) -> Option<Self::Item> {
        let typ = u16_at(self.b, self.pos)?;
        let len = u16_at(self.b, self.pos + 2)? as usize;
        let data = self.b.get(self.pos + 4..self.pos + 4 + len)?;
        self.pos += 4 + len;
        Some((typ, data))
    }
}

fn biff_string(d: &[u8], short: bool, enc: &'static encoding_rs::Encoding) -> Option<String> {
    let (n, at) = if short {
        (*d.first()? as usize, 1)
    } else {
        (u16_at(d, 0)? as usize, 2)
    };
    let flags = *d.get(at)?;
    let body = &d[at + 1..];
    if flags & 0x01 != 0 {
        let bytes = body.get(..n.checked_mul(2)?)?;
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        Some(String::from_utf16_lossy(&units))
    } else {
        Some(
            enc.decode_without_bom_handling(body.get(..n)?)
                .0
                .into_owned(),
        )
    }
}

pub fn read_xls_formats<R: Read + Seek>(reader: R) -> WorkbookFormats {
    let Ok(mut cfb) = cfb::CompoundFile::open(reader) else {
        return WorkbookFormats::default();
    };
    let mut stream = Vec::new();
    let ok = ["Workbook", "Book"].iter().any(|n| {
        cfb.open_stream(n)
            .and_then(|mut s| s.read_to_end(&mut stream))
            .is_ok()
    });
    if !ok {
        return WorkbookFormats::default();
    }
    let mut date1904 = false;
    let mut enc: &'static encoding_rs::Encoding = encoding_rs::WINDOWS_1252;
    let mut custom = HashMap::new();
    let mut xfs: Vec<String> = Vec::new();
    let mut sheets: Vec<(usize, String)> = Vec::new();

    for (typ, d) in (BiffRecords { b: &stream, pos: 0 }) {
        match typ {
            0x0042 => {
                if let Some(e) = u16_at(d, 0)
                    .filter(|&cp| cp != 1200)
                    .and_then(codepage::to_encoding)
                {
                    enc = e;
                }
            }
            0x041E => {
                if let (Some(id), Some(code)) = (
                    u16_at(d, 0),
                    d.get(2..).and_then(|s| biff_string(s, false, enc)),
                ) {
                    custom.insert(id as u32, code);
                }
            }
            0x00E0 => xfs.push(code_for_id(u16_at(d, 2).unwrap_or(0) as u32, &custom)),
            0x0085 => {
                if let (Some(pos), Some(name)) = (
                    u32_at(d, 0),
                    d.get(6..).and_then(|s| biff_string(s, true, enc)),
                ) {
                    sheets.push((pos as usize, name));
                }
            }
            0x0022 => date1904 = u16_at(d, 0) == Some(1),
            0x000A => break,
            _ => {}
        }
    }

    let mut out = WorkbookFormats {
        date1904,
        ..Default::default()
    };
    for (pos, name) in sheets {
        let Some(sub) = stream.get(pos..) else {
            continue;
        };
        let mut b = FmtBuilder::default();
        for (typ, d) in (BiffRecords { b: sub, pos: 0 }) {
            match typ {
                0x0203 | 0x0204 | 0x0205 | 0x027E | 0x00FD | 0x0006 | 0x0201 => {
                    let empty_text = typ == 0x0006
                        && d.get(6) == Some(&3)
                        && d.get(12..14) == Some(&[0xFF, 0xFF][..]);
                    if typ != 0x0201 && !empty_text {
                        b.out.valued += 1;
                    }
                    if let (Some(r), Some(c), Some(x)) = (u16_at(d, 0), u16_at(d, 2), u16_at(d, 4))
                        && let Some(code) = xfs.get(x as usize)
                    {
                        b.put((r as u32, c as u32), code);
                    }
                }
                0x00BD | 0x00BE => {
                    let (Some(r), Some(first)) = (u16_at(d, 0), u16_at(d, 2)) else {
                        continue;
                    };
                    let step = if typ == 0x00BD { 6 } else { 2 };
                    if typ == 0x00BD {
                        b.out.valued += d.len().saturating_sub(6) / 6;
                    }
                    let body = &d[4..d.len().saturating_sub(2)];
                    for (i, chunk) in body.chunks(step).enumerate() {
                        if let Some(code) = u16_at(chunk, 0).and_then(|x| xfs.get(x as usize)) {
                            b.put((r as u32, first as u32 + i as u32), code);
                        }
                    }
                }
                0x000A => break,
                _ => {}
            }
        }
        out.sheets.insert(name, b.out);
    }
    out
}

// ==================== Calamine Workbook Reader ====================

fn format_iso_datetime(iso: &str) -> String {
    let trimmed = iso.trim_end_matches('Z');
    let trimmed = trimmed.split('.').next().unwrap_or(trimmed);
    let (date, time) = trimmed.split_once('T').unwrap_or((trimmed, ""));
    if date.is_empty() || date.starts_with("1899-12-3") {
        return time.to_string();
    }
    if time.is_empty() || time == "00:00:00" || time == "00:00" {
        return date.to_string();
    }
    format!("{date} {time}")
}

fn to_grid_cell(cell: &Data) -> GridCell {
    match cell {
        Data::Empty => GridCell::Null,
        Data::String(s) if s.is_empty() => GridCell::Null,
        Data::String(s) => GridCell::Text(s.clone()),
        Data::Float(f) => GridCell::Number(*f),
        Data::Int(i) => GridCell::Number(*i as f64),
        Data::Bool(b) => GridCell::Bool(*b),
        Data::DateTime(dt) => {
            let serial = dt.as_f64();
            if serial < 0.0 {
                return GridCell::Number(serial);
            }
            match crate::ops::numeric_date::excel_serial_to_text(serial, false) {
                Some(date) => GridCell::Date {
                    date,
                    serial: Some(serial),
                },
                None => GridCell::Number(serial),
            }
        }
        Data::DateTimeIso(s) => GridCell::Date {
            date: format_iso_datetime(s),
            serial: None,
        },
        Data::DurationIso(s) => GridCell::Text(s.clone()),
        Data::Error(e) => GridCell::Error {
            error: e.to_string(),
        },
    }
}

fn range_to_grid(range: &Range<Data>) -> (Vec<Vec<GridCell>>, (u32, u32)) {
    let Some(start) = range.start() else {
        return (Vec::new(), (0, 0));
    };
    let mut cells: Vec<Vec<GridCell>> = range
        .rows()
        .map(|row| {
            let mut out: Vec<GridCell> = row.iter().map(to_grid_cell).collect();
            while matches!(out.last(), Some(GridCell::Null)) {
                out.pop();
            }
            out
        })
        .collect();
    while matches!(cells.last(), Some(r) if r.is_empty()) {
        cells.pop();
    }
    (cells, start)
}

fn restore_errors(
    cells: &mut Vec<Vec<GridCell>>,
    origin: (u32, u32),
    errors: &[((u32, u32), &'static str)],
) -> (u32, u32) {
    if errors.is_empty() {
        return origin;
    }
    let start = if cells.is_empty() {
        (u32::MAX, u32::MAX)
    } else {
        origin
    };
    let new_origin = errors
        .iter()
        .fold(start, |o, &((r, c), _)| (o.0.min(r), o.1.min(c)));
    if !cells.is_empty() {
        let dr = (origin.0 - new_origin.0) as usize;
        let dc = (origin.1 - new_origin.1) as usize;
        cells.splice(0..0, std::iter::repeat_with(Vec::new).take(dr));
        for row in cells.iter_mut().filter(|r| !r.is_empty()) {
            row.splice(0..0, std::iter::repeat_with(|| GridCell::Null).take(dc));
        }
    }
    for &((r, c), text) in errors {
        let (r, c) = ((r - new_origin.0) as usize, (c - new_origin.1) as usize);
        if cells.len() <= r {
            cells.resize_with(r + 1, Vec::new);
        }
        let row = &mut cells[r];
        if row.len() <= c {
            row.resize_with(c + 1, || GridCell::Null);
        }
        if row[c] == GridCell::Null {
            row[c] = GridCell::Error {
                error: text.to_string(),
            };
        }
    }
    new_origin
}

fn apply_excel_text(
    cells: &mut [Vec<GridCell>],
    origin: (u32, u32),
    texts: &HashMap<(u32, u32), String>,
) {
    for (&(r, c), text) in texts {
        let (Some(r), Some(c)) = (r.checked_sub(origin.0), c.checked_sub(origin.1)) else {
            continue;
        };
        if let Some(cell @ GridCell::Text(_)) = cells
            .get_mut(r as usize)
            .and_then(|row| row.get_mut(c as usize))
        {
            *cell = if text.is_empty() {
                GridCell::Null
            } else {
                GridCell::Text(text.clone())
            };
        }
    }
}

fn grid_cell_count(cells: &[Vec<GridCell>]) -> usize {
    cells
        .iter()
        .map(|r| r.iter().filter(|c| **c != GridCell::Null).count())
        .sum()
}

fn grid_formats(
    cells: &[Vec<GridCell>],
    origin: (u32, u32),
    f: SheetFormats,
) -> (Vec<String>, Vec<Vec<i32>>) {
    let grid = cells
        .iter()
        .enumerate()
        .map(|(r, row)| {
            (0..row.len())
                .map(|c| {
                    f.cells
                        .get(&(origin.0 + r as u32, origin.1 + c as u32))
                        .map_or(-1, |&i| i as i32)
                })
                .collect()
        })
        .collect();
    (f.codes, grid)
}

fn relative_merges(dims: &[calamine::Dimensions], origin: (u32, u32)) -> Vec<MergeRange> {
    dims.iter()
        .filter(|d| d.end.0 >= origin.0 && d.end.1 >= origin.1)
        .map(|d| {
            [
                d.start.0.saturating_sub(origin.0),
                d.start.1.saturating_sub(origin.1),
                d.end.0 - origin.0,
                d.end.1 - origin.1,
            ]
        })
        .collect()
}

fn sheet_merges<RS: Read + Seek>(
    workbook: &mut Sheets<RS>,
    name: &str,
) -> Vec<calamine::Dimensions> {
    match workbook {
        Sheets::Xlsx(x) => x.merge_cells_by_sheet_name(name).unwrap_or_default(),
        Sheets::Xls(x) => x.merge_cells_by_sheet_name(name).unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn sheet_formulas<RS: Read + Seek>(
    workbook: &mut Sheets<RS>,
    name: &str,
    values: &Range<Data>,
    errors: &[((u32, u32), &'static str)],
    origin: (u32, u32),
) -> (Vec<(u32, u32, String)>, usize) {
    let Ok(formulas) = workbook.worksheet_formula(name) else {
        return (Vec::new(), 0);
    };
    let Some((fr, fc)) = formulas.start() else {
        return (Vec::new(), 0);
    };
    let mut out = Vec::new();
    let mut uncached = 0;
    for (r, c, f) in formulas.used_cells() {
        if f.is_empty() {
            continue;
        }
        let (row, col) = (fr + r as u32, fc + c as u32);
        if f.trim() != "\"\"" {
            let cached = values.get_value((row, col));
            let empty = matches!(cached, None | Some(Data::Empty))
                || matches!(cached, Some(Data::String(s)) if s.is_empty());
            if empty && !errors.iter().any(|(pos, _)| *pos == (row, col)) {
                uncached += 1;
            }
        }
        if row >= origin.0 && col >= origin.1 {
            out.push((row - origin.0, col - origin.1, f.clone()));
        }
    }
    (out, uncached)
}

fn spread_array_formulas(
    formulas: &mut Vec<(u32, u32, String)>,
    origin: (u32, u32),
    arrays: &[(u32, u32, u32, u32)],
) {
    if arrays.is_empty() {
        return;
    }
    let mut at: HashMap<(u32, u32), usize> = formulas
        .iter()
        .enumerate()
        .map(|(i, (r, c, _))| ((*r, *c), i))
        .collect();
    for &(r1, c1, r2, c2) in arrays {
        let (Some(fr), Some(fc)) = (r1.checked_sub(origin.0), c1.checked_sub(origin.1)) else {
            continue;
        };
        let Some(text) = at.get(&(fr, fc)).map(|&i| formulas[i].2.clone()) else {
            continue;
        };
        for r in r1..=r2 {
            for c in c1..=c2 {
                let pos = (r - origin.0, c - origin.1);
                if let std::collections::hash_map::Entry::Vacant(e) = at.entry(pos) {
                    e.insert(formulas.len());
                    formulas.push((pos.0, pos.1, text.clone()));
                }
            }
        }
    }
}

pub enum ExcelReadOutcome {
    Parsed(RawWorkbook),
    NeedsFallback(String),
}

fn open_sheets_by_ext(path: &Path) -> Result<Sheets<BufReader<std::fs::File>>, String> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let open_reader = || {
        open_shared_readonly(path)
            .map(BufReader::new)
            .map_err(|e| e.message)
    };

    match ext.as_str() {
        "xlsx" | "xlsm" => {
            if let Ok(x) = calamine::Xlsx::new(open_reader()?) {
                return Ok(Sheets::Xlsx(x));
            }
            if let Ok(x) = calamine::Xls::new(open_reader()?) {
                return Ok(Sheets::Xls(x));
            }
            calamine::Xlsx::new(open_reader()?)
                .map(Sheets::Xlsx)
                .map_err(|e| e.to_string())
        }
        "xlsb" => calamine::Xlsb::new(open_reader()?)
            .map(Sheets::Xlsb)
            .map_err(|e| e.to_string()),
        "xls" => {
            if let Ok(x) = calamine::Xls::new(open_reader()?) {
                return Ok(Sheets::Xls(x));
            }
            if let Ok(x) = calamine::Xlsx::new(open_reader()?) {
                return Ok(Sheets::Xlsx(x));
            }
            calamine::Xls::new(open_reader()?)
                .map(Sheets::Xls)
                .map_err(|e| e.to_string())
        }
        "ods" => calamine::Ods::new(open_reader()?)
            .map(Sheets::Ods)
            .map_err(|e| e.to_string()),
        _ => calamine::Xlsx::new(open_reader()?)
            .map(Sheets::Xlsx)
            .map_err(|e| e.to_string()),
    }
}

pub fn read_binary_workbook(path: &Path) -> AppResult<ExcelReadOutcome> {
    let mut workbook = match open_sheets_by_ext(path) {
        Ok(wb) => wb,
        Err(msg) => {
            let lower = msg.to_ascii_lowercase();
            if lower.contains("password") || lower.contains("encrypt") {
                return Err(AppError::encrypted_file(
                    "该文件受密码保护，请先在 Excel 中取消密码保护并保存后再导入",
                ));
            }
            return Ok(ExcelReadOutcome::NeedsFallback(format!(
                "calamine 无法打开，转交兜底解析：{msg}"
            )));
        }
    };

    let open_fmt = || open_shared_readonly(path).map(BufReader::new);
    let mut wb_formats = match &workbook {
        Sheets::Xlsx(_) => open_fmt().map(read_xlsx_formats).unwrap_or_default(),
        Sheets::Xlsb(_) => open_fmt().map(read_xlsb_formats).unwrap_or_default(),
        Sheets::Xls(_) => open_fmt().map(read_xls_formats).unwrap_or_default(),
        Sheets::Ods(_) => WorkbookFormats::default(),
    };

    let date1904 = wb_formats.date1904;
    let recalc_on_open = wb_formats.recalc_on_open;
    let mut sheet_formats = std::mem::take(&mut wb_formats.sheets);
    let metadata: Vec<calamine::Sheet> = workbook.sheets_metadata().to_vec();

    let mut sheets = Vec::new();
    let mut notices = Vec::new();
    let mut lost_cells = false;
    let mut formulas_pending = false;

    for meta in metadata {
        if meta.typ != SheetType::WorkSheet {
            continue;
        }
        let range = match workbook.worksheet_range(&meta.name) {
            Ok(r) => r,
            Err(e) => {
                notices.push(format!("工作表「{}」读取失败，已跳过：{e}", meta.name));
                continue;
            }
        };
        let (mut cells, mut origin) = range_to_grid(&range);
        if let Some(f) = sheet_formats.get(&meta.name) {
            origin = restore_errors(&mut cells, origin, &f.errors);
            apply_excel_text(&mut cells, origin, &f.texts);
        }
        let mut merge_dims = sheet_merges(&mut workbook, &meta.name);
        let errors = sheet_formats
            .get(&meta.name)
            .map_or(&[][..], |f| f.errors.as_slice());
        let (mut formulas, uncached_formulas) =
            sheet_formulas(&mut workbook, &meta.name, &range, errors, origin);
        if !matches!(workbook, Sheets::Xlsx(_)) {
            formulas_pending = true;
            formulas.clear();
        }
        if let Some(f) = sheet_formats.get(&meta.name) {
            spread_array_formulas(&mut formulas, origin, &f.arrays);
        }
        let (formats, cell_formats) = match sheet_formats.remove(&meta.name) {
            Some(mut f) => {
                lost_cells |= f.valued > grid_cell_count(&cells);
                merge_dims.extend(f.merges.drain(..).map(|(r1, c1, r2, c2)| {
                    calamine::Dimensions {
                        start: (r1, c1),
                        end: (r2, c2),
                    }
                }));
                grid_formats(&cells, origin, f)
            }
            None => (Vec::new(), Vec::new()),
        };
        let merges = relative_merges(&merge_dims, origin);
        sheets.push(RawSheet {
            name: meta.name,
            hidden: meta.visible != SheetVisible::Visible,
            origin: [origin.0, origin.1],
            cells,
            merges,
            uncached_formulas,
            formats,
            cell_formats,
            formulas,
        });
    }

    if lost_cells {
        return Ok(ExcelReadOutcome::NeedsFallback(
            "检测到二进制表格缺少行头索引，转交隔离兜底解析".to_string(),
        ));
    }

    Ok(ExcelReadOutcome::Parsed(RawWorkbook {
        sheets,
        notices,
        date1904,
        formulas_pending: if formulas_pending { Some(true) } else { None },
        recalc_on_open: if recalc_on_open { Some(true) } else { None },
    }))
}

// ==================== Pure-Rust HTML Table Parser (Pseudo-.xls & Clipboard HTML) ====================

/// Parse HTML `<table>` preserving every cell as verbatim text (`GridCell::Text`) including
/// leading zeros, thousands separators, and `&nbsp;` -> `\u{00A0}` (SRS §5.1.2).
pub fn parse_html_table_workbook(html: &str, default_sheet_name: &str) -> AppResult<RawWorkbook> {
    let mut reader = XmlReader::from_str(html);
    reader.config_mut().check_end_names = false;
    reader.config_mut().trim_text(false);

    let empty_entities = HashMap::new();
    let mut budget = 200_000_i64.saturating_add((html.len() as i64).saturating_mul(20));

    let mut tables: Vec<RawSheet> = Vec::new();
    let mut in_table = false;
    let mut in_tr = false;
    let mut in_cell = false;
    let mut skip_depth = 0usize;

    let mut cur_rows: Vec<Vec<GridCell>> = Vec::new();
    let mut cur_merges: Vec<MergeRange> = Vec::new();
    let mut occupied: HashMap<(usize, usize), bool> = HashMap::new();
    let mut cur_row_idx = 0usize;
    let mut cur_col_idx = 0usize;
    let mut cur_colspan = 1usize;
    let mut cur_rowspan = 1usize;
    let mut cell_buf = String::new();

    let flush_cell = |rows: &mut Vec<Vec<GridCell>>,
                      merges: &mut Vec<MergeRange>,
                      occ: &mut HashMap<(usize, usize), bool>,
                      r_idx: usize,
                      c_idx: &mut usize,
                      colspan: usize,
                      rowspan: usize,
                      buf: &mut String| {
        while occ.contains_key(&(r_idx, *c_idx)) {
            *c_idx += 1;
        }
        let start_c = *c_idx;
        let text = buf
            .trim_matches(|c: char| c == ' ' || c == '\t' || c == '\r' || c == '\n')
            .to_string();
        buf.clear();

        if rows.len() <= r_idx {
            rows.resize_with(r_idx + 1, Vec::new);
        }
        if rows[r_idx].len() <= start_c {
            rows[r_idx].resize(start_c + 1, GridCell::Null);
        }
        rows[r_idx][start_c] = if text.is_empty() {
            GridCell::Null
        } else {
            GridCell::Text(text)
        };

        for dr in 0..rowspan {
            for dc in 0..colspan {
                occ.insert((r_idx + dr, start_c + dc), true);
            }
        }
        if colspan > 1 || rowspan > 1 {
            merges.push([
                r_idx as u32,
                start_c as u32,
                (r_idx + rowspan - 1) as u32,
                (start_c + colspan - 1) as u32,
            ]);
        }
        *c_idx = start_c + colspan;
    };

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let tag = e.local_name().as_ref().to_ascii_lowercase();
                if matches!(tag.as_str(), "script" | "style") {
                    skip_depth += 1;
                    continue;
                }
                if skip_depth > 0 {
                    continue;
                }
                match tag.as_str() {
                    "table" => {
                        in_table = true;
                        cur_rows.clear();
                        cur_merges.clear();
                        occupied.clear();
                        cur_row_idx = 0;
                    }
                    "tr" if in_table => {
                        if in_cell {
                            flush_cell(
                                &mut cur_rows,
                                &mut cur_merges,
                                &mut occupied,
                                cur_row_idx,
                                &mut cur_col_idx,
                                cur_colspan,
                                cur_rowspan,
                                &mut cell_buf,
                            );
                            in_cell = false;
                        }
                        if in_tr {
                            cur_row_idx += 1;
                        }
                        in_tr = true;
                        cur_col_idx = 0;
                    }
                    "td" | "th" if in_table => {
                        if in_cell {
                            flush_cell(
                                &mut cur_rows,
                                &mut cur_merges,
                                &mut occupied,
                                cur_row_idx,
                                &mut cur_col_idx,
                                cur_colspan,
                                cur_rowspan,
                                &mut cell_buf,
                            );
                        }
                        if !in_tr {
                            in_tr = true;
                            cur_col_idx = 0;
                        }
                        in_cell = true;
                        cell_buf.clear();
                        cur_colspan = xml_attr(&e, "colspan")
                            .and_then(|v| v.parse::<usize>().ok())
                            .filter(|&n| (1..=64).contains(&n))
                            .unwrap_or(1);
                        cur_rowspan = xml_attr(&e, "rowspan")
                            .and_then(|v| v.parse::<usize>().ok())
                            .filter(|&n| (1..=1024).contains(&n))
                            .unwrap_or(1);
                    }
                    "br" if in_cell => cell_buf.push('\n'),
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                if skip_depth > 0 {
                    continue;
                }
                let tag = e.local_name().as_ref().to_ascii_lowercase();
                if tag == "br" && in_cell {
                    cell_buf.push('\n');
                } else if matches!(tag.as_str(), "td" | "th") && in_table {
                    if !in_tr {
                        in_tr = true;
                        cur_col_idx = 0;
                    }
                    let cs = xml_attr(&e, "colspan")
                        .and_then(|v| v.parse::<usize>().ok())
                        .filter(|&n| (1..=64).contains(&n))
                        .unwrap_or(1);
                    let rs = xml_attr(&e, "rowspan")
                        .and_then(|v| v.parse::<usize>().ok())
                        .filter(|&n| (1..=1024).contains(&n))
                        .unwrap_or(1);
                    cell_buf.clear();
                    flush_cell(
                        &mut cur_rows,
                        &mut cur_merges,
                        &mut occupied,
                        cur_row_idx,
                        &mut cur_col_idx,
                        cs,
                        rs,
                        &mut cell_buf,
                    );
                }
            }
            Ok(Event::Text(t)) if in_cell && skip_depth == 0 => {
                let decoded = decode_xml_entities(t.as_ref(), &empty_entities, &mut budget, 0)?;
                cell_buf.push_str(&decoded);
            }
            Ok(Event::GeneralRef(gr)) if in_cell && skip_depth == 0 => {
                let token = format!("&{};", gr.as_ref());
                let decoded = decode_xml_entities(&token, &empty_entities, &mut budget, 0)?;
                cell_buf.push_str(&decoded);
            }
            Ok(Event::CData(c)) if in_cell && skip_depth == 0 => {
                cell_buf.push_str(c.as_ref());
            }
            Ok(Event::End(e)) => {
                let tag = e.local_name().as_ref().to_ascii_lowercase();
                if matches!(tag.as_str(), "script" | "style") {
                    skip_depth = skip_depth.saturating_sub(1);
                    continue;
                }
                if skip_depth > 0 {
                    continue;
                }
                match tag.as_str() {
                    "td" | "th" if in_cell => {
                        flush_cell(
                            &mut cur_rows,
                            &mut cur_merges,
                            &mut occupied,
                            cur_row_idx,
                            &mut cur_col_idx,
                            cur_colspan,
                            cur_rowspan,
                            &mut cell_buf,
                        );
                        in_cell = false;
                    }
                    "tr" if in_tr => {
                        if in_cell {
                            flush_cell(
                                &mut cur_rows,
                                &mut cur_merges,
                                &mut occupied,
                                cur_row_idx,
                                &mut cur_col_idx,
                                cur_colspan,
                                cur_rowspan,
                                &mut cell_buf,
                            );
                            in_cell = false;
                        }
                        in_tr = false;
                        cur_row_idx += 1;
                    }
                    "table" if in_table => {
                        if in_cell {
                            flush_cell(
                                &mut cur_rows,
                                &mut cur_merges,
                                &mut occupied,
                                cur_row_idx,
                                &mut cur_col_idx,
                                cur_colspan,
                                cur_rowspan,
                                &mut cell_buf,
                            );
                            in_cell = false;
                        }
                        in_tr = false;
                        in_table = false;
                        if !cur_rows.is_empty() {
                            let name = if tables.is_empty() {
                                default_sheet_name.to_string()
                            } else {
                                format!("{default_sheet_name}_{}", tables.len() + 1)
                            };
                            tables.push(RawSheet {
                                name,
                                hidden: false,
                                origin: [0, 0],
                                cells: std::mem::take(&mut cur_rows),
                                merges: std::mem::take(&mut cur_merges),
                                uncached_formulas: 0,
                                formats: Vec::new(),
                                cell_formats: Vec::new(),
                                formulas: Vec::new(),
                            });
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(_) => break,
        }
    }

    if !cur_rows.is_empty() {
        tables.push(RawSheet {
            name: default_sheet_name.to_string(),
            hidden: false,
            origin: [0, 0],
            cells: cur_rows,
            merges: cur_merges,
            uncached_formulas: 0,
            formats: Vec::new(),
            cell_formats: Vec::new(),
            formulas: Vec::new(),
        });
    }

    if tables.is_empty() {
        return Err(AppError::invalid_input("HTML 文件中未检测到有效表格内容"));
    }

    Ok(RawWorkbook {
        sheets: tables,
        notices: Vec::new(),
        date1904: false,
        formulas_pending: None,
        recalc_on_open: None,
    })
}

// ==================== Pure-Rust Excel 2003 SpreadsheetML XML Parser ====================

pub fn parse_spreadsheetml_workbook(xml: &str) -> AppResult<RawWorkbook> {
    let mut reader = XmlReader::from_str(xml);
    reader.config_mut().trim_text(false);

    let empty_entities = HashMap::new();
    let mut budget = 200_000_i64.saturating_add((xml.len() as i64).saturating_mul(20));

    let mut sheets: Vec<RawSheet> = Vec::new();
    let mut cur_name: Option<String> = None;
    let mut cur_rows: Vec<Vec<GridCell>> = Vec::new();
    let mut cur_merges: Vec<MergeRange> = Vec::new();
    let mut cur_formulas: Vec<(u32, u32, String)> = Vec::new();

    let mut cur_row_idx: usize = 0;
    let mut in_row = false;
    let mut cur_col_idx: usize = 0;
    let mut in_cell = false;
    let mut in_data = false;
    let mut data_type = String::new();
    let mut data_buf = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => match e.local_name().as_ref() {
                "Worksheet" => {
                    cur_name =
                        xml_attr(&e, "Name").or_else(|| Some(format!("Sheet{}", sheets.len() + 1)));
                    cur_rows.clear();
                    cur_merges.clear();
                    cur_formulas.clear();
                    cur_row_idx = 0;
                }
                "Row" if cur_name.is_some() => {
                    if let Some(idx) = xml_attr(&e, "Index").and_then(|v| v.parse::<usize>().ok()) {
                        cur_row_idx = idx.saturating_sub(1);
                    }
                    in_row = true;
                    cur_col_idx = 0;
                }
                "Cell" if in_row => {
                    if let Some(idx) = xml_attr(&e, "Index").and_then(|v| v.parse::<usize>().ok()) {
                        cur_col_idx = idx.saturating_sub(1);
                    }
                    let merge_across = xml_attr(&e, "MergeAcross")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(0);
                    let merge_down = xml_attr(&e, "MergeDown")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(0);
                    if merge_across > 0 || merge_down > 0 {
                        cur_merges.push([
                            cur_row_idx as u32,
                            cur_col_idx as u32,
                            (cur_row_idx + merge_down) as u32,
                            (cur_col_idx + merge_across) as u32,
                        ]);
                    }
                    if let Some(formula) = xml_attr(&e, "Formula") {
                        let f = formula.strip_prefix('=').unwrap_or(&formula);
                        if !f.is_empty() {
                            cur_formulas.push((
                                cur_row_idx as u32,
                                cur_col_idx as u32,
                                f.to_string(),
                            ));
                        }
                    }
                    in_cell = true;
                    data_buf.clear();
                }
                "Data" if in_cell => {
                    in_data = true;
                    data_type = xml_attr(&e, "Type").unwrap_or_else(|| "String".to_string());
                    data_buf.clear();
                }
                _ => {}
            },
            Ok(Event::Empty(e)) => {
                if e.local_name().as_ref() == "Cell" && in_row {
                    if let Some(idx) = xml_attr(&e, "Index").and_then(|v| v.parse::<usize>().ok()) {
                        cur_col_idx = idx.saturating_sub(1);
                    }
                    let merge_across = xml_attr(&e, "MergeAcross")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(0);
                    cur_col_idx += 1 + merge_across;
                }
            }
            Ok(Event::Text(t)) if in_data => {
                let decoded = decode_xml_entities(t.as_ref(), &empty_entities, &mut budget, 0)?;
                data_buf.push_str(&decoded);
            }
            Ok(Event::GeneralRef(gr)) if in_data => {
                let token = format!("&{};", gr.as_ref());
                let decoded = decode_xml_entities(&token, &empty_entities, &mut budget, 0)?;
                data_buf.push_str(&decoded);
            }
            Ok(Event::CData(c)) if in_data => {
                data_buf.push_str(c.as_ref());
            }
            Ok(Event::End(e)) => match e.local_name().as_ref() {
                "Data" if in_data => {
                    in_data = false;
                    if cur_rows.len() <= cur_row_idx {
                        cur_rows.resize_with(cur_row_idx + 1, Vec::new);
                    }
                    if cur_rows[cur_row_idx].len() <= cur_col_idx {
                        cur_rows[cur_row_idx].resize(cur_col_idx + 1, GridCell::Null);
                    }
                    let cell = match data_type.as_str() {
                        "Number" => match data_buf.trim().parse::<f64>() {
                            Ok(n) if n.is_finite() => GridCell::Number(n),
                            _ => GridCell::Text(data_buf.clone()),
                        },
                        "Boolean" => GridCell::Bool(
                            data_buf.trim() == "1" || data_buf.trim().eq_ignore_ascii_case("true"),
                        ),
                        "DateTime" => GridCell::Date {
                            date: format_iso_datetime(data_buf.trim()),
                            serial: None,
                        },
                        "Error" => GridCell::Error {
                            error: data_buf.trim().to_string(),
                        },
                        _ => {
                            if data_buf.is_empty() {
                                GridCell::Null
                            } else {
                                GridCell::Text(data_buf.clone())
                            }
                        }
                    };
                    cur_rows[cur_row_idx][cur_col_idx] = cell;
                }
                "Cell" if in_cell => {
                    in_cell = false;
                    cur_col_idx += 1;
                }
                "Row" if in_row => {
                    in_row = false;
                    cur_row_idx += 1;
                }
                "Worksheet" => {
                    if let Some(name) = cur_name.take() {
                        sheets.push(RawSheet {
                            name,
                            hidden: false,
                            origin: [0, 0],
                            cells: std::mem::take(&mut cur_rows),
                            merges: std::mem::take(&mut cur_merges),
                            uncached_formulas: 0,
                            formats: Vec::new(),
                            cell_formats: Vec::new(),
                            formulas: std::mem::take(&mut cur_formulas),
                        });
                    }
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(err) => {
                return Err(AppError::invalid_input(format!(
                    "SpreadsheetML XML 解析失败：{err}"
                )));
            }
        }
    }

    if sheets.is_empty() {
        return Err(AppError::invalid_input("SpreadsheetML 中未检测到工作表"));
    }

    Ok(RawWorkbook {
        sheets,
        notices: Vec::new(),
        date1904: false,
        formulas_pending: None,
        recalc_on_open: None,
    })
}
