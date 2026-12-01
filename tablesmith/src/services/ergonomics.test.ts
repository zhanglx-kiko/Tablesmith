import { describe, expect, it } from 'vitest';
import type { FileData, SheetData } from '../types';
import { buildExport, sanitizeExportFileName } from './fileService';
import { buildChartOption } from './chartService';
import { pickDefaultColumns } from '../utils/sheetColumns';
import { useDataStore } from '../store/useDataStore';

const SAMPLE_SHEET: SheetData = {
  name: '销售 / Q1:明细',
  headers: ['订单号', '区域', '金额', '数量'],
  rows: [
    ['ORD-001', '华东', '1200.5', '10'],
    ['ORD-002', '华南', '', '20'],
    ['ORD-003', '华北', '800', '15'],
  ],
};

function makeFile(fileName: string, sheetNames: string[]): FileData {
  return {
    fileName,
    fileType: 'xlsx',
    sheets: sheetNames.map((name) => ({
      name,
      headers: ['k', 'v'],
      rows: [['a', '1']],
    })),
  };
}

describe('export options & filename sanitization', () => {
  it('respects custom CSV delimiters (semicolon, tab, pipe)', () => {
    const semi = String(buildExport(SAMPLE_SHEET, 'csv', 'raw', { csvDelimiter: ';' }).payload);
    const tab = String(buildExport(SAMPLE_SHEET, 'csv', 'raw', { csvDelimiter: '\t' }).payload);
    const pipe = String(buildExport(SAMPLE_SHEET, 'csv', 'raw', { csvDelimiter: '|' }).payload);
    expect(semi.split(/\r?\n/)[0]).toBe('订单号;区域;金额;数量');
    expect(tab.split(/\r?\n/)[0]).toBe('订单号\t区域\t金额\t数量');
    expect(pipe.split(/\r?\n/)[0]).toBe('订单号|区域|金额|数量');
  });

  it('respects prettyJson=false for compact JSON and prettyJson=true by default', () => {
    const pretty = String(buildExport(SAMPLE_SHEET, 'json', 'raw').payload);
    const compact = String(buildExport(SAMPLE_SHEET, 'json', 'raw', { prettyJson: false }).payload);
    expect(pretty).toContain('\n  {');
    expect(compact).not.toContain('\n');
    expect(JSON.parse(compact)).toEqual(JSON.parse(pretty));
  });

  it('respects custom sqlTableName', () => {
    const sql = String(buildExport(SAMPLE_SHEET, 'sql', 'raw', { sqlTableName: 'q1_orders' }).payload);
    expect(sql).toContain('INSERT INTO `q1_orders`');
  });

  it('strips invalid path characters and avoids duplicate extensions', () => {
    expect(sanitizeExportFileName('销售 / Q1:明细', 'xlsx')).toBe('销售 _ Q1_明细');
    expect(sanitizeExportFileName('report.csv', 'csv')).toBe('report');
    expect(sanitizeExportFileName('report.CSV', 'csv')).toBe('report');
    expect(sanitizeExportFileName('my.report.v2', 'json')).toBe('my.report.v2');
    expect(sanitizeExportFileName('   ', 'xlsx', '默认名')).toBe('默认名');
  });
});

describe('chart missing values & default column picking', () => {
  it('keeps missing numeric cells as null gaps instead of fabricating zeros', () => {
    const option = buildChartOption(
      { type: 'line', title: '测试', xField: '区域', yFields: ['金额'] },
      SAMPLE_SHEET,
    );
    const series = option.series as Array<{ data: (number | null)[] }>;
    expect(series[0].data).toEqual([1200.5, null, 800]);
  });

  it('omits missing values from pie chart slices instead of drawing zero slices', () => {
    const option = buildChartOption(
      { type: 'pie', title: '测试', xField: '区域', yFields: ['金额'] },
      SAMPLE_SHEET,
    );
    const series = option.series as Array<{ data: Array<{ name: string; value: number }> }>;
    expect(series[0].data).toEqual([
      { name: '华东', value: 1200.5 },
      { name: '华北', value: 800 },
    ]);
  });

  it('picks non-numeric category and numeric measures as defaults', () => {
    const picks = pickDefaultColumns(SAMPLE_SHEET);
    expect(picks.category).toBe('订单号');
    expect(picks.measures).toEqual(['金额', '数量']);
  });
});

describe('workspace file closing keeps the active file and sheet stable', () => {
  it('keeps viewing the same file and sheet when closing an earlier file', () => {
    useDataStore.setState({
      files: [makeFile('a.xlsx', ['S1']), makeFile('b.xlsx', ['S1']), makeFile('c.xlsx', ['S1', 'S2', 'S3'])],
      activeFileIndex: 2,
      activeSheetIndex: 2,
    });
    useDataStore.getState().removeFile(0);
    const state = useDataStore.getState();
    expect(state.files.map((f) => f.fileName)).toEqual(['b.xlsx', 'c.xlsx']);
    expect(state.activeFileIndex).toBe(1);
    expect(state.activeSheetIndex).toBe(2);
    expect(state.getActiveFile()?.fileName).toBe('c.xlsx');
    expect(state.getActiveSheet()?.name).toBe('S3');
  });

  it('keeps viewing the same file and sheet when closing a later file', () => {
    useDataStore.setState({
      files: [makeFile('a.xlsx', ['S1', 'S2']), makeFile('b.xlsx', ['S1'])],
      activeFileIndex: 0,
      activeSheetIndex: 1,
    });
    useDataStore.getState().removeFile(1);
    const state = useDataStore.getState();
    expect(state.activeFileIndex).toBe(0);
    expect(state.activeSheetIndex).toBe(1);
  });

  it('resets sheet index to 0 when closing the currently active file', () => {
    useDataStore.setState({
      files: [makeFile('a.xlsx', ['S1']), makeFile('b.xlsx', ['B1', 'B2'])],
      activeFileIndex: 1,
      activeSheetIndex: 1,
    });
    useDataStore.getState().removeFile(1);
    const state = useDataStore.getState();
    expect(state.activeFileIndex).toBe(0);
    expect(state.activeSheetIndex).toBe(0);
  });
});
