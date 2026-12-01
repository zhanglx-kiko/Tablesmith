import Papa from 'papaparse';
import type { RawWorkbook } from './types';

const DELIMITERS = [',', '\t', ';', '|'];

/**
 * Guess the delimiter from the first lines. Blank lines are skipped for the guess only: a
 * trailing newline adds a one-field line that makes Papa reject the real delimiter in
 * small files.
 */
function guessDelimiter(text: string): string {
  return Papa.parse<string[]>(text, { delimitersToGuess: DELIMITERS, skipEmptyLines: true, preview: 50 }).meta.delimiter;
}

/**
 * Make every row end `\n`. Files appended to by different tools mix CRLF, LF and CR, and
 * Excel treats each as a row break; Papa uses only the first kind it sees. Line breaks
 * inside quoted fields are part of the value and stay as written.
 */
function normalizeRowEnds(text: string, delimiter: string): string {
  let out = '';
  let run = 0;
  let quoted = false;
  let fieldStart = true;
  for (let i = 0; i < text.length; i += 1) {
    const ch = text[i];
    if (quoted) {
      if (ch === '"') {
        if (text[i + 1] === '"') i += 1;
        else quoted = false;
      }
      continue;
    }
    if (ch === '"' && fieldStart) {
      quoted = true;
      fieldStart = false;
      continue;
    }
    if (ch === '\r' || ch === '\n') {
      out += `${text.slice(run, i)}\n`;
      if (ch === '\r' && text[i + 1] === '\n') i += 1;
      run = i + 1;
      fieldStart = true;
      continue;
    }
    fieldStart = ch === delimiter;
  }
  return out + text.slice(run);
}

/**
 * `="00123"`: the way ERP and bank exports keep leading zeros and long numbers as text in
 * Excel. Excel shows the quoted text, so that is the cell's value; the formula is kept so
 * the formula bar shows what the file holds. Anything else starting with `=` stays text
 * (the import never calculates).
 */
const TEXT_FORMULA_RE = /^="((?:[^"]|"")*)"$/;

/** Parse CSV / TSV / delimited text into a raw grid; header detection happens in the normalizer. */
export function readDelimited(text: string, sheetName: string, delimiter?: string): RawWorkbook {
  const sep = delimiter ?? guessDelimiter(text);
  const parsed = Papa.parse<string[]>(normalizeRowEnds(text, sep), { delimiter: sep, newline: '\n', skipEmptyLines: false });
  const notices: string[] = [];
  const quoteError = parsed.errors.find((e) => e.type === 'Quotes');
  if (quoteError) {
    const line = typeof quoteError.row === 'number' ? `第 ${quoteError.row + 1} 行` : '某行';
    notices.push(`${line}的引号没有闭合，该行之后的内容可能被合并到一个单元格中`);
  }
  // Papa leaves a final empty row for a file ending in a newline.
  const rows = parsed.data;
  if (rows.length > 0 && rows[rows.length - 1].length === 1 && rows[rows.length - 1][0] === '') rows.pop();
  const formulas: [number, number, string][] = [];
  rows.forEach((row, r) =>
    row.forEach((cell, c) => {
      const m = TEXT_FORMULA_RE.exec(cell);
      if (!m) return;
      formulas.push([r, c, cell.slice(1)]);
      row[c] = m[1].replace(/""/g, '"');
    }),
  );
  return {
    sheets: [{ name: sheetName, hidden: false, origin: [0, 0], cells: rows, merges: [], uncachedFormulas: 0, formats: [], cellFormats: [], formulas }],
    notices,
    date1904: false,
  };
}
