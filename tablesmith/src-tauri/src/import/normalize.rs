use std::collections::{HashMap, HashSet};

use crate::engine::ingest::NormalizedSheet;
use crate::engine::schema::{MAX_COLUMNS, MAX_ROWS};
use crate::error::{AppError, AppResult};
use crate::import::numfmt::{
    display_text_for_cell, is_date_format, resolve_format_code, serial_to_canonical_text,
};
use crate::ops::numeric_date::{
    format_f64_raw, parse_date_cell, parse_numeric_cell, trim_cell_ws,
};
use crate::types::{GridCell, MergeRange, RawSheet, RawWorkbook};

const HEADER_SCAN_ROWS: usize = 12;
const MAX_HEADER_ROWS: usize = 3;
const HEADER_MIN_FILL: f64 = 0.6;
const BLOCK_TITLE_MAX: usize = 24;

pub fn column_letter(index: usize) -> String {
    let mut n = index + 1;
    let mut out = String::new();
    while n > 0 {
        let rem = (n - 1) % 26;
        out.insert(0, (b'A' + rem as u8) as char);
        n = (n - 1) / 26;
    }
    out
}

pub fn unique_headers(raw: Vec<String>) -> Vec<String> {
    let mut used: HashSet<String> = HashSet::with_capacity(raw.len());
    raw.into_iter()
        .enumerate()
        .map(|(idx, name)| {
            let base = if name.trim().is_empty() {
                format!("未命名列_{}", idx + 1)
            } else {
                name
            };
            let mut candidate = base.clone();
            let mut n = 2usize;
            while used.contains(&candidate) {
                candidate = format!("{base}_{n}");
                n += 1;
            }
            used.insert(candidate.clone());
            candidate
        })
        .collect()
}

