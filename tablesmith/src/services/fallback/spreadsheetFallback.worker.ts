import * as XLSX from 'xlsx';
import type { FormulaSheetPatch, GridCell, MergeRange, RawSheet, RawWorkbook } from '../../types';

export type WorkerRequest =
  | { id: number; kind: 'parseWorkbook'; bytes: ArrayBuffer; chunkSize: number }
  | { id: number; kind: 'extractFormulas'; bytes: ArrayBuffer; sheetNames: string[] };

export type WorkerResponse =
  | {
      id: number;
      kind: 'workbookChunk';
      workbook: RawWorkbook;
      chunkIndex: number;
      isLastChunk: boolean;
    }
  | { id: number; kind: 'formulas'; patches: FormulaSheetPatch[] }
  | { id: number; kind: 'error'; message: string };

const BUILTIN_BY_CODE = new Map<string, number>(
  Object.entries(XLSX.SSF.get_table())
    .filter((entry): entry is [string, string] => Number(entry[0]) < 82 && typeof entry[1] === 'string')
    .map(([id, code]): [string, number] => [code, Number(id)]),
);

function pad2(n: number): string {
  return String(n).padStart(2, '0');
}

function formatExcelSerial(serial: number, date1904: boolean): string | null {
  const parsed = XLSX.SSF.parse_date_code(serial, { date1904 });
  if (!parsed) return null;
  const date = `${parsed.y}-${pad2(parsed.m)}-${pad2(parsed.d)}`;
  const time = `${pad2(parsed.H)}:${pad2(parsed.M)}:${pad2(Math.round(parsed.S))}`;
  if (serial < 1 && !date1904) return time;
  if (Number.isInteger(serial)) return date;
  return `${date} ${time}`;
}

function sheetJsFormat(cell: XLSX.CellObject | undefined): string {
  const z = typeof cell?.z === 'string' ? cell.z : '';
  const id = BUILTIN_BY_CODE.get(z);
  return id === undefined || id === 0 ? z : `#${id}`;
}

function toGridCell(cell: XLSX.CellObject | undefined, date1904: boolean): GridCell {
  if (!cell) return null;
  switch (cell.t) {
    case 'n': {
      const value = cell.v as number;
      const format = typeof cell.z === 'string' ? cell.z : '';
      if (format && XLSX.SSF.is_date(format)) {
        const text = formatExcelSerial(value, date1904);
        if (text) return { date: text, serial: value };
      }
      return value;
    }
    case 'd': {
      const value = cell.v;
      if (value instanceof Date && !Number.isNaN(value.getTime())) {
        const iso = value.toISOString();
        return {
          date: iso.endsWith('T00:00:00.000Z') ? iso.slice(0, 10) : iso.slice(0, 19).replace('T', ' '),
        };
      }
      return null;
    }
    case 'b':
      return Boolean(cell.v);
    case 'e':
      return { error: cell.w ?? '#ERROR' };
    case 's':
      return cell.v === undefined || cell.v === null ? null : String(cell.v);
    default:
      return null;
  }
}

function readSheet(
  ws: XLSX.WorkSheet,
  name: string,
  hidden: boolean,
  date1904: boolean,
): RawSheet {
  const dense = (ws['!data'] ?? []) as Array<Array<XLSX.CellObject | undefined>>;
  const cells: GridCell[][] = [];
  const cellFormats: number[][] = [];
  const formats: string[] = [];
  const formatIndex = new Map<string, number>();
  const formulas: Array<[number, number, string]> = [];
  let uncachedFormulas = 0;

  for (let r = 0; r < dense.length; r += 1) {
    const src = dense[r] ?? [];
    const row: GridCell[] = [];
    const fmtRow: number[] = [];
    for (let c = 0; c < src.length; c += 1) {
      const cell = src[c];
      if (cell && cell.t === 'z' && cell.f) uncachedFormulas += 1;
      if (cell?.f) formulas.push([r, c, cell.f]);
      row.push(toGridCell(cell, date1904));
      const z = sheetJsFormat(cell);
      if (!z || z === 'General') {
        fmtRow.push(-1);
      } else {
        let i = formatIndex.get(z);
        if (i === undefined) {
          i = formats.length;
          formats.push(z);
          formatIndex.set(z, i);
        }
        fmtRow.push(i);
      }
    }
    while (row.length > 0 && row[row.length - 1] === null) {
      row.pop();
      fmtRow.pop();
    }
    cells.push(row);
    cellFormats.push(fmtRow);
  }
  while (cells.length > 0 && (cells[cells.length - 1]?.length ?? 0) === 0) {
    cells.pop();
    cellFormats.pop();
  }

  // Spread legacy array formulas across their full range
  const seen = new Set(formulas.map(([r, c]) => `${r},${c}`));
  for (let r = 0; r < dense.length; r += 1) {
    const src = dense[r] ?? [];
    for (let c = 0; c < src.length; c += 1) {
      const cell = src[c];
      if (!cell?.f || !cell.F) continue;
      const range = XLSX.utils.decode_range(cell.F);
      if (range.s.r !== r || range.s.c !== c) continue;
      for (let rr = range.s.r; rr <= range.e.r; rr += 1) {
        for (let cc = range.s.c; cc <= range.e.c; cc += 1) {
          const key = `${rr},${cc}`;
          if (!seen.has(key)) {
            seen.add(key);
            formulas.push([rr, cc, cell.f]);
          }
        }
      }
    }
  }

  const merges: MergeRange[] = (ws['!merges'] ?? []).map((m) => [m.s.r, m.s.c, m.e.r, m.e.c]);
  return {
    name,
    hidden,
    origin: [0, 0],
    cells,
    merges,
    uncachedFormulas,
    formats,
    cellFormats,
    formulas,
  };
}

