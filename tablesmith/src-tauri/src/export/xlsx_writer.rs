use std::collections::HashSet;
use std::path::Path;

use rust_xlsxwriter::{Format, Workbook};

use crate::error::{AppError, AppResult};
use crate::ops::numeric_date::parse_lossless_numeric_literal;
use crate::types::ValueMode;

/// Sanitize a sheet name to satisfy Excel's 31-character & forbidden-character rules
/// (`:`, `\`, `/`, `?`, `*`, `[`, `]`) and deduplicate against already used names.
pub fn sanitize_excel_sheet_name(raw: &str, used: &mut HashSet<String>) -> String {
    let mut clean: String = raw
        .chars()
        .filter(|&c| !matches!(c, ':' | '\\' | '/' | '?' | '*' | '[' | ']'))
        .collect();
    clean = clean.trim().trim_matches('\'').to_string();
    if clean.is_empty() {
        clean = "Sheet".to_string();
    }
    let truncated: String = clean.chars().take(31).collect();
    let mut candidate = truncated.clone();
    let mut n = 2usize;
    while used.contains(&candidate.to_ascii_lowercase()) {
        let suffix = format!("_{n}");
        let max_stem = 31usize.saturating_sub(suffix.len());
        let stem: String = truncated.chars().take(max_stem).collect();
        candidate = format!("{stem}{suffix}");
        n += 1;
    }
    used.insert(candidate.to_ascii_lowercase());
    candidate
}

pub struct StreamingXlsxWorkbook {
    workbook: Workbook,
    header_format: Format,
    used_names: HashSet<String>,
}

impl StreamingXlsxWorkbook {
    pub fn new() -> Self {
        let header_format = Format::new().set_bold();
        Self {
            workbook: Workbook::new(),
            header_format,
            used_names: HashSet::new(),
        }
    }

    pub fn write_sheet_streaming<F>(
        &mut self,
        raw_sheet_name: &str,
        headers: &[String],
        value_mode: ValueMode,
        mut row_feeder: F,
    ) -> AppResult<()>
    where
        F: FnMut(&mut dyn FnMut(u32, &[String]) -> AppResult<()>) -> AppResult<()>,
    {
        let safe_name = sanitize_excel_sheet_name(raw_sheet_name, &mut self.used_names);
        let sheet = self
            .workbook
            .add_worksheet_with_constant_memory()
            .map_err(|e| AppError::io(format!("创建 Excel 工作表失败：{e}")))?;
        sheet
            .set_name(&safe_name)
            .map_err(|e| AppError::io(format!("设置工作表名称失败：{e}")))?;

        for (c_idx, h) in headers.iter().enumerate() {
            sheet
                .write_string_with_format(0, c_idx as u16, h, &self.header_format)
                .map_err(|e| AppError::io(format!("写入 Excel 表头失败：{e}")))?;
        }

        let write_result = row_feeder(&mut |row_num_1based, cells| {
            for (c_idx, val) in cells.iter().enumerate() {
                let col = c_idx as u16;
                if value_mode == ValueMode::Excel {
                    sheet
                        .write_string(row_num_1based, col, val)
                        .map_err(|e| AppError::io(format!("写入 Excel 单元格失败：{e}")))?;
                    continue;
                }
                // Raw lossless fidelity rules (SDD §4.5 #1):
                // - Exact lossless numeric literal -> write_number
                // - Exact "TRUE" / "FALSE" -> write_boolean
                // - Everything else (leading zero, 19-digit ID, "19.50", date string, text) -> write_string
                if let Some(num) = parse_lossless_numeric_literal(val) {
                    sheet
                        .write_number(row_num_1based, col, num)
                        .map_err(|e| AppError::io(format!("写入 Excel 数值失败：{e}")))?;
                } else if val == "TRUE" {
                    sheet
                        .write_boolean(row_num_1based, col, true)
                        .map_err(|e| AppError::io(format!("写入 Excel 布尔值失败：{e}")))?;
                } else if val == "FALSE" {
                    sheet
                        .write_boolean(row_num_1based, col, false)
                        .map_err(|e| AppError::io(format!("写入 Excel 布尔值失败：{e}")))?;
                } else {
                    sheet
                        .write_string(row_num_1based, col, val)
                        .map_err(|e| AppError::io(format!("写入 Excel 文本失败：{e}")))?;
                }
            }
            Ok(())
        });

        write_result
    }

    pub fn save_to_path(&mut self, path: &Path) -> AppResult<()> {
        self.workbook
            .save(path)
            .map_err(|e| AppError::io(format!("保存 .xlsx 文件失败：{e}")))
    }
}

impl Default for StreamingXlsxWorkbook {
    fn default() -> Self {
        Self::new()
    }
}
