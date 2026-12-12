import type { FilterOperator, SheetMeta } from './domain';

export type HealthFindingType =
  | 'duplicateKey'
  | 'formulaError'
  | 'duplicateRow'
  | 'whitespace'
  | 'numberAsText'
  | 'nonNumeric'
  | 'mixedDateFormat'
  | 'variantSpelling'
  | 'typedInFormulaColumn'
  | 'missing'
  | 'outlier';

export interface VariantCandidate {
  value: string;
  count: number;
}

export interface HealthFinding {
  id: string;
  type: HealthFindingType;
  severity: 'error' | 'warn' | 'info';
  column?: string;
  colIdx?: number;
  count: number;
  message: string;
  sampleRows: number[];
  variantCandidates?: VariantCandidate[];
  suggestedStep?: RecipeStep;
}

export interface HealthReport {
  sheetId: string;
  totalRows: number;
  errorCount: number;
  warnCount: number;
  infoCount: number;
  findings: HealthFinding[];
}

export interface CellEditActionResult {
  editId: number;
  rowId: number;
  colIdx: number;
  oldValue: string;
  newValue: string;
  editedAt: number;
}

export interface CellEditRecord {
  rowId: number;
  colIdx: number;
  header: string;
  originalValue: string;
  currentValue: string;
  lastEditId: number;
  editedAt: number;
}

export interface PivotMetric {
  id: string;
  valueField: string;
  aggType: 'sum' | 'avg' | 'count' | 'distinct' | 'max' | 'min';
  valueMode: 'raw' | 'percent_total' | 'percent_row' | 'percent_col';
}

export interface PivotPreFilter {
  col: string;
  selectedValues: string[];
}

export interface PivotSortBy {
  kind: 'default' | 'row_asc' | 'row_desc' | 'metric_asc' | 'metric_desc';
  metricId?: string;
}

export interface PivotConfig {
  rowFields: string[];
  colField?: string;
  metrics: PivotMetric[];
  preFilters?: PivotPreFilter[];
  sortBy?: PivotSortBy;
  showRowTotals: boolean;
  showColTotals: boolean;
}

export type DrillRowTarget =
  | { kind: 'total' }
  | { kind: 'keys'; values: string[] };

export type DrillColTarget =
  | { kind: 'total' }
  | { kind: 'value'; value: string };

export type MaskStrategy = 'phone' | 'id_card' | 'name' | 'email' | 'all';

export type RecipeStep =
  | { type: 'dedupe'; cols?: string[] }
  | { type: 'removeEmptyRows' }
  | { type: 'trim'; cols?: string[] }
  | { type: 'normalizeNumbers'; cols: string[] }
  | { type: 'normalizeDates'; cols: string[] }
  | { type: 'unifyVariants'; col: string; canonical: string; variants: string[] }
  | { type: 'replaceText'; col: string; find: string; replace: string; caseSensitive: boolean }
  | { type: 'splitColumn'; col: string; delimiter: string; newCols: string[] }
  | { type: 'fillMissing'; col: string; strategy: 'drop_row' | 'default_value'; defaultValue?: string }
  | { type: 'filter'; logic: 'AND' | 'OR'; conditions: Array<{ col: string; op: FilterOperator; value?: string }> }
  | { type: 'computeExpr'; newCol: string; expr: string }
  | { type: 'mask'; col: string; strategy: MaskStrategy }
  | { type: 'deleteColumns'; cols: string[] }
  | { type: 'pivot'; config: PivotConfig };

export interface Recipe {
  version: 1;
  name: string;
  sourceHeaders: string[];
  steps: RecipeStep[];
}

export interface StepSummary {
  stepIndex: number;
  opType: RecipeStep['type'];
  label: string;
  step: RecipeStep;
  rowsBefore: number;
  rowsAfter: number;
  colsBefore: number;
  colsAfter: number;
}

export interface SheetStepsState {
  sheetId: string;
  steps: StepSummary[];
  workingSheetMeta: SheetMeta;
  pivotSourceStepIndex?: number;
}

export interface CompareConfig {
  keyPairs: Array<{ baselineCol: string; targetCol: string }>;
  ignoreTrim: boolean;
  ignoreCase: boolean;
}

export interface JoinConfig {
  kind: 'join';
  joinType: 'inner' | 'left' | 'right' | 'full';
  keyPairs: Array<{ leftCol: string; rightCol: string }>;
  duplicateMode: 'first_match' | 'all_matches';
}

export interface UnionConfig {
  kind: 'union';
  includeSourceColumn: boolean;
}

export interface DiffOrJoinSummary {
  baselineRows: number;
  targetRows: number;
  resultRows: number;
  unchanged?: number;
  modified?: number;
  added?: number;
  removed?: number;
  dupBaselineKeys?: number;
  dupTargetKeys?: number;
  emptyKeys?: number;
  onlyBaselineCols?: string[];
  onlyTargetCols?: string[];
  duplicateRightSamples?: string[];
}
