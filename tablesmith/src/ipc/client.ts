import { invoke } from '@tauri-apps/api/core';
import type {
  AppendFormulasResult,
  ApplyCellEditResponse,
  AppErrorCode,
  AppErrorPayload,
  CellEditRecord,
  CellRange,
  ChartQueryConfig,
  ChartSeriesPayload,
  ClearEditsResponse,
  ClipboardImportResult,
  ColumnFilterSpec,
  CommitStepsResult,
  CompareConfig,
  CopyRangeResult,
  DiffOrJoinResponse,
  DistinctValuesResult,
  DrillColTarget,
  DrillRowTarget,
  ExportDatasetResult,
  ExportFormat,
  ExportOptions,
  ExportPdfResult,
  FormulaSheetPatch,
  HealthReport,
  ImportOutcomePayload,
  JoinConfig,
  KpiMetricsResponse,
  OpenFilePurpose,
  PickDirResult,
  PickFilesResult,
  PivotConfig,
  PivotDrillResult,
  PreviewExpressionResult,
  QueryPageResult,
  RawWorkbook,
  RawWorkbookImportResult,
  Recipe,
  RecipeStep,
  RedoCellEditResponse,
  ReportDocumentSpec,
  ReportKpiItem,
  RestoreCellResponse,
  SaveArtifactResult,
  SaveResultAsSheetResponse,
  SaveResultSource,
  SearchResult,
  SheetStepsState,
  SortSpec,
  TaskProgressPayload,
  UndoCellEditResponse,
  UnionConfig,
  ValueMode,
  WorkspaceBytesResult,
  WorkspaceSnapshot,
} from '../types';
import { createProgressChannel } from './progress';

export class IpcAppError extends Error {
  readonly code: AppErrorCode;
  readonly detail?: Record<string, unknown>;

  constructor(payload: AppErrorPayload) {
    super(payload.message);
    this.name = 'IpcAppError';
    this.code = payload.code;
    this.detail = payload.detail;
  }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export function unpackAppError(err: unknown): IpcAppError {
  if (err instanceof IpcAppError) return err;
  if (isRecord(err) && typeof err.code === 'string' && typeof err.message === 'string') {
    return new IpcAppError({
      code: err.code as AppErrorCode,
      message: err.message,
      detail: isRecord(err.detail) ? err.detail : undefined,
    });
  }
  if (typeof err === 'string') {
    try {
      const parsed: unknown = JSON.parse(err);
      if (isRecord(parsed) && typeof parsed.code === 'string' && typeof parsed.message === 'string') {
        return new IpcAppError({
          code: parsed.code as AppErrorCode,
          message: parsed.message,
          detail: isRecord(parsed.detail) ? parsed.detail : undefined,
        });
      }
    } catch {
      // plain string error
    }
    return new IpcAppError({ code: 'IO_ERROR', message: err });
  }
  return new IpcAppError({
    code: 'IO_ERROR',
    message: err instanceof Error ? err.message : String(err),
  });
}

async function call<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(cmd, args);
  } catch (err: unknown) {
    throw unpackAppError(err);
  }
}

export type ProgressCallback = (payload: TaskProgressPayload) => void;

// ==================== 1. Workspace Management (1-4) ====================

export function workspaceInit(): Promise<WorkspaceSnapshot> {
  return call<WorkspaceSnapshot>('workspace_init');
}

export function workspaceSetActive(
  activeDatasetIndex: number,
  activeSheetIndex: number,
): Promise<void> {
  return call<void>('workspace_set_active', { activeDatasetIndex, activeSheetIndex });
}

export function datasetRemove(datasetId: string): Promise<WorkspaceBytesResult> {
  return call<WorkspaceBytesResult>('dataset_remove', { datasetId });
}

export function workspaceVacuum(): Promise<WorkspaceBytesResult> {
  return call<WorkspaceBytesResult>('workspace_vacuum');
}

// ==================== 2. Multi-Source Fidelity Import (5-10) ====================

export function pickOpenFiles(purpose: OpenFilePurpose): Promise<PickFilesResult> {
  return call<PickFilesResult>('pick_open_files', { purpose });
}