pub fn cell_to_raw_text(cell: &GridCell) -> String {
    match cell {
        GridCell::Null => String::new(),
        GridCell::Text(s) => s.clone(),
        GridCell::Number(n) => format_f64_raw(*n),
        GridCell::Bool(b) => {
            if *b {
                "TRUE".to_string()
            } else {
                "FALSE".to_string()
            }
        }
        GridCell::Date { date, .. } => date.clone(),
        GridCell::Error { error } => error.clone(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CellKind {
    Empty,
    Number,
    Date,
    Label,
}

fn looks_like_date_text(t: &str) -> bool {
    if parse_date_cell(t).is_some() {
        return true;
    }
    // Also recognize YYYY-MM, YYYY/M, YYYY年M月, HH:MM, HH:MM:SS for header/row profiling
    let bytes = t.as_bytes();
    if bytes.len() == 7
        && (bytes[4] == b'-' || bytes[4] == b'/')
        && bytes[0..4].iter().all(|b| b.is_ascii_digit())
        && bytes[5..7].iter().all(|b| b.is_ascii_digit())
    {
        return true;
    }
    if t.contains(':') && t.len() <= 8 {
        let parts: Vec<&str> = t.split(':').collect();
        if (parts.len() == 2 || parts.len() == 3)
            && parts.iter().all(|p| !p.is_empty() && p.len() <= 2 && p.bytes().all(|b| b.is_ascii_digit()))
        {
            return true;
        }
    }
    false
}

fn cell_kind(cell: &GridCell) -> CellKind {
    match cell {
        GridCell::Null => CellKind::Empty,
        GridCell::Number(_) => CellKind::Number,
        GridCell::Bool(_) => CellKind::Label,
        GridCell::Date { .. } => CellKind::Date,
        GridCell::Error { .. } => CellKind::Number,
        GridCell::Text(s) => {
            let t = trim_cell_ws(s);
            if t.is_empty() {
                CellKind::Empty
            } else if parse_numeric_cell(t).is_some() {
                CellKind::Number
            } else if looks_like_date_text(t) {
                CellKind::Date
            } else {
                CellKind::Label
            }
        }
    }
}

fn is_year_like(cell: &GridCell) -> bool {
    match cell {
        GridCell::Number(n) => n.fract() == 0.0 && *n >= 1900.0 && *n <= 2100.0,
        GridCell::Text(s) => {
            let t = s.trim();
            t.len() == 4
                && t.bytes().all(|b| b.is_ascii_digit())
                && t.parse::<u32>().is_ok_and(|y| (1900..=2100).contains(&y))
        }
        _ => false,
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct RowProfile {
    filled: usize,
    labels: usize,
    dates: usize,
    year_like: usize,
    numbers: usize,
}

fn profile_row(row: &[GridCell]) -> RowProfile {
    let mut p = RowProfile::default();
    for cell in row {
        match cell_kind(cell) {
            CellKind::Empty => {}
            CellKind::Label => {
                p.filled += 1;
                p.labels += 1;
            }
            CellKind::Date => {
                p.filled += 1;
                p.dates += 1;
            }
            CellKind::Number => {
                p.filled += 1;
                if is_year_like(cell) {
                    p.year_like += 1;
                } else {
                    p.numbers += 1;
                }
            }
        }
    }
    p
}

fn is_header_like(p: RowProfile, width: usize) -> bool {
    if p.labels == 0 {
        return false;
    }
    if p.numbers > 0 {
        // SRS §5.1.4: numeric share < 20%
        if p.filled == 0 || (p.numbers as f64 / p.filled as f64) >= 0.2 {
            return false;
        }
    }
    p.filled >= 2 || width == 1
}

fn is_banner(p: RowProfile) -> bool {
    p.filled == 1 && p.labels == 1
}

fn classify_dates(
    rows: &mut [Vec<GridCell>],
    resolved_codes: &[String],
    cell_formats: &[Vec<i32>],
    knows_formats: bool,
    date1904: bool,
) {
    for (r, row) in rows.iter_mut().enumerate() {
        for (c, cell) in row.iter_mut().enumerate() {
            let serial = match cell {
                GridCell::Number(n) => Some(*n),
                GridCell::Date { serial: Some(s), .. } => Some(*s),
                _ => None,
            };
            let Some(serial) = serial else { continue };
            let fmt_idx = cell_formats
                .get(r)
                .and_then(|fr| fr.get(c))
                .copied()
                .unwrap_or(-1);
            let code = if fmt_idx >= 0 {
                resolved_codes.get(fmt_idx as usize).map(String::as_str)
            } else {
                None
            };
            match code {
                None => {
                    if matches!(cell, GridCell::Date { .. }) && knows_formats {
                        *cell = GridCell::Number(serial);
                    }
                }
                Some(c_str) => {
                    let is_dt = is_date_format(c_str);
                    if is_dt && matches!(cell, GridCell::Number(_)) && serial >= 0.0 {
                        if let Some(text) = serial_to_canonical_text(serial, date1904) {
                            *cell = GridCell::Date {
                                date: text,
                                serial: Some(serial),
                            };
                        }
                    } else if !is_dt && matches!(cell, GridCell::Date { .. }) {
                        *cell = GridCell::Number(serial);
                    }
                }
            }
        }
    }
}

fn fill_vertical_merges(
    rows: &mut [Vec<GridCell>],
    cell_formats: &mut [Vec<i32>],
    merges: &[MergeRange],
) {
    for &[r1, c1, r2, _c2] in merges {
        if r2 <= r1 {
            continue;
        }
        let r1u = r1 as usize;
        let c1u = c1 as usize;
        let r2u = (r2 as usize).min(rows.len().saturating_sub(1));
        let anchor = rows
            .get(r1u)
            .and_then(|r| r.get(c1u))
            .cloned()
            .unwrap_or(GridCell::Null);
        if anchor == GridCell::Null {
            continue;
        }
        let anchor_fmt = cell_formats
            .get(r1u)
            .and_then(|r| r.get(c1u))
            .copied()
            .unwrap_or(-1);
        for r in (r1u + 1)..=r2u {
            if let Some(row) = rows.get_mut(r) {
                if let Some(slot) = row.get_mut(c1u) {
                    if *slot == GridCell::Null || matches!(slot, GridCell::Text(s) if s.is_empty())
                    {
                        *slot = anchor.clone();
                        if let Some(fr) = cell_formats.get_mut(r) {
                            if let Some(fslot) = fr.get_mut(c1u) {
                                *fslot = anchor_fmt;
                            }
                        }
                    }
                }
            }
        }
    }
}

fn next_non_empty(profiles: &[RowProfile], from: usize, end: usize) -> Option<usize> {
    (from..end).find(|&i| profiles[i].filled > 0)
}

fn find_header(profiles: &[RowProfile], width: usize, start: usize, end: usize) -> Option<usize> {
    let mut window = Vec::with_capacity(HEADER_SCAN_ROWS);
    for (i, p) in profiles.iter().enumerate().take(end).skip(start) {
        if p.filled > 0 {
            window.push(i);
            if window.len() >= HEADER_SCAN_ROWS {
                break;
            }
        }
    }
    let max_filled = window
        .iter()
        .map(|&i| profiles[i].filled)
        .max()
        .unwrap_or(0);
    let min_fill = ((max_filled as f64) * HEADER_MIN_FILL).ceil() as usize;
    for i in window {
        let p = profiles[i];
        if p.filled < min_fill {
            continue;
        }
        if is_header_like(p, width) {
            return Some(i);
        }
        if p.filled > 0 && (p.numbers as f64 / p.filled as f64) >= 0.5 {
            return None;
        }
    }
    None
}

fn has_merge_evidence(merges: &[MergeRange], row: usize, next_row: usize, width: usize) -> bool {
    merges.iter().any(|&[r1, c1, r2, c2]| {
        let horizontal =
            r1 as usize == row && c2 > c1 && !(c1 == 0 && c2 as usize >= width.saturating_sub(1));
        let vertical = (r1 as usize) <= row && (r2 as usize) >= next_row;
        horizontal || vertical
    })
}

fn count_header_rows(
    profiles: &[RowProfile],
    merges: &[MergeRange],
    width: usize,
    header: usize,
    end: usize,
) -> usize {
    let mut count = 1usize;
    while count < MAX_HEADER_ROWS {
        let next = header + count;
        if next >= end || profiles[next].filled == 0 || !is_header_like(profiles[next], width) {
            break;
        }
        if !has_merge_evidence(merges, next - 1, next, width) {
            break;
        }
        count += 1;
    }
    count
}

fn find_block_end(profiles: &[RowProfile], width: usize, from: usize, end: usize) -> usize {
    for j in from..end {
        if profiles[j].filled > 0 {
            continue;
        }
        let Some(k) = next_non_empty(profiles, j, end) else {
            return end;
        };
        if is_banner(profiles[k]) {
            if let Some(m) = next_non_empty(profiles, k + 1, end) {
                if is_header_like(profiles[m], width) && profiles[m].filled >= 2 {
                    return j;
                }
            }
        } else if k - j >= 2 && is_header_like(profiles[k], width) {
            if let Some(m) = next_non_empty(profiles, k + 1, end) {
                if profiles[m].numbers > 0 {
                    return j;
                }
            }
        }
    }
    end
}

fn is_footer_note_row(
    rows: &[Vec<GridCell>],
    profiles: &[RowProfile],
    merges: &[MergeRange],
    width: usize,
    r: usize,
) -> bool {
    if !is_banner(profiles[r]) {
        return false;
    }
    let merged_wide = merges.iter().any(|&[r1, c1, r2, c2]| {
        (r1 as usize) <= r
            && (r2 as usize) >= r
            && ((c2 - c1 + 1) as usize) >= (width / 2).max(2)
    });
    if merged_wide {
        return true;
    }
    if let Some(cell) = rows[r].iter().find(|c| cell_kind(c) != CellKind::Empty) {
        let t = cell_to_raw_text(cell);
        let trimmed = t.trim();
        let lower = trimmed.to_ascii_lowercase();
        if trimmed.starts_with("注：")
            || trimmed.starts_with("注:")
            || trimmed.starts_with("备注")
            || trimmed.starts_with("数据来源")
            || lower.starts_with("note:")
            || lower.starts_with("source:")
        {
            return true;
        }
    }
    false
}

fn find_footer_start(
    rows: &[Vec<GridCell>],
    profiles: &[RowProfile],
    merges: &[MergeRange],
    width: usize,
    data_start: usize,
    end: usize,
) -> usize {
    let mut footer = end;
    for r in (data_start..end).rev() {
        if profiles[r].filled == 0 {
            continue;
        }
        if !is_footer_note_row(rows, profiles, merges, width, r) {
            break;
        }
        footer = r;
    }
    footer
}

struct Block {
    header_start: usize,
    header_count: usize,
    data_start: usize,
    footer_start: usize,
    end: usize,
}

fn segment(
    rows: &[Vec<GridCell>],
    profiles: &[RowProfile],
    merges: &[MergeRange],
    width: usize,
) -> Vec<Block> {
    let mut blocks = Vec::new();
    let n = profiles.len();
    let mut cur = next_non_empty(profiles, 0, n);
    while let Some(i) = cur {
        let header = find_header(profiles, width, i, n);
        let (header_start, header_count) = match header {
            Some(h) => (h, count_header_rows(profiles, merges, width, h, n)),
            None => (i, 0),
        };
        let data_start = header_start + header_count;
        let end = find_block_end(profiles, width, data_start, n);
        let footer_start = find_footer_start(rows, profiles, merges, width, data_start, end);
        blocks.push(Block {
            header_start,
            header_count,
            data_start,
            footer_start,
            end,
        });
        cur = next_non_empty(profiles, end, n);
    }
    blocks
}

fn block_title(rows: &[Vec<GridCell>], profiles: &[RowProfile], from: usize, to: usize) -> String {
    for r in (from..to).rev() {
        if is_banner(profiles[r]) {
            if let Some(cell) = rows[r].iter().find(|c| cell_kind(c) != CellKind::Empty) {
                return cell_to_raw_text(cell).trim().to_string();
            }
        }
    }
    String::new()
}

fn header_uses_month_style(row: &[GridCell]) -> bool {
    let dates: Vec<&str> = row
        .iter()
        .filter_map(|c| match c {
            GridCell::Date { date, .. } => Some(date.as_str()),
            _ => None,
        })
        .collect();
    if dates.len() < 2 {
        return false;
    }
    dates.iter().all(|d| {
        d.len() == 10
            && d.ends_with("-01")
            && d.as_bytes()[4] == b'-'
            && d.as_bytes()[0..4].iter().all(|b| b.is_ascii_digit())
            && d.as_bytes()[5..7].iter().all(|b| b.is_ascii_digit())
    })
}

fn header_cell_text(cell: &GridCell, month_style: bool) -> String {
    if month_style {
        if let GridCell::Date { date, .. } = cell {
            if date.len() >= 7 {
                return date[..7].to_string();
            }
        }
    }
    let raw = cell_to_raw_text(cell);
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn build_header_parts(
    rows: &[Vec<GridCell>],
    merges: &[MergeRange],
    block: &Block,
    width: usize,
) -> Vec<Vec<String>> {
    let mut parts: Vec<Vec<String>> = vec![Vec::new(); width];
    for r in block.header_start..(block.header_start + block.header_count) {
        let row = &rows[r];
        let month_style = header_uses_month_style(row);
        let mut texts: Vec<String> = row
            .iter()
            .map(|cell| header_cell_text(cell, month_style))
            .collect();
        for &[r1, c1, r2, c2] in merges {
            if r < r1 as usize || r > r2 as usize || c2 <= c1 {
                continue;
            }
            let anchor = if !texts[c1 as usize].is_empty() {
                texts[c1 as usize].clone()
            } else {
                header_cell_text(
                    rows.get(r1 as usize)
                        .and_then(|rr| rr.get(c1 as usize))
                        .unwrap_or(&GridCell::Null),
                    month_style,
                )
            };
            for cell_text in texts
                .iter_mut()
                .take((c2 as usize).min(width.saturating_sub(1)) + 1)
                .skip(c1 as usize + 1)
            {
                if cell_text.is_empty() {
                    *cell_text = anchor.clone();
                }
            }
        }
        for (c, t) in texts.into_iter().enumerate() {
            if !t.is_empty() && parts[c].last().map(String::as_str) != Some(t.as_str()) {
                parts[c].push(t);
            }
        }
    }
    parts
}

/// Detailed normalized table retaining source row/column mapping for Excel parity tests
/// and fallback formula coordinate remapping (`.xls` / `.xlsb`).
pub struct DetailedNormalizedTable {
    pub raw_sheet_name: String,
    pub origin: [u32; 2],
    pub sheet: NormalizedSheet,
    pub source_rows: Vec<usize>,
    pub source_cols: Vec<usize>,
}

pub fn normalize_sheet_detailed(
    sheet: &RawSheet,
    notes: &mut Vec<String>,
    spreadsheet: bool,
    date1904: bool,
) -> AppResult<Vec<DetailedNormalizedTable>> {
    let width = sheet.cells.iter().map(Vec::len).max().unwrap_or(0);
    if width == 0 {
        return Ok(Vec::new());
    }
    let mut rows: Vec<Vec<GridCell>> = sheet
        .cells
        .iter()
        .map(|row| {
            let mut copy = row.clone();
            copy.resize(width, GridCell::Null);
            copy
        })
        .collect();

    let mut cell_formats: Vec<Vec<i32>> = sheet
        .cell_formats
        .iter()
        .map(|row| {
            let mut copy = row.clone();
            copy.resize(width, -1);
            copy
        })
        .collect();
    let knows_formats = !sheet.cell_formats.is_empty();
    let resolved_codes: Vec<String> = sheet
        .formats
        .iter()
        .map(|c| resolve_format_code(c))
        .collect();

    if knows_formats {
        classify_dates(
            &mut rows,
            &resolved_codes,
            &cell_formats,
            knows_formats,
            date1904,
        );
    }
    fill_vertical_merges(&mut rows, &mut cell_formats, &sheet.merges);

    let formula_at: HashMap<(usize, usize), &str> = sheet
        .formulas
        .iter()
        .filter(|(_, _, f)| f.trim() != "\"\"")
        .map(|(r, c, f)| ((*r as usize, *c as usize), f.as_str()))
        .collect();

    let profiles: Vec<RowProfile> = rows.iter().map(|r| profile_row(r)).collect();
    let blocks = segment(&rows, &profiles, &sheet.merges, width);

    let mut tables = Vec::new();
    let mut previous_end = 0usize;

    for (idx, block) in blocks.iter().enumerate() {
        let title = block_title(&rows, &profiles, previous_end, block.header_start);
        let mut skipped = Vec::new();
        for r in previous_end..block.header_start {
            if profiles[r].filled >= 2 {
                let text = rows[r]
                    .iter()
                    .filter(|c| cell_kind(c) != CellKind::Empty)
                    .map(cell_to_raw_text)
                    .collect::<Vec<_>>()
                    .join(" ");
                skipped.push(text);
            }
        }
        if !skipped.is_empty() {
            notes.push(format!(
                "{}：表头上方的说明行未作为数据导入（{}）",
                sheet.name,
                skipped.join("；")
            ));
        }
        previous_end = block.end;

        let name = if idx == 0 {
            sheet.name.clone()
        } else {
            let label = if title.chars().count() > BLOCK_TITLE_MAX {
                let short: String = title.chars().take(BLOCK_TITLE_MAX).collect();
                format!("{short}…")
            } else {
                title
            };
            format!(
                "{} · {}",
                sheet.name,
                if label.is_empty() {
                    format!("表{}", idx + 1)
                } else {
                    label
                }
            )
        };

        let header_parts = build_header_parts(&rows, &sheet.merges, block, width);
        let mut data_row_indices = Vec::new();
        for (r, row) in rows
            .iter()
            .enumerate()
            .take(block.footer_start)
            .skip(block.data_start)
        {
            if row.iter().any(|c| cell_kind(c) != CellKind::Empty) {
                data_row_indices.push(r);
            }
        }
        if data_row_indices.len() as u64 > MAX_ROWS {
            return Err(AppError::invalid_input(format!(
                "工作表「{name}」行数（{}）超过 {MAX_ROWS} 行上限",
                data_row_indices.len()
            )));
        }

        let mut keep_cols = Vec::new();
        for c in 0..width {
            if !header_parts[c].is_empty()
                || data_row_indices
                    .iter()
                    .any(|&r| cell_kind(&rows[r][c]) != CellKind::Empty)
            {
                keep_cols.push(c);
            }
        }
        if keep_cols.is_empty() {
            continue;
        }
        if keep_cols.len() > MAX_COLUMNS {
            return Err(AppError::invalid_input(format!(
                "工作表「{name}」列数（{}）超过 {MAX_COLUMNS} 列安全上限",
                keep_cols.len()
            )));
        }

        let raw_headers: Vec<String> = keep_cols
            .iter()
            .map(|&c| {
                if !header_parts[c].is_empty() {
                    header_parts[c].join(" / ")
                } else {
                    format!("列{}", column_letter(c))
                }
            })
            .collect();
        let headers = unique_headers(raw_headers);

        // RAW_VALUE_GUARD_ANCHOR: exact raw cell serialization (checked by scripts/check-raw-value-guard.py)
        let mut out_rows: Vec<Vec<String>> = Vec::with_capacity(data_row_indices.len());
        let mut out_display: Vec<(usize, usize, String)> = Vec::new();
        let mut out_formulas: Vec<(usize, usize, String)> = Vec::new();

        for (out_r, &src_r) in data_row_indices.iter().enumerate() {
            let mut row_texts = Vec::with_capacity(keep_cols.len());
            for (out_c, &src_c) in keep_cols.iter().enumerate() {
                let cell = &rows[src_r][src_c];
                let raw_text = cell_to_raw_text(cell);
                let fmt_idx = cell_formats
                    .get(src_r)
                    .and_then(|fr| fr.get(src_c))
                    .copied()
                    .unwrap_or(-1);
                let code = if fmt_idx >= 0 {
                    resolved_codes.get(fmt_idx as usize).map(String::as_str)
                } else {
                    None
                };
                if let Some(disp) = display_text_for_cell(cell, code, spreadsheet, date1904) {
                    if disp != raw_text {
                        out_display.push((out_r, out_c, disp));
                    }
                }
                if let Some(&f) = formula_at.get(&(src_r, src_c)) {
                    out_formulas.push((out_r, out_c, f.to_string()));
                }
                row_texts.push(raw_text);
            }
            out_rows.push(row_texts);
        }

        for row in rows.iter().take(block.end).skip(block.footer_start) {
            if let Some(cell) = row.iter().find(|c| cell_kind(c) != CellKind::Empty) {
                notes.push(format!(
                    "{}：表尾说明“{}”未作为数据行导入",
                    sheet.name,
                    cell_to_raw_text(cell).trim()
                ));
            }
        }

        tables.push(DetailedNormalizedTable {
            raw_sheet_name: sheet.name.clone(),
            origin: sheet.origin,
            sheet: NormalizedSheet {
                name,
                headers,
                rows: out_rows,
                display: out_display,
                formulas: out_formulas,
            },
            source_rows: data_row_indices,
            source_cols: keep_cols,
        });
    }

    Ok(tables)
}

pub fn normalize_workbook_detailed(
    workbook: &RawWorkbook,
    spreadsheet: bool,
) -> AppResult<(Vec<DetailedNormalizedTable>, Vec<String>)> {
    let mut notices = workbook.notices.clone();
    let mut detailed_sheets: Vec<DetailedNormalizedTable> = Vec::new();
    let mut skipped = Vec::new();
    let mut hidden = Vec::new();
    let mut uncached = 0usize;

    for raw in &workbook.sheets {
        let tables = normalize_sheet_detailed(raw, &mut notices, spreadsheet, workbook.date1904)?;
        if tables.is_empty() {
            skipped.push(raw.name.clone());
            continue;
        }
        if raw.hidden {
            hidden.push(raw.name.clone());
        }
        uncached += raw.uncached_formulas;
        detailed_sheets.extend(tables);
    }

    if detailed_sheets.is_empty() {
        return Err(AppError::invalid_input("文件内容为空，未检测到有效数据行"));
    }

    let names = unique_headers(
        detailed_sheets
            .iter()
            .map(|t| t.sheet.name.clone())
            .collect(),
    );
    for (t, name) in detailed_sheets.iter_mut().zip(names) {
        t.sheet.name = name;
    }

    if !hidden.is_empty() {
        notices.push(format!("已导入隐藏工作表：{}", hidden.join("、")));
    }
    if !skipped.is_empty() {
        notices.push(format!("已跳过空白工作表：{}", skipped.join("、")));
    }

    let has_formulas = workbook.sheets.iter().any(|s| !s.formulas.is_empty());
    if workbook.recalc_on_open == Some(true) && has_formulas && uncached == 0 {
        notices.push(
            "工作簿标记为打开时由 Excel 重新计算（fullCalcOnLoad），文件中保存的公式缓存值可能并非最新结果"
                .to_string(),
        );
    }
    if uncached > 0 {
        notices.push(format!(
            "检测到 {uncached} 个公式单元格没有保存计算结果，当前显示为空或默认值"
        ));
    }

    Ok((detailed_sheets, notices))
}

pub fn normalize_workbook(
    workbook: &RawWorkbook,
    spreadsheet: bool,
) -> AppResult<(Vec<NormalizedSheet>, Vec<String>)> {
    let (detailed, notices) = normalize_workbook_detailed(workbook, spreadsheet)?;
    Ok((detailed.into_iter().map(|t| t.sheet).collect(), notices))
}
