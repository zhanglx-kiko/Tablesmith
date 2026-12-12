use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use chrono::{Datelike, Timelike};
use typst::diag::{FileError, FileResult};
use typst::foundations::{Bytes, Datetime};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World};
use typst_kit::fonts::FontStore;
use typst_pdf::PdfOptions;

use crate::error::{AppError, AppResult};
use crate::types::{
    KpiMetricResult, PageOrientation, ReportBlock, ReportDocumentSpec, ReportFontFamily,
};

static FONT_STORE: OnceLock<FontStore> = OnceLock::new();
static TYPST_LIB: OnceLock<LazyHash<Library>> = OnceLock::new();
static RESOURCE_FONT_DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn register_bundled_font_dir(dir: PathBuf) {
    let _ = RESOURCE_FONT_DIR.set(dir);
}

fn resolve_bundled_font_dir() -> Option<PathBuf> {
    if let Some(d) = RESOURCE_FONT_DIR.get()
        && d.is_dir()
    {
        return Some(d.clone());
    }
    #[cfg(debug_assertions)]
    {
        let dev_fonts = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/fonts");
        if dev_fonts.is_dir() {
            return Some(dev_fonts);
        }
    }
    None
}

fn get_font_store() -> &'static FontStore {
    FONT_STORE.get_or_init(|| {
        let mut store = FontStore::new();
        // Machine-independent font loading: strictly load only bundled SIL OFL-1.1 static fonts
        // (zero OS system font scan, zero typst-assets embedded fonts, zero heuristic path guessing).
        if let Some(dir) = resolve_bundled_font_dir() {
            store.extend(typst_kit::fonts::scan(&dir));
        }
        store
    })
}

fn typst_font_chain(family: ReportFontFamily) -> &'static str {
    match family {
        ReportFontFamily::Sans => "\"Inter\", \"Noto Sans SC\"",
        ReportFontFamily::Serif => "\"Source Serif 4\", \"Noto Serif SC\"",
    }
}

fn typst_mono_chain(body_family: ReportFontFamily) -> &'static str {
    match body_family {
        ReportFontFamily::Sans => "\"JetBrains Mono\", \"Inter\", \"Noto Sans SC\"",
        ReportFontFamily::Serif => "\"JetBrains Mono\", \"Source Serif 4\", \"Noto Serif SC\"",
    }
}

fn get_typst_library() -> &'static LazyHash<Library> {
    TYPST_LIB.get_or_init(|| LazyHash::new(Library::builder().build()))
}

/// Strictly sandboxed in-memory Typst World (SDD §4.5 #2 & §7.3 #10).
/// Only serves `/main.typ` and validated virtual `/charts/<id>.svg` entries from RAM;
/// every other filesystem path returns `FileError::AccessDenied`.
pub struct SandboxedReportWorld {
    main_id: FileId,
    main_source: Source,
    virtual_files: HashMap<FileId, Bytes>,
    now: Option<Datetime>,
}

fn make_virtual_file_id(vpath: &str) -> Option<FileId> {
    let vp = VirtualPath::new(vpath).ok()?;
    Some(RootedPath::new(VirtualRoot::Project, vp).intern())
}

impl SandboxedReportWorld {
    pub fn new(typst_markup: String, chart_svgs: HashMap<String, Vec<u8>>) -> Self {
        let main_id =
            make_virtual_file_id("/main.typ").unwrap_or_else(|| Source::detached("").id());
        let main_source = Source::new(main_id, typst_markup);
        let mut virtual_files = HashMap::with_capacity(chart_svgs.len());
        for (virtual_path, bytes) in chart_svgs {
            if let Some(fid) = make_virtual_file_id(&virtual_path) {
                virtual_files.insert(fid, Bytes::new(bytes));
            }
        }
        let local = chrono::Local::now();
        let now = Datetime::from_ymd_hms(
            local.year(),
            local.month() as u8,
            local.day() as u8,
            local.hour() as u8,
            local.minute() as u8,
            local.second() as u8,
        );
        Self {
            main_id,
            main_source,
            virtual_files,
            now,
        }
    }
}

impl World for SandboxedReportWorld {
    fn library(&self) -> &LazyHash<Library> {
        get_typst_library()
    }

    fn book(&self) -> &LazyHash<FontBook> {
        get_font_store().book()
    }

    fn main(&self) -> FileId {
        self.main_id
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.main_id {
            Ok(self.main_source.clone())
        } else {
            Err(FileError::AccessDenied)
        }
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        if id == self.main_id {
            return Ok(Bytes::from_string(self.main_source.text().to_string()));
        }
        if let Some(bytes) = self.virtual_files.get(&id) {
            return Ok(bytes.clone());
        }
        Err(FileError::AccessDenied)
    }