function handleParseWorkbook(id: number, bytes: ArrayBuffer, chunkSize: number): void {
  const u8 = new Uint8Array(bytes);
  const wb = XLSX.read(u8, {
    type: 'array',
    dense: true,
    cellNF: true,
    cellDates: false,
    sheetStubs: true,
    cellFormula: true,
  });
  const date1904 = Boolean(wb.Workbook?.WBProps?.date1904);
  const meta = wb.Workbook?.Sheets ?? [];
  const calc = (wb.Workbook as unknown as { CalcPr?: Record<string, unknown> } | undefined)?.CalcPr;
  const recalcOnOpen = calc?.fullCalcOnLoad === '1' || calc?.fullCalcOnLoad === 'true';

  const allSheets: RawSheet[] = wb.SheetNames.map((name, idx) => {
    const ws = wb.Sheets[name];
    const hidden = Boolean(meta[idx]?.Hidden);
    return ws
      ? readSheet(ws, name, hidden, date1904)
      : {
          name,
          hidden,
          origin: [0, 0],
          cells: [],
          merges: [],
          uncachedFormulas: 0,
          formats: [],
          cellFormats: [],
          formulas: [],
        };
  });

  // Chunk large single sheets by `chunkSize` rows (default 50,000) to avoid giant IPC payloads
  const totalRows = allSheets.reduce((sum, s) => sum + s.cells.length, 0);
  if (totalRows <= chunkSize || allSheets.length > 1) {
    const resp: WorkerResponse = {
      id,
      kind: 'workbookChunk',
      workbook: { sheets: allSheets, notices: [], date1904, recalcOnOpen },
      chunkIndex: 0,
      isLastChunk: true,
    };
    self.postMessage(resp);
    return;
  }

  const sheet = allSheets[0];
  if (!sheet) {
    self.postMessage({
      id,
      kind: 'workbookChunk',
      workbook: { sheets: [], notices: [], date1904, recalcOnOpen },
      chunkIndex: 0,
      isLastChunk: true,
    } satisfies WorkerResponse);
    return;
  }

  let chunkIndex = 0;
  for (let start = 0; start < sheet.cells.length; start += chunkSize) {
    const end = Math.min(sheet.cells.length, start + chunkSize);
    const isLastChunk = end >= sheet.cells.length;
    const chunkSheet: RawSheet = {
      ...sheet,
      cells: sheet.cells.slice(start, end),
      cellFormats: sheet.cellFormats.slice(start, end),
      merges: chunkIndex === 0 ? sheet.merges : [],
      formulas: sheet.formulas
        .filter(([r]) => r >= start && r < end)
        .map(([r, c, f]) => [r - start, c, f]),
    };
    const resp: WorkerResponse = {
      id,
      kind: 'workbookChunk',
      workbook: {
        sheets: [chunkSheet],
        notices: [],
        date1904,
        recalcOnOpen: chunkIndex === 0 ? recalcOnOpen : undefined,
      },
      chunkIndex,
      isLastChunk,
    };
    self.postMessage(resp);
    chunkIndex += 1;
  }
}

function handleExtractFormulas(id: number, bytes: ArrayBuffer, sheetNames: string[]): void {
  const wb = XLSX.read(new Uint8Array(bytes), {
    type: 'array',
    dense: true,
    cellFormula: true,
    cellHTML: false,
    cellText: false,
  });
  const date1904 = Boolean(wb.Workbook?.WBProps?.date1904);
  const patches: FormulaSheetPatch[] = [];
  sheetNames.forEach((name, sheetIndex) => {
    const baseName = name.split(' · ')[0] ?? name;
    const ws = wb.Sheets[name] ?? wb.Sheets[baseName];
    if (!ws) return;
    const raw = readSheet(ws, name, false, date1904);
    if (raw.formulas.length > 0) {
      patches.push({ sheetIndex, formulas: raw.formulas });
    }
  });
  const resp: WorkerResponse = { id, kind: 'formulas', patches };
  self.postMessage(resp);
}

self.onmessage = (event: MessageEvent<WorkerRequest>): void => {
  const req = event.data;
  try {
    if (req.kind === 'parseWorkbook') {
      handleParseWorkbook(req.id, req.bytes, req.chunkSize);
    } else if (req.kind === 'extractFormulas') {
      handleExtractFormulas(req.id, req.bytes, req.sheetNames);
    }
  } catch (err: unknown) {
    const msg = err instanceof Error ? err.message : String(err);
    const resp: WorkerResponse = {
      id: req.id,
      kind: 'error',
      message: /password|encrypt/i.test(msg)
        ? '该文件受密码保护，请先在 Excel 中取消密码保护并保存后再导入'
        : `兜底解析失败：${msg}`,
    };
    self.postMessage(resp);
  }
};
