import type { DatasetMeta, SheetMeta } from './domain';
import type { CellEditActionResult, DiffOrJoinSummary } from './process';

export type AppErrorCode =
  | 'INVALID_INPUT'
  | 'FILE_TOO_LARGE'
  | 'ENCRYPTED_FILE'
  | 'MALICIOUS_CONTENT'
  | 'EXPRESSION_ERROR'
  | 'MISSING_COLUMN'
  | 'CANCELLED'
  | 'FILE_LOCKED'
  | 'PERMISSION_DENIED'
  | 'IO_ERROR'
  | 'DB_ERROR';

export interface AppErrorPayload {
  code: AppErrorCode;
  message: string;
  detail?: Record<string, unknown>;
}

export interface TaskProgressPayload {
  taskId: string;
  phase: 'reading' | 'normalizing' | 'ingesting' | 'computing' | 'exporting' | 'compiling_pdf';
  processedRows: number;
  totalRows?: number;
  percent?: number;
  message: string;
}

export type ImportOutcomePayload =
  | { kind: 'imported'; dataset: DatasetMeta; workspaceBytes: number }
  | { kind: 'needsFallback'; fileName: string; fileType: string; reason: string }
  | { kind: 'needsFormulaBytes'; dataset: DatasetMeta; workspaceBytes: number };

export interface ClipboardImportResult {
  dataset: DatasetMeta;
  workspaceBytes: number;
}

export interface WorkspaceBytesResult {
  workspaceBytes: number;
}

export interface RawWorkbookImportResult {
  sessionId: string;
  dataset?: DatasetMeta;
  workspaceBytes?: number;
}

export interface FormulaSheetPatch {
  sheetIndex: number;
  formulas: Array<[number, number, string]>;
}

export interface AppendFormulasResult {
  updatedCount: number;
}

export interface ApplyCellEditResponse {
  edit: CellEditActionResult | null;
  editCount: number;
  stepCount: number;
  stepReplayWarning?: string;
}

export interface UndoCellEditResponse {
  undoneEdit: CellEditActionResult | null;
  editCount: number;
  stepCount: number;
  stepReplayWarning?: string;
}

export interface RedoCellEditResponse {
  redoneEdit: CellEditActionResult | null;
  editCount: number;
  stepCount: number;
  stepReplayWarning?: string;
}

export interface RestoreCellResponse {
  restoredCount: number;
  editCount: number;
  stepCount: number;
  stepReplayWarning?: string;
}

export interface ClearEditsResponse {
  clearedCount: number;
  stepCount: number;
  stepReplayWarning?: string;
}

export interface PreviewExpressionResult {
  ok: boolean;
  samples?: string[];
  error?: AppErrorPayload;
}

export interface CommitStepsResult {
  committedSheetMeta: SheetMeta;
}

export interface PivotDrillResult {
  label: string;
  resultSheet: SheetMeta;
}

export type SaveResultSource =
  | { kind: 'temp'; tempSheetId: string }
  | { kind: 'workingSteps'; sheetId: string };

export interface SaveResultAsSheetResponse {
  newSheetMeta: SheetMeta;
}

export interface DiffOrJoinResponse {
  summary: DiffOrJoinSummary;
  resultSheet: SheetMeta;
}

export interface KpiMetricResult {
  id: string;
  value: number | null;
  display: string;
}

export interface KpiMetricsResponse {
  results: KpiMetricResult[];
}

export type OpenFilePurpose = 'import' | 'recipe';

export interface PickFilesResult {
  paths: string[];
}

export const TRUSTED_FILES_DROPPED_EVENT = 'tablesmith://files-dropped';

export interface TrustedFilesDroppedPayload {
  paths: string[];
  errors: string[];
}

export interface PickDirResult {
  dirPath: string | null;
}

export interface ExportDatasetResult {
  savedPath: string;
  bytesWritten: number;
}

export interface ExportPdfResult {
  savedPath: string;
  pageCount: number;
}

export interface SaveArtifactResult {
  savedPath: string;
}
