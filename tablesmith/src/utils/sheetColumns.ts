import type { SheetData } from '../types';
import { looksNumeric } from '../services/import/cellText';
import { parseNumericCell } from './numberUtils';

/**
 * A column is numeric when at least 80% of its first 200 non-empty cells look like
 * raw numbers (used by the grid for right-alignment and numeric column filters).
 */
export function isNumericColumn(rows: string[][], col: number): boolean {
  let filled = 0;
  let numeric = 0;
  for (const row of rows) {
    const v = row[col];
    if (v === undefined || v === '') continue;
    filled += 1;
    if (looksNumeric(v)) numeric += 1;
    if (filled >= 200) break;
  }
  return filled > 0 && numeric / filled >= 0.8;
}

/**
 * True when most sampled non-empty cells parse as numbers (including formatted numbers
 * such as "$1,200" or "61.4%"), suitable for chart Y axes, KPIs and pivot value fields.
 */
export function isNumericMeasureColumn(rows: string[][], col: number): boolean {
  let filled = 0;
  let numeric = 0;
  for (const row of rows) {
    const v = row[col];
    if (v === undefined || v.trim() === '') continue;
    filled += 1;
    if (!Number.isNaN(parseNumericCell(v))) numeric += 1;
    if (filled >= 200) break;
  }
  return filled > 0 && numeric / filled >= 0.7;
}

export interface DefaultColumnPicks {
  /** Best dimension / category column (first non-measure column, falling back to column 0). */
  category: string;
  /** Measure columns in sheet order (excluding `category` when other numeric columns exist). */
  measures: string[];
}

/**
 * Pick sensible default dimension and measure columns for charts, KPIs and pivot tables
 * so users land on meaningful numbers instead of summing a text or date column.
 */
export function pickDefaultColumns(sheet: SheetData): DefaultColumnPicks {
  const { headers, rows } = sheet;
  if (headers.length === 0) return { category: '', measures: [] };

  const numericFlags = headers.map((_, i) => isNumericMeasureColumn(rows, i));
  const firstNonNumericIdx = numericFlags.findIndex((isNum) => !isNum);
  const categoryIdx = firstNonNumericIdx >= 0 ? firstNonNumericIdx : 0;
  const category = headers[categoryIdx];

  const measures = headers.filter((_, i) => i !== categoryIdx && numericFlags[i]);
  return { category, measures };
}