export function importFileToWorkspace(
  path: string,
  taskId: string,
  onProgress?: ProgressCallback,
): Promise<ImportOutcomePayload> {
  return call<ImportOutcomePayload>('import_file_to_workspace', {
    path,
    taskId,
    onProgress: createProgressChannel(onProgress),
  });
}

export function importClipboardText(
  text: string,
  html: string | undefined,
  taskId: string,
  onProgress?: ProgressCallback,
): Promise<ClipboardImportResult> {
  return call<ClipboardImportResult>('import_clipboard_text', {
    text,
    html,
    taskId,
    onProgress: createProgressChannel(onProgress),
  });
}

export function readFileBytes(path: string): Promise<ArrayBuffer> {
  return call<ArrayBuffer>('read_file_bytes', { path });
}

export function importRawWorkbook(params: {
  fileName: string;
  fileType: string;
  workbook: RawWorkbook;
  taskId: string;
  sessionId?: string;
  chunkIndex?: number;
  isLastChunk?: boolean;
}): Promise<RawWorkbookImportResult> {
  return call<RawWorkbookImportResult>('import_raw_workbook', params);
}

export function appendSheetFormulas(
  datasetId: string,
  patches: FormulaSheetPatch[],
): Promise<AppendFormulasResult> {
  return call<AppendFormulasResult>('append_sheet_formulas', { datasetId, patches });
}

// ==================== 3. Virtual Grid Query, Search & Copy (10-13) ====================

export function querySheetPage(params: {
  sheetId: string;
  startRow: number;
  endRow: number;
  sortModel: SortSpec[];
  filterModel: ColumnFilterSpec[];
  valueMode: ValueMode;
  useWorkingSteps?: boolean;
  taskId: string;
}): Promise<QueryPageResult> {
  return call<QueryPageResult>('query_sheet_page', params);
}

export function queryColumnDistinctValues(params: {
  sheetId: string;
  colIdx: number;
  search?: string;
  limit: number;
  valueMode: ValueMode;
  useWorkingSteps?: boolean;
  taskId: string;
}): Promise<DistinctValuesResult> {
  return call<DistinctValuesResult>('query_column_distinct_values', params);
}

export function searchSheet(params: {
  sheetId: string;
  query: string;
  colIdx?: number;
  caseSensitive: boolean;
  exact: boolean;
  sortModel: SortSpec[];
  filterModel: ColumnFilterSpec[];
  filterValueMode: ValueMode;
  searchValueMode: ValueMode;
  useWorkingSteps?: boolean;
  limit: number;
  taskId: string;
}): Promise<SearchResult> {
  return call<SearchResult>('search_sheet', params);
}

export function copySheetRange(params: {
  sheetId: string;
  range: CellRange;
  colIndices: number[];
  sortModel: SortSpec[];
  filterModel: ColumnFilterSpec[];
  valueMode: ValueMode;
  includeHeaders: boolean;
  statsOnly?: boolean;
  useWorkingSteps?: boolean;
  taskId: string;
}): Promise<CopyRangeResult> {
  return call<CopyRangeResult>('copy_sheet_range', params);
}

// ==================== 4. Health Check & Controlled Edits (14-20) ====================

export function runHealthCheck(
  sheetId: string,
  taskId: string,
  onProgress?: ProgressCallback,
): Promise<HealthReport> {
  return call<HealthReport>('run_health_check', {
    sheetId,
    taskId,
    onProgress: createProgressChannel(onProgress),
  });
}

export function applyCellEdit(
  sheetId: string,
  rowId: number,
  colIdx: number,
  newValue: string,
  taskId?: string,
  onProgress?: ProgressCallback,
): Promise<ApplyCellEditResponse> {
  return call<ApplyCellEditResponse>('apply_cell_edit', {
    sheetId,
    rowId,
    colIdx,
    newValue,
    taskId,
    onProgress: createProgressChannel(onProgress),
  });
}

