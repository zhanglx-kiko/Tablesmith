// ==================== 1. Import Intermediate Grid Contracts ====================

export interface DateCell {
  date: string;
  serial?: number;
}

export interface ErrorCell {
  error: string;
}

export type GridCell = null | string | number | boolean | DateCell | ErrorCell;
export type MergeRange = [number, number, number, number];

export interface RawSheet {
  name: string;
  hidden: boolean;
  origin: [number, number];
  cells: GridCell[][];
  merges: MergeRange[];
  uncachedFormulas: number;
  formats: string[];
  cellFormats: number[][];
  formulas: Array<[number, number, string]>;
}

export interface RawWorkbook {
  sheets: RawSheet[];
  notices: string[];
  date1904: boolean;
  formulasPending?: boolean;
  recalcOnOpen?: boolean;
}

// ==================== 2. Workspace, Sheet Metadata & UI Preference Contracts ====================

export type ValueMode = 'excel' | 'raw';
export type ColumnProfile = 'text' | 'number' | 'date';
export type ThemeMode = 'light' | 'dark' | 'system';

export interface PivotColDescriptor {
  colIdx: number;
  role: 'rowDim' | 'bucketMetric' | 'rowTotalMetric';
  colDimValue?: string;
  metricId?: string;
}

export interface SheetMeta {
  sheetId: string;
  name: string;
  headers: string[];
  rowCount: number;
  columnProfiles: ColumnProfile[];
  hasDisplay: boolean;
  hasFormulas: boolean;
  editCount: number;
  stepCount: number;
  pivotCols?: PivotColDescriptor[];
}

export interface DatasetMeta {
  datasetId: string;
  fileName: string;
  fileType: string;
  sheets: SheetMeta[];
  importNotes: string[];
}

export interface WorkspaceSnapshot {
  datasets: DatasetMeta[];
  activeDatasetIndex: number;
  activeSheetIndex: number;
  lastExportDir?: string;
  workspaceBytes: number;
  recoveredFromCorruption: boolean;
}

export interface RecentFileRecord {
  fileName: string;
  fileType: string;
  sheetCount: number;
  totalRows: number;
  importedAt: number;
}

export interface ToastItem {
  id: string;
  type: 'success' | 'info' | 'warning' | 'error';
  message: string;
  actionLabel?: string;
  actionPath?: string;
  persistent: boolean;
}

// ==================== 3. Virtual Pagination, Sort/Filter, Search & Copy ====================

export interface SortSpec {
  colIdx: number;
  direction: 'asc' | 'desc';
}

export type FilterOperator =
  | 'contains'
  | 'not_contains'
  | 'eq'
  | 'neq'
  | 'gt'
  | 'lt'
  | 'gte'
  | 'lte'
  | 'is_empty'
  | 'not_empty';

export interface ColumnFilterSpec {
  colIdx: number;
  kind: ColumnProfile;
  op?: FilterOperator;
  value?: string;
  selectedValues?: string[];
}

export interface PageRow {
  rowId: number;
  isTotalRow?: boolean;
  cells: string[];
  display?: Record<number, string>;
  formulas?: Record<number, string>;
  edited?: Record<number, string>;
}

export interface QueryPageResult {
  rows: PageRow[];
  totalRows: number;
  filteredRows: number;
}

export interface DistinctValuesResult {
  values: string[];
  totalDistinct: number;
  truncated: boolean;
}

export interface SearchHit {
  rowIndex: number;
  rowId: number;
  colIdx: number;
}

export interface SearchResult {
  totalMatches: number;
  hits: SearchHit[];
}

export interface CellRange {
  r1: number;
  c1: number;
  r2: number;
  c2: number;
}

export interface RangeStats {
  count: number;
  numericCount: number;
  sum: number;
  avg: number;
}

export interface CopyRangeResult {
  tsv?: string;
  statsTruncated: boolean;
  stats: RangeStats;
}