    fn font(&self, index: usize) -> Option<Font> {
        get_font_store().font(index)
    }

    fn today(&self, _offset: Option<typst::foundations::Duration>) -> Option<Datetime> {
        self.now
    }
}

/// Escape all Typst markup syntax characters so user text (including `#read("/etc/passwd")`)
/// can NEVER execute Typst code or directives.
pub fn escape_typst_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    for ch in input.chars() {
        match ch {
            '\\' | '#' | '*' | '_' | '[' | ']' | '<' | '>' | '$' | '@' | '~' | '`' | '=' | '/' => {
                out.push('\\');
                out.push(ch);
            }
            '\r' => {}
            c => out.push(c),
        }
    }
    out
}

fn strip_paired_tag_ci(input: &str, tag_name: &str) -> String {
    let open_pat = format!("<{}", tag_name.to_ascii_lowercase());
    let close_pat = format!("</{}>", tag_name.to_ascii_lowercase());
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;

    while cursor < input.len() {
        let Some(rel_start) = lower[cursor..].find(&open_pat) else {
            out.push_str(&input[cursor..]);
            break;
        };
        let start = cursor + rel_start;
        let after_name = start + open_pat.len();
        let next_b = lower.as_bytes().get(after_name).copied().unwrap_or(b' ');
        let is_tag_boundary = next_b.is_ascii_whitespace() || next_b == b'>' || next_b == b'/';
        if !is_tag_boundary {
            out.push_str(&input[cursor..after_name]);
            cursor = after_name;
            continue;
        }
        out.push_str(&input[cursor..start]);
        if let Some(rel_end) = lower[after_name..].find(&close_pat) {
            cursor = after_name + rel_end + close_pat.len();
        } else if let Some(rel_gt) = lower[after_name..].find('>') {
            cursor = after_name + rel_gt + 1;
        } else {
            break;
        }
    }
    out
}

fn strip_dangerous_svg_attributes(svg: &str) -> String {
    let mut out = String::with_capacity(svg.len());
    let bytes = svg.as_bytes();
    let mut i = 0usize;
    let mut in_tag = false;

    while i < bytes.len() {
        if !in_tag {
            if bytes[i] == b'<' {
                in_tag = true;
            }
            if let Some(ch) = svg[i..].chars().next() {
                out.push(ch);
                i += ch.len_utf8();
            } else {
                break;
            }
            continue;
        }

        if bytes[i] == b'>' {
            in_tag = false;
            out.push('>');
            i += 1;
            continue;
        }

        // Check for whitespace-preceded dangerous attribute inside a tag
        if bytes[i].is_ascii_whitespace() {
            let ws_start = i;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            let attr_start = i;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric()
                    || bytes[i] == b':'
                    || bytes[i] == b'-'
                    || bytes[i] == b'_')
            {
                i += 1;
            }
            let attr_name = &svg[attr_start..i];
            let attr_lower = attr_name.to_ascii_lowercase();
            let mut j = i;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let has_eq = j < bytes.len() && bytes[j] == b'=';
            if has_eq
                && (attr_lower.starts_with("on")
                    || attr_lower == "href"
                    || attr_lower == "xlink:href")
            {
                j += 1;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                let (val_slice, val_end) =
                    if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                        let quote = bytes[j];
                        let vstart = j + 1;
                        let mut vend = vstart;
                        while vend < bytes.len() && bytes[vend] != quote {
                            vend += 1;
                        }
                        let after = if vend < bytes.len() { vend + 1 } else { vend };
                        (&svg[vstart..vend], after)
                    } else {
                        let vstart = j;
                        let mut vend = vstart;
                        while vend < bytes.len()
                            && !bytes[vend].is_ascii_whitespace()
                            && bytes[vend] != b'>'
                        {
                            vend += 1;
                        }
                        (&svg[vstart..vend], vend)
                    };

                let val_trimmed = val_slice.trim().to_ascii_lowercase();
                let is_forbidden = attr_lower.starts_with("on")
                    || val_trimmed.starts_with("http:")
                    || val_trimmed.starts_with("https:")
                    || val_trimmed.starts_with("file:")
                    || val_trimmed.starts_with("javascript:");
                if is_forbidden {
                    i = val_end;
                    continue;
                }
            }
            out.push_str(&svg[ws_start..i]);
            continue;
        }

        if let Some(ch) = svg[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

/// Sanitize an SVG chart snippet before placing into `/charts/<id>.svg`:
/// strips `<script>`, `<foreignObject>`, inline `on*` event attributes, and external `href` links.
pub fn sanitize_svg_markup(raw_svg: &str) -> Option<Vec<u8>> {
    let trimmed = raw_svg.trim();
    if !trimmed.contains("<svg") || !trimmed.contains("</svg>") {
        return None;
    }
    let s1 = strip_paired_tag_ci(trimmed, "script");
    let s2 = strip_paired_tag_ci(&s1, "foreignObject");
    let s3 = strip_dangerous_svg_attributes(&s2);
    Some(s3.into_bytes())
}

/// Convert restricted safe Markdown (headings, **bold**, *italic*, unordered/ordered lists, paragraphs)
/// to 100% escaped Typst markup. Any raw HTML or Typst `#read(...)` is safely neutered.
fn markdown_to_typst(md: &str) -> String {
    let stripped = strip_html_tags(md);
    let mut out = String::new();
    for raw_line in stripped.replace("\r\n", "\n").lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            out.push('\n');
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("### ") {
            out.push_str(&format!("=== {}\n", inline_md_to_typst(rest)));
        } else if let Some(rest) = trimmed.strip_prefix("## ") {
            out.push_str(&format!("== {}\n", inline_md_to_typst(rest)));
        } else if let Some(rest) = trimmed.strip_prefix("# ") {
            out.push_str(&format!("= {}\n", inline_md_to_typst(rest)));
        } else if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            out.push_str(&format!("- {}\n", inline_md_to_typst(rest)));
        } else if let Some(pos) = trimmed.find(". ") {
            if pos > 0 && trimmed[..pos].bytes().all(|b| b.is_ascii_digit()) {
                out.push_str(&format!("+ {}\n", inline_md_to_typst(&trimmed[pos + 2..])));
            } else {
                out.push_str(&format!("{}\\\n", inline_md_to_typst(raw_line)));
            }
        } else {
            out.push_str(&format!("{}\\\n", inline_md_to_typst(raw_line)));
        }
    }
    out
}