export function undoCellEdit(
  sheetId: string,
  taskId?: string,
  onProgress?: ProgressCallback,
): Promise<UndoCellEditResponse> {
  return call<UndoCellEditResponse>('undo_cell_edit', {
    sheetId,
    taskId,
    onProgress: createProgressChannel(onProgress),
  });
}

export function redoCellEdit(
  sheetId: string,
  taskId?: string,
  onProgress?: ProgressCallback,
): Promise<RedoCellEditResponse> {
  return call<RedoCellEditResponse>('redo_cell_edit', {
    sheetId,
    taskId,
    onProgress: createProgressChannel(onProgress),
  });
}

export function restoreCellOriginal(
  sheetId: string,
  rowId: number,
  colIdx: number,
  taskId?: string,
  onProgress?: ProgressCallback,
): Promise<RestoreCellResponse> {
  return call<RestoreCellResponse>('restore_cell_original', {
    sheetId,
    rowId,
    colIdx,
    taskId,
    onProgress: createProgressChannel(onProgress),
  });
}

export function clearAllCellEdits(
  sheetId: string,
  taskId?: string,
  onProgress?: ProgressCallback,
): Promise<ClearEditsResponse> {
  return call<ClearEditsResponse>('clear_all_cell_edits', {
    sheetId,
    taskId,
    onProgress: createProgressChannel(onProgress),
  });
}

export function listCellEdits(sheetId: string): Promise<CellEditRecord[]> {
  return call<CellEditRecord[]>('list_cell_edits', { sheetId });
}

// ==================== 5. Process, AST, Pivot & Recipe (21-31) ====================

export function getSheetSteps(sheetId: string): Promise<SheetStepsState> {
  return call<SheetStepsState>('get_sheet_steps', { sheetId });
}

export function previewExpression(params: {
  sheetId: string;
  expr: string;
  sampleSize?: number;
  useWorkingSteps?: boolean;
}): Promise<PreviewExpressionResult> {
  return call<PreviewExpressionResult>('preview_expression', {
    sampleSize: 5,
    ...params,
  });
}

export function applyStep(params: {
  sheetId: string;
  step: RecipeStep;
  replaceLastPivot?: boolean;
  taskId: string;
  onProgress?: ProgressCallback;
}): Promise<SheetStepsState> {
  return call<SheetStepsState>('apply_step', {
    sheetId: params.sheetId,
    step: params.step,
    replaceLastPivot: params.replaceLastPivot,
    taskId: params.taskId,
    onProgress: createProgressChannel(params.onProgress),
  });
}

export function undoStep(sheetId: string): Promise<SheetStepsState> {
  return call<SheetStepsState>('undo_step', { sheetId });
}

export function resetSteps(sheetId: string): Promise<SheetStepsState> {
  return call<SheetStepsState>('reset_steps', { sheetId });
}

export function commitStepsToSheet(sheetId: string): Promise<CommitStepsResult> {
  return call<CommitStepsResult>('commit_steps_to_sheet', { sheetId });
}

export function readRecipeFile(path: string): Promise<Recipe> {
  return call<Recipe>('read_recipe_file', { path });
}

export function replayRecipe(params: {
  sheetId: string;
  steps: RecipeStep[];
  taskId: string;
  onProgress?: ProgressCallback;
}): Promise<SheetStepsState> {
  return call<SheetStepsState>('replay_recipe', {
    sheetId: params.sheetId,
    steps: params.steps,
    taskId: params.taskId,
    onProgress: createProgressChannel(params.onProgress),
  });
}

export function pivotDrillDetail(params: {
  sourceSheetId: string;
  sourceStepIndex?: number;
  pivotConfig: PivotConfig;
  rowTarget: DrillRowTarget;
  colTarget: DrillColTarget;
  taskId: string;
}): Promise<PivotDrillResult> {
  return call<PivotDrillResult>('pivot_drill_detail', params);
}

export function saveResultAsSheet(params: {
  source: SaveResultSource;
  targetDatasetId: string;
  sheetName: string;
}): Promise<SaveResultAsSheetResponse> {
  return call<SaveResultAsSheetResponse>('save_result_as_sheet', params);
}

export function closeTempSheet(tempSheetId: string): Promise<void> {
  return call<void>('close_temp_sheet', { tempSheetId });
}

// ==================== 6. Compare, Join/Union, Charts & KPI (32-35) ====================

export function compareSheets(params: {
  baselineSheetId: string;
  targetSheetId: string;
  config: CompareConfig;
  taskId: string;
  onProgress?: ProgressCallback;
}): Promise<DiffOrJoinResponse> {
  return call<DiffOrJoinResponse>('compare_sheets', {
    baselineSheetId: params.baselineSheetId,
    targetSheetId: params.targetSheetId,
    config: params.config,
    taskId: params.taskId,
    onProgress: createProgressChannel(params.onProgress),
  });
}

export function joinOrUnionSheets(params: {
  leftSheetId: string;
  rightSheetIds: string[];
  config: JoinConfig | UnionConfig;
  taskId: string;
  onProgress?: ProgressCallback;
}): Promise<DiffOrJoinResponse> {
  return call<DiffOrJoinResponse>('join_or_union_sheets', {
    leftSheetId: params.leftSheetId,
    rightSheetIds: params.rightSheetIds,
    config: params.config,
    taskId: params.taskId,
    onProgress: createProgressChannel(params.onProgress),
  });
}

export function queryChartSeries(params: {
  sheetId: string;
  config: ChartQueryConfig;
  useWorkingSteps?: boolean;
  taskId: string;
}): Promise<ChartSeriesPayload> {
  return call<ChartSeriesPayload>('query_chart_series', params);
}

export function queryKpiMetrics(
  items: ReportKpiItem[],
  taskId: string,
): Promise<KpiMetricsResponse> {
  return call<KpiMetricsResponse>('query_kpi_metrics', { items, taskId });
}

// ==================== 7. Safe Export & Task Control (36-43) ====================

export function pickExportDir(): Promise<PickDirResult> {
  return call<PickDirResult>('pick_export_dir');
}

export function exportDataset(params: {
  sheetIds: string[];
  format: ExportFormat;
  targetPath: string;
  valueMode: ValueMode;
  options: ExportOptions;
  useWorkingSteps?: boolean;
  taskId: string;
  onProgress?: ProgressCallback;
}): Promise<ExportDatasetResult> {
  return call<ExportDatasetResult>('export_dataset', {
    sheetIds: params.sheetIds,
    format: params.format,
    targetPath: params.targetPath,
    valueMode: params.valueMode,
    options: params.options,
    useWorkingSteps: params.useWorkingSteps,
    taskId: params.taskId,
    onProgress: createProgressChannel(params.onProgress),
  });
}

export function exportVectorPdf(params: {
  reportSpec: ReportDocumentSpec;
  targetPath?: string;
  printPreview?: boolean;
  taskId: string;
  onProgress?: ProgressCallback;
}): Promise<ExportPdfResult> {
  return call<ExportPdfResult>('export_vector_pdf', {
    reportSpec: params.reportSpec,
    targetPath: params.targetPath,
    printPreview: params.printPreview,
    taskId: params.taskId,
    onProgress: createProgressChannel(params.onProgress),
  });
}

export function saveTextArtifact(
  targetPath: string,
  content: string,
): Promise<SaveArtifactResult> {
  return call<SaveArtifactResult>('save_text_artifact', { targetPath, content });
}

export async function saveBinaryFile(
  targetPath: string,
  data: Uint8Array,
): Promise<SaveArtifactResult> {
  try {
    return await invoke<SaveArtifactResult>('save_binary_file', data, {
      headers: { 'x-target-path': encodeURIComponent(targetPath) },
    });
  } catch (err: unknown) {
    throw unpackAppError(err);
  }
}

export function getUniqueFilepath(path: string): Promise<string> {
  return call<string>('get_unique_filepath', { path });
}

export function showInFolder(path: string): Promise<void> {
  return call<void>('show_in_folder', { path });
}

export function cancelTask(taskId: string): Promise<boolean> {
  return call<boolean>('cancel_task', { taskId });
}