fn strip_html_tags(s: &str) -> String {
    let without_scripts = strip_paired_tag_ci(s, "script");
    let mut out = String::with_capacity(without_scripts.len());
    let chars: Vec<char> = without_scripts.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '<' {
            let next_ok = chars
                .get(i + 1)
                .is_some_and(|c| *c == '/' || c.is_ascii_alphabetic());
            if next_ok && let Some(close) = (i + 1..chars.len()).find(|&k| chars[k] == '>') {
                i = close + 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn inline_md_to_typst(line: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    let mut plain = String::new();

    let flush = |plain: &mut String, out: &mut String| {
        if !plain.is_empty() {
            out.push_str(&escape_typst_text(plain));
            plain.clear();
        }
    };

    while i < chars.len() {
        if i + 1 < chars.len()
            && chars[i] == '*'
            && chars[i + 1] == '*'
            && let Some(rel) = (i + 2..chars.len().saturating_sub(1))
                .find(|&k| chars[k] == '*' && chars[k + 1] == '*')
        {
            flush(&mut plain, &mut out);
            let inner: String = chars[i + 2..rel].iter().collect();
            out.push_str(&format!("#strong[{}]", escape_typst_text(&inner)));
            i = rel + 2;
            continue;
        }
        if chars[i] == '*'
            && let Some(rel) = (i + 1..chars.len()).find(|&k| chars[k] == '*')
        {
            flush(&mut plain, &mut out);
            let inner: String = chars[i + 1..rel].iter().collect();
            out.push_str(&format!("#emph[{}]", escape_typst_text(&inner)));
            i = rel + 1;
            continue;
        }
        plain.push(chars[i]);
        i += 1;
    }
    flush(&mut plain, &mut out);
    out
}

pub type ReportTableData = (Vec<String>, Vec<Vec<String>>, Vec<bool>);

/// Pre-fetched live table and KPI data attached to report compilation.
pub struct CompiledReportData {
    pub kpi_by_id: HashMap<String, KpiMetricResult>,
    pub tables_by_block_id: HashMap<String, ReportTableData>,
}

/// Build Typst source and compile to native vector PDF bytes inside `SandboxedReportWorld`.
/// Returns `(pdf_bytes, page_count)`.
pub fn compile_report_to_pdf_bytes(
    spec: &ReportDocumentSpec,
    data: &CompiledReportData,
) -> AppResult<(Vec<u8>, usize)> {
    let flipped = spec.orientation == PageOrientation::Landscape;
    let header_expr = match spec.header_Text_clean() {
        Some(h) => format!(
            "align(right, text(size: 8.5pt, fill: rgb(\"#64748b\"))[{}])",
            escape_typst_text(h)
        ),
        None => "none".to_string(),
    };
    let footer_expr = if spec.show_page_numbers {
        "context align(center, text(size: 8.5pt, fill: rgb(\"#64748b\"))[第 #counter(page).display() 页 / 共 #counter(page).final().first() 页])"
    } else {
        "none"
    };

    let heading_chain = typst_font_chain(spec.heading_font);
    let body_chain = typst_font_chain(spec.body_font);
    let mono_chain = typst_mono_chain(spec.body_font);

    let mut typ = String::with_capacity(8192);
    typ.push_str(&format!(
        r##"#set page(
  paper: "a4",
  flipped: {flipped},
  margin: (top: 20mm, bottom: 18mm, x: 15mm),
  header: {header_expr},
  footer: {footer_expr},
)
#set text(
  font: ({body_chain}),
  size: 9.5pt,
  fill: rgb("#0f172a"),
  fallback: false,
)
#set par(leading: 0.65em, spacing: 0.9em)
#set heading(hanging-indent: 0pt)
#show heading: set text(font: ({heading_chain}), weight: "bold", fallback: false)
#show heading: set block(sticky: true, above: 1.1em, below: 0.6em)
#show raw: set text(font: ({mono_chain}), fallback: false)

"##
    ));

    let mut chart_svgs: HashMap<String, Vec<u8>> = HashMap::new();

    for (blk_idx, blk) in spec.blocks.iter().enumerate() {
        match blk {
            ReportBlock::Header {
                title,
                subtitle,
                author,
                department,
                date,
                show_divider,
                ..
            } => {
                typ.push_str(&format!(
                    "#block(below: 10pt)[\n  #text(font: ({heading_chain}), size: 18pt, weight: \"bold\", fill: rgb(\"#0f172a\"))[{}]\n",
                    escape_typst_text(title)
                ));
                if let Some(sub) = subtitle.as_deref().filter(|s| !s.trim().is_empty()) {
                    typ.push_str(&format!(
                        "  #v(3pt)\n  #text(size: 10.5pt, fill: rgb(\"#475569\"))[{}]\n",
                        escape_typst_text(sub)
                    ));
                }
                let mut meta_parts = Vec::new();
                if let Some(a) = author.as_deref().filter(|s| !s.trim().is_empty()) {
                    meta_parts.push(format!("作者：{}", escape_typst_text(a)));
                }
                if let Some(d) = department.as_deref().filter(|s| !s.trim().is_empty()) {
                    meta_parts.push(format!("部门：{}", escape_typst_text(d)));
                }
                if let Some(dt) = date.as_deref().filter(|s| !s.trim().is_empty()) {
                    meta_parts.push(format!("日期：{}", escape_typst_text(dt)));
                }
                if !meta_parts.is_empty() {
                    typ.push_str(&format!(
                        "  #v(4pt)\n  #text(size: 8.5pt, fill: rgb(\"#64748b\"))[{}]\n",
                        meta_parts.join("    ·    ")
                    ));
                }
                if show_divider.unwrap_or(true) {
                    typ.push_str(
                        "  #v(5pt)\n  #line(length: 100%, stroke: 0.8pt + rgb(\"#cbd5e1\"))\n",
                    );
                }
                typ.push_str("]\n\n");
            }
            ReportBlock::KpiRow { items, .. } => {
                if items.is_empty() {
                    continue;
                }
                let cols = items.len().clamp(1, 4);
                let col_spec = vec!["1fr"; cols].join(", ");
                typ.push_str(&format!(
                    "#block(breakable: false, below: 12pt)[\n  #grid(columns: ({col_spec}), gutter: 8pt,\n"
                ));
                for item in items {
                    let display = data
                        .kpi_by_id
                        .get(&item.id)
                        .map(|r| r.display.as_str())
                        .unwrap_or("—");
                    typ.push_str(&format!(
                        "    rect(width: 100%, radius: 4pt, fill: rgb(\"#f8fafc\"), stroke: 0.6pt + rgb(\"#cbd5e1\"), inset: 9pt)[\n      #text(size: 8.5pt, fill: rgb(\"#475569\"))[{}]\n      #v(4pt)\n      #text(font: ({mono_chain}), size: 14pt, weight: \"bold\", fill: rgb(\"#0f172a\"))[{}]\n    ],\n",
                        escape_typst_text(&item.label),
                        escape_typst_text(display)
                    ));
                }
                typ.push_str("  )\n]\n\n");
            }
            ReportBlock::Chart {
                title, svg_content, ..
            } => {
                if let Some(clean_svg) = sanitize_svg_markup(svg_content) {
                    let vpath = format!("/charts/chart_{blk_idx}.svg");
                    chart_svgs.insert(vpath.clone(), clean_svg);
                    typ.push_str("#block(breakable: false, width: 100%, below: 12pt)[\n");
                    if !title.trim().is_empty() {
                        typ.push_str(&format!(
                            "  #text(font: ({heading_chain}), size: 11pt, weight: \"bold\")[{}]\n  #v(4pt)\n",
                            escape_typst_text(title)
                        ));
                    }
                    typ.push_str(&format!(
                        "  #rect(width: 100%, radius: 4pt, stroke: 0.5pt + rgb(\"#e2e8f0\"), inset: 6pt)[#image(\"{vpath}\", width: 100%)]\n]\n\n"
                    ));
                }
            }
            ReportBlock::SummaryTable { id, title, .. } => {
                let Some((headers, rows, is_num_col)) = data.tables_by_block_id.get(id) else {
                    continue;
                };
                if headers.is_empty() {
                    continue;
                }
                if !title.trim().is_empty() {
                    typ.push_str(&format!("== {}\n", escape_typst_text(title)));
                }
                let col_spec = vec!["1fr"; headers.len()].join(", ");
                let align_spec: Vec<&str> = is_num_col
                    .iter()
                    .map(|&n| if n { "right" } else { "left" })
                    .collect();
                typ.push_str(&format!(
                    "#set text(size: 8.2pt)\n#table(\n  columns: ({col_spec}),\n  align: ({}),\n  inset: (x: 5pt, y: 4pt),\n  stroke: 0.45pt + rgb(\"#cbd5e1\"),\n  fill: (_, y) => if y == 0 {{ rgb(\"#f1f5f9\") }} else if calc.odd(y) {{ white }} else {{ rgb(\"#f8fafc\") }},\n  table.header(repeat: true,\n",
                    align_spec.join(", ")
                ));
                for h in headers {
                    typ.push_str(&format!("    [*{}*],\n", escape_typst_text(h)));
                }
                typ.push_str("  ),\n");
                for row in rows {
                    for (ci, _) in headers.iter().enumerate() {
                        let cell = row.get(ci).map(String::as_str).unwrap_or("");
                        if is_num_col.get(ci).copied().unwrap_or(false) {
                            typ.push_str(&format!(
                                "  [#text(font: ({mono_chain}))[{}]],\n",
                                escape_typst_text(cell)
                            ));
                        } else {
                            typ.push_str(&format!("  [{}],\n", escape_typst_text(cell)));
                        }
                    }
                }
                typ.push_str(")\n#set text(size: 9.5pt)\n#v(10pt)\n\n");
            }
            ReportBlock::MarkdownNotes {
                title, markdown, ..
            } => {
                if let Some(t) = title.as_deref().filter(|s| !s.trim().is_empty()) {
                    typ.push_str(&format!("== {}\n", escape_typst_text(t)));
                }
                typ.push_str(&markdown_to_typst(markdown));
                typ.push_str("\n#v(8pt)\n\n");
            }
            ReportBlock::PageBreak { .. } => {
                typ.push_str("#pagebreak(weak: true)\n\n");
            }
        }
    }

    let world = SandboxedReportWorld::new(typ, chart_svgs);
    let warned = typst::compile(&world);
    let doc = warned.output.map_err(|errs| {
        let detail = errs
            .iter()
            .map(|e| e.message.as_str())
            .collect::<Vec<_>>()
            .join("; ");
        AppError::io(format!("矢量 PDF 排版编译失败：{detail}"))
    })?;

    let pdf_bytes = typst_pdf::pdf(&doc, &PdfOptions::default()).map_err(|errs| {
        let detail = errs
            .iter()
            .map(|e| e.message.as_str())
            .collect::<Vec<_>>()
            .join("; ");
        AppError::io(format!("PDF 编码输出失败：{detail}"))
    })?;
    let page_count = doc.pages().len();

    Ok((pdf_bytes, page_count))
}

impl ReportDocumentSpec {
    #[allow(non_snake_case)]
    fn header_Text_clean(&self) -> Option<&str> {
        self.header_text
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }
}

/// Launch system default PDF viewer / native print preview for `printPreview: true`.
pub fn open_native_pdf_print_preview(pdf_path: &Path) -> AppResult<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let path_str = pdf_path.to_string_lossy().to_string();
        std::process::Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", &path_str])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| AppError::io(format!("无法拉起系统打印预览：{e}")))?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(pdf_path)
            .spawn()
            .map_err(|e| AppError::io(format!("无法打开系统打印预览：{e}")))?;
        Ok(())
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let _ = pdf_path;
        Ok(())
    }
}
