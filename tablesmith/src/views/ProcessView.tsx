import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { open as openDialog } from '@tauri-apps/plugin-dialog';
import {
  BarChart3,
  Calculator,
  Check,
  Filter,
  FolderOpen,
  GitCompare,
  Loader2,
  Play,
  Plus,
  RotateCcw,
  Save,
  Shield,
  Sparkles,
  Table2,
  Trash2,
  Undo2,
} from 'lucide-react';
import ConfirmDialog from '../components/common/ConfirmDialog';
import EmptyDataState from '../components/common/EmptyDataState';
import VirtualDataGrid, { type VirtualDataGridHandle } from '../components/grid/VirtualDataGrid';
import PivotDrillModal from '../components/modals/PivotDrillModal';
import {
  applyStep,
  closeTempSheet,
  commitStepsToSheet,
  compareSheets,
  getSheetSteps,
  joinOrUnionSheets,
  pickExportDir,
  pivotDrillDetail,
  previewExpression,
  queryColumnDistinctValues,
  readRecipeFile,
  replayRecipe,
  resetSteps,
  saveResultAsSheet,
  saveTextArtifact,
  undoStep,
  unpackAppError,
  workspaceSetActive,
} from '../ipc/client';
import { createTaskId } from '../ipc/progress';
import { useCancelableTask } from '../hooks/useCancelableTask';
import { useGlobalShortcuts } from '../hooks/useGlobalShortcuts';
import {
  selectActiveDataset,
  selectActiveSheet,
  useDataStore,
} from '../store/useDataStore';
import type {
  DiffOrJoinSummary,
  DrillColTarget,
  DrillRowTarget,
  FilterOperator,
  MaskStrategy,
  PageRow,
  PivotMetric,
  PivotPreFilter,
  PivotSortBy,
  PreviewExpressionResult,
  Recipe,
  RecipeStep,
  SheetMeta,
  SheetStepsState,
} from '../types';

type ToolTab = 'clean' | 'filter' | 'expr' | 'mask' | 'pivot' | 'compare';

function joinPath(dir: string, fileName: string): string {
  const clean = dir.replace(/[/\\]+$/, '');
  const sep = clean.includes('\\') ? '\\' : '/';
  return `${clean}${sep}${fileName}`;
}

const FILTER_OPS: ReadonlyArray<{ value: FilterOperator; label: string }> = [
  { value: 'contains', label: '包含' },
  { value: 'not_contains', label: '不包含' },
  { value: 'eq', label: '等于' },
  { value: 'neq', label: '不等于' },
  { value: 'gt', label: '大于' },
  { value: 'gte', label: '大于等于' },
  { value: 'lt', label: '小于' },
  { value: 'lte', label: '小于等于' },
  { value: 'is_empty', label: '为空' },
  { value: 'not_empty', label: '不为空' },
];

const ProcessView: React.FC = () => {
  const navigate = useNavigate();
  const datasets = useDataStore((s) => s.datasets);
  const activeDatasetIndex = useDataStore((s) => s.activeDatasetIndex);
  const activeSheetIndex = useDataStore((s) => s.activeSheetIndex);
  const activeDataset = useDataStore(selectActiveDataset);
  const activeSheet = useDataStore(selectActiveSheet);
  const valueMode = useDataStore((s) => s.valueMode);
  const setActiveSelection = useDataStore((s) => s.setActiveSelection);
  const updateSheetMeta = useDataStore((s) => s.updateSheetMeta);
  const appendSheetToDataset = useDataStore((s) => s.appendSheetToDataset);
  const pendingStepTemplate = useDataStore((s) => s.pendingStepTemplate);
  const setPendingStepTemplate = useDataStore((s) => s.setPendingStepTemplate);
  const lastRecordedRecipe = useDataStore((s) => s.lastRecordedRecipe);
  const setLastRecordedRecipe = useDataStore((s) => s.setLastRecordedRecipe);
  const lastExportDir = useDataStore((s) => s.lastExportDir);
  const setLastExportDir = useDataStore((s) => s.setLastExportDir);
  const setActiveProgress = useDataStore((s) => s.setActiveProgress);
  const pushToast = useDataStore((s) => s.pushToast);

  const opTask = useCancelableTask();
  const gridRef = useRef<VirtualDataGridHandle | null>(null);

  const [toolTab, setToolTab] = useState<ToolTab>('clean');
  const [stepsState, setStepsState] = useState<SheetStepsState | null>(null);
  const [busy, setBusy] = useState(false);
  const [overwriteConfirmOpen, setOverwriteConfirmOpen] = useState(false);
  const [carriedDismissedFor, setCarriedDismissedFor] = useState<string | null>(null);

  // Preserve source headers before the last pivot so iterative pivot tuning stays clean
  const [pivotSourceHeaders, setPivotSourceHeaders] = useState<string[]>([]);

  // --- Tab 1: Clean drafts ---
  const [dedupeCol, setDedupeCol] = useState('__ALL__');
  const [showDeleteCols, setShowDeleteCols] = useState(false);
  const [deleteSelectedCols, setDeleteSelectedCols] = useState<string[]>([]);
  const [replaceCol, setReplaceCol] = useState('');
  const [replaceFind, setReplaceFind] = useState('');
  const [replaceWith, setReplaceWith] = useState('');
  const [replaceCase, setReplaceCase] = useState(false);
  const [splitCol, setSplitCol] = useState('');
  const [splitDelim, setSplitDelim] = useState('-');
  const [splitNewCols, setSplitNewCols] = useState('拆分1,拆分2');
  const [fillCol, setFillCol] = useState('');
  const [fillStrategy, setFillStrategy] = useState<'drop_row' | 'default_value'>('default_value');
  const [fillDefault, setFillDefault] = useState('0');

  // --- Tab 2: Composite Filter drafts ---
  const [filterLogic, setFilterLogic] = useState<'AND' | 'OR'>('AND');
  const [filterRules, setFilterRules] = useState<
    Array<{ col: string; op: FilterOperator; value: string }>
  >([]);

  // --- Tab 3: AST Expression drafts ---
  const [exprNewCol, setExprNewCol] = useState('计算列');
  const [exprText, setExprText] = useState('');
  const [exprPreview, setExprPreview] = useState<PreviewExpressionResult | null>(null);

  // --- Tab 4: Mask drafts ---
  const [maskCol, setMaskCol] = useState('');
  const [maskStrategy, setMaskStrategy] = useState<MaskStrategy>('phone');

  // --- Tab 5: Pivot drafts ---
  const [pivotRow1, setPivotRow1] = useState('');
  const [pivotRow2, setPivotRow2] = useState('');
  const [pivotColDim, setPivotColDim] = useState('');
  const [pivotMetrics, setPivotMetrics] = useState<PivotMetric[]>([
    { id: 'm1', valueField: '', aggType: 'sum', valueMode: 'raw' },
  ]);
  const [pivotSortKind, setPivotSortKind] = useState<PivotSortBy['kind']>('default');
  const [pivotShowRowTotals, setPivotShowRowTotals] = useState(true);
  const [pivotShowColTotals, setPivotShowColTotals] = useState(true);
  const [slicerCol, setSlicerCol] = useState('');
  const [slicerSearch, setSlicerSearch] = useState('');
  const [slicerCandidates, setSlicerCandidates] = useState<string[]>([]);
  const [pivotPreFilters, setPivotPreFilters] = useState<PivotPreFilter[]>([]);

  // Pivot drill-down modal
  const [drillModal, setDrillModal] = useState<{
    open: boolean;
    label: string;
    resultSheet: SheetMeta | null;
  }>({ open: false, label: '', resultSheet: null });

  // --- Tab 6: Compare / JOIN / Union drafts ---
  const [combineMode, setCombineMode] = useState<'compare' | 'join' | 'union'>('compare');
  const [targetSheetId, setTargetSheetId] = useState('');
  const [leftKeyCol, setLeftKeyCol] = useState('');
  const [rightKeyCol, setRightKeyCol] = useState('');
  const [compareIgnoreTrim, setCompareIgnoreTrim] = useState(true);
  const [compareIgnoreCase, setCompareIgnoreCase] = useState(false);
  const [joinType, setJoinType] = useState<'inner' | 'left' | 'right' | 'full'>('left');
  const [joinDupMode, setJoinDupMode] = useState<'first_match' | 'all_matches'>('first_match');
  const [unionSheetIds, setUnionSheetIds] = useState<string[]>([]);
  const [unionIncludeSource, setUnionIncludeSource] = useState(true);
  const [tempResult, setTempResult] = useState<{
    sheet: SheetMeta;
    summary: DiffOrJoinSummary;
    title: string;
  } | null>(null);

  const allSheets = useMemo(
    () =>
      datasets.flatMap((ds) =>
        ds.sheets.map((sh) => ({
          datasetId: ds.datasetId,
          fileName: ds.fileName,
          sheet: sh,
        })),
      ),
    [datasets],
  );

  const workingSheet = stepsState?.workingSheetMeta ?? activeSheet;
  const steps = stepsState?.steps ?? [];
  const lastStep = steps.length > 0 ? steps[steps.length - 1] : undefined;
  const lastStepIsPivot = lastStep?.opType === 'pivot';

  // Sync persisted steps when switching activeSheet
  useEffect(() => {
    if (!activeSheet) {
      setStepsState(null);
      return;
    }
    let alive = true;
    void getSheetSteps(activeSheet.sheetId)
      .then((state) => {
        if (!alive) return;
        setStepsState(state);
        const lastIsPiv = state.steps[state.steps.length - 1]?.opType === 'pivot';
        if (!lastIsPiv) {
          setPivotSourceHeaders(state.workingSheetMeta.headers);
        } else {
          setPivotSourceHeaders(activeSheet.headers);
        }
      })
      .catch(() => {
        if (alive) {
          setStepsState({
            sheetId: activeSheet.sheetId,
            steps: [],
            workingSheetMeta: activeSheet,
          });
          setPivotSourceHeaders(activeSheet.headers);
        }
      });

    return () => {
      alive = false;
    };
  }, [activeSheet]);

  // Cleanup temp compare/join sheet on unmount
  useEffect(() => {
    return () => {
      if (tempResult) {
        void closeTempSheet(tempResult.sheet.sheetId).catch(() => {});
      }
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Initialize field defaults when workingSheet / pivotSourceHeaders change
  useEffect(() => {
    if (!workingSheet || workingSheet.headers.length === 0) return;
    const h0 = workingSheet.headers[0] ?? '';
    setReplaceCol((prev) => (workingSheet.headers.includes(prev) ? prev : h0));
    setSplitCol((prev) => (workingSheet.headers.includes(prev) ? prev : h0));
    setFillCol((prev) => (workingSheet.headers.includes(prev) ? prev : h0));
    setMaskCol((prev) => (workingSheet.headers.includes(prev) ? prev : h0));
    setLeftKeyCol((prev) => (workingSheet.headers.includes(prev) ? prev : h0));
  }, [workingSheet]);

  useEffect(() => {
    const srcCols = pivotSourceHeaders.length > 0 ? pivotSourceHeaders : activeSheet?.headers ?? [];
    if (srcCols.length === 0) return;
    const profiles = activeSheet?.columnProfiles ?? [];
    const firstTextIdx = profiles.findIndex((p) => p === 'text' || p === 'date');
    const firstNumIdx = profiles.findIndex((p) => p === 'number');
    const defaultRow = srcCols[firstTextIdx >= 0 ? firstTextIdx : 0] ?? srcCols[0] ?? '';
    const defaultVal =
      srcCols[firstNumIdx >= 0 ? firstNumIdx : Math.min(1, srcCols.length - 1)] ??
      srcCols[0] ??
      '';

    setPivotRow1((prev) => (srcCols.includes(prev) ? prev : defaultRow));
    setPivotRow2((prev) => (prev && srcCols.includes(prev) ? prev : ''));
    setPivotColDim((prev) => (prev && srcCols.includes(prev) ? prev : ''));
    setPivotMetrics((prev) =>
      prev.map((m) => ({
        ...m,
        valueField: srcCols.includes(m.valueField) ? m.valueField : defaultVal,
      })),
    );
  }, [pivotSourceHeaders, activeSheet]);

  // Default target sheet for Compare/JOIN
  useEffect(() => {
    if (!activeSheet) return;
    const other = allSheets.find((item) => item.sheet.sheetId !== activeSheet.sheetId);
    const chosen = other?.sheet ?? activeSheet;
    setTargetSheetId((prev) =>
      allSheets.some((x) => x.sheet.sheetId === prev) ? prev : chosen.sheetId,
    );
    setRightKeyCol((prev) =>
      chosen.headers.includes(prev) ? prev : chosen.headers[0] ?? '',
    );
    setUnionSheetIds((prev) =>
      prev.length >= 2
        ? prev
        : other
          ? [activeSheet.sheetId, other.sheet.sheetId]
          : [activeSheet.sheetId],
    );
  }, [activeSheet, allSheets]);

  const executeStep = useCallback(
    async (step: RecipeStep, replaceLastPivot = false) => {
      if (!activeSheet) return;
      const prevHeaders = stepsState?.workingSheetMeta.headers ?? activeSheet.headers;
      const taskId = opTask.beginTask('step');
      setBusy(true);
      try {
        const nextState = await applyStep({
          sheetId: activeSheet.sheetId,
          step,
          replaceLastPivot,
          taskId,
          onProgress: (p) => setActiveProgress(p),
        });
        if (!opTask.isCurrent(taskId)) return;
        if (step.type === 'pivot' && !replaceLastPivot) {
          setPivotSourceHeaders(prevHeaders);
        } else if (step.type !== 'pivot') {
          setPivotSourceHeaders(nextState.workingSheetMeta.headers);
        }
        setStepsState(nextState);
        setLastRecordedRecipe(nextState.steps.map((s) => s.step));
        updateSheetMeta(activeSheet.sheetId, (prev) => ({
          ...prev,
          stepCount: nextState.steps.length,
        }));
        if (tempResult) {
          void closeTempSheet(tempResult.sheet.sheetId).catch(() => {});
          setTempResult(null);
        }
        gridRef.current?.refreshCache();
      } catch (err: unknown) {
        const appErr = unpackAppError(err);
        if (appErr.code !== 'CANCELLED') {
          pushToast({
            type: 'error',
            message: `执行加工步骤失败：${appErr.message}`,
            persistent: true,
          });
        }
      } finally {
        if (opTask.isCurrent(taskId)) {
          setBusy(false);
          setActiveProgress(null);
          opTask.clearIfCurrent(taskId);
        }
      }
    },
    [
      activeSheet,
      opTask,
      pushToast,
      setActiveProgress,
      setLastRecordedRecipe,
      stepsState,
      tempResult,
      updateSheetMeta,
    ],
  );

  // Consume one-click fix template transferred from HealthCheckDrawer
  useEffect(() => {
    if (pendingStepTemplate && activeSheet && !busy) {
      const tpl = pendingStepTemplate;
      setPendingStepTemplate(null);
      void executeStep(tpl);
    }
  }, [pendingStepTemplate, activeSheet, busy, executeStep, setPendingStepTemplate]);

  // 150ms debounced AST expression preview
  useEffect(() => {
    if (toolTab !== 'expr' || !activeSheet || !exprText.trim()) {
      setExprPreview(null);
      return;
    }
    const timer = window.setTimeout(() => {
      void previewExpression({
        sheetId: activeSheet.sheetId,
        expr: exprText,
        sampleSize: 5,
        useWorkingSteps: steps.length > 0,
      })
        .then(setExprPreview)
        .catch(() => setExprPreview(null));
    }, 150);
    return () => window.clearTimeout(timer);
  }, [toolTab, activeSheet, exprText, steps.length]);

  // Pivot slicer distinct values lookup
  useEffect(() => {
    if (toolTab !== 'pivot' || !activeSheet || !slicerCol) {
      setSlicerCandidates([]);
      return;
    }
    const colIdx = pivotSourceHeaders.indexOf(slicerCol);
    if (colIdx < 0) return;
    const timer = window.setTimeout(() => {
      void queryColumnDistinctValues({
        sheetId: activeSheet.sheetId,
        colIdx,
        search: slicerSearch.trim() || undefined,
        limit: 200,
        valueMode: 'raw',
        useWorkingSteps: steps.length > 0 && !lastStepIsPivot,
        taskId: createTaskId('slicer'),
      })
        .then((res) => setSlicerCandidates(res.values))
        .catch(() => setSlicerCandidates([]));
    }, 120);
    return () => window.clearTimeout(timer);
  }, [toolTab, activeSheet, slicerCol, slicerSearch, pivotSourceHeaders, steps.length, lastStepIsPivot]);

  const handleUndo = useCallback(async () => {
    if (!activeSheet || steps.length === 0 || busy) return;
    setBusy(true);
    try {
      const next = await undoStep(activeSheet.sheetId);
      setStepsState(next);
      const lastPiv = next.steps[next.steps.length - 1]?.opType === 'pivot';
      if (!lastPiv) {
        setPivotSourceHeaders(next.workingSheetMeta.headers);
      }
      setLastRecordedRecipe(next.steps.length > 0 ? next.steps.map((s) => s.step) : null);
      updateSheetMeta(activeSheet.sheetId, (prev) => ({ ...prev, stepCount: next.steps.length }));
      gridRef.current?.refreshCache();
    } catch (err: unknown) {
      pushToast({ type: 'error', message: unpackAppError(err).message, persistent: true });
    } finally {
      setBusy(false);
    }
  }, [activeSheet, busy, pushToast, setLastRecordedRecipe, steps.length, updateSheetMeta]);

  const handleReset = useCallback(async () => {
    if (!activeSheet || steps.length === 0 || busy) return;
    setBusy(true);
    try {
      const next = await resetSteps(activeSheet.sheetId);
      setStepsState(next);
      setPivotSourceHeaders(next.workingSheetMeta.headers);
      updateSheetMeta(activeSheet.sheetId, (prev) => ({ ...prev, stepCount: 0 }));
      gridRef.current?.refreshCache();
    } catch (err: unknown) {
      pushToast({ type: 'error', message: unpackAppError(err).message, persistent: true });
    } finally {
      setBusy(false);
    }
  }, [activeSheet, busy, pushToast, steps.length, updateSheetMeta]);

  const handleCommitOverwrite = async (): Promise<void> => {
    if (!activeSheet) return;
    setOverwriteConfirmOpen(false);
    setBusy(true);
    try {
      const res = await commitStepsToSheet(activeSheet.sheetId);
      updateSheetMeta(activeSheet.sheetId, () => res.committedSheetMeta);
      setStepsState({
        sheetId: activeSheet.sheetId,
        steps: [],
        workingSheetMeta: res.committedSheetMeta,
      });
      setPivotSourceHeaders(res.committedSheetMeta.headers);
      gridRef.current?.refreshCache();
      pushToast({
        type: 'success',
        message: `已覆盖工作表「${res.committedSheetMeta.name}」（${res.committedSheetMeta.rowCount.toLocaleString('zh-CN')} 行）`,
      });
    } catch (err: unknown) {
      pushToast({ type: 'error', message: unpackAppError(err).message, persistent: true });
    } finally {
      setBusy(false);
    }
  };

  const handleSaveAsNewSheet = async (
    customName?: string,
    activateAndChart = false,
  ): Promise<void> => {
    if (!activeDataset || !activeSheet) return;
    setBusy(true);
    try {
      const source = tempResult
        ? ({ kind: 'temp', tempSheetId: tempResult.sheet.sheetId } as const)
        : ({ kind: 'workingSteps', sheetId: activeSheet.sheetId } as const);
      const sheetName =
        customName ??
        (tempResult
          ? tempResult.title
          : lastStepIsPivot
            ? `透视表_${activeSheet.name}`
            : `加工_${activeSheet.name}`);
      const res = await saveResultAsSheet({
        source,
        targetDatasetId: activeDataset.datasetId,
        sheetName: sheetName.slice(0, 31),
      });
      appendSheetToDataset(activeDataset.datasetId, res.newSheetMeta, activateAndChart);
      if (activateAndChart) {
        const st = useDataStore.getState();
        void workspaceSetActive(st.activeDatasetIndex, st.activeSheetIndex).catch(() => {});
        navigate('/chart');
      } else {
        pushToast({
          type: 'success',
          message: `已另存为新工作表「${res.newSheetMeta.name}」`,
        });
      }
    } catch (err: unknown) {
      pushToast({ type: 'error', message: unpackAppError(err).message, persistent: true });
    } finally {
      setBusy(false);
    }
  };

  const handleSaveRecipeFile = async (): Promise<void> => {
    if (!activeSheet || steps.length === 0) return;
    try {
      let dir = lastExportDir;
      if (!dir) {
        const picked = await pickExportDir();
        if (!picked.dirPath) return;
        dir = picked.dirPath;
        setLastExportDir(dir);
      }
      const recipe: Recipe = {
        version: 1,
        name: `${activeSheet.name}_步骤`,
        sourceHeaders: activeSheet.headers,
        steps: steps.map((s) => s.step),
      };
      const fileName = `${activeSheet.name.replace(/[/\\:*?"<>|]/g, '_')}.tablesmith-steps.json`;
      const res = await saveTextArtifact(joinPath(dir, fileName), JSON.stringify(recipe, null, 2));
      pushToast({
        type: 'success',
        message: `步骤文件已保存：${res.savedPath}`,
        actionLabel: '在文件夹中显示',
        actionPath: res.savedPath,
      });
    } catch (err: unknown) {
      pushToast({ type: 'error', message: unpackAppError(err).message, persistent: true });
    }
  };

  const handleLoadRecipeFile = async (): Promise<void> => {
    if (!activeSheet) return;
    try {
      const selected = await openDialog({
        multiple: false,
        title: '选择步骤配方文件',
        filters: [{ name: '表匠步骤配方', extensions: ['json'] }],
      });
      if (!selected || Array.isArray(selected)) return;
      const recipe = await readRecipeFile(selected);
      await handleReplaySteps(recipe.steps);
    } catch (err: unknown) {
      pushToast({
        type: 'error',
        message: `加载步骤失败：${unpackAppError(err).message}`,
        persistent: true,
      });
    }
  };

  const handleReplaySteps = async (recipeSteps: RecipeStep[]): Promise<void> => {
    if (!activeSheet || recipeSteps.length === 0) return;
    const taskId = opTask.beginTask('replay');
    setBusy(true);
    try {
      const next = await replayRecipe({
        sheetId: activeSheet.sheetId,
        steps: recipeSteps,
        taskId,
        onProgress: (p) => setActiveProgress(p),
      });
      setStepsState(next);
      setPivotSourceHeaders(
        next.steps[next.steps.length - 1]?.opType === 'pivot'
          ? activeSheet.headers
          : next.workingSheetMeta.headers,
      );
      updateSheetMeta(activeSheet.sheetId, (prev) => ({ ...prev, stepCount: next.steps.length }));
      gridRef.current?.refreshCache();
      pushToast({ type: 'success', message: `已成功重放 ${recipeSteps.length} 个处理步骤` });
    } catch (err: unknown) {
      const appErr = unpackAppError(err);
      if (appErr.code !== 'CANCELLED') {
        pushToast({
          type: 'error',
          message: `步骤重放失败：${appErr.message}`,
          persistent: true,
        });
      }
    } finally {
      setBusy(false);
      setActiveProgress(null);
      opTask.clearIfCurrent(taskId);
    }
  };

  const handleRunPivot = async (): Promise<void> => {
    const rowFields = [pivotRow1, pivotRow2].filter((f) => f.trim().length > 0);
    const validMetrics = pivotMetrics.filter((m) => m.valueField.trim().length > 0);
    if (rowFields.length === 0 || validMetrics.length === 0) {
      pushToast({ type: 'warning', message: '请至少选择一个行维度列和一个度量值列' });
      return;
    }
    const step: RecipeStep = {
      type: 'pivot',
      config: {
        rowFields,
        colField: pivotColDim || undefined,
        metrics: validMetrics,
        preFilters: pivotPreFilters.filter((pf) => pf.selectedValues.length > 0),
        sortBy: { kind: pivotSortKind, metricId: validMetrics[0]?.id },
        showRowTotals: pivotShowRowTotals,
        showColTotals: pivotShowColTotals,
      },
    };
    await executeStep(step, lastStepIsPivot);
  };

  const handlePivotDoubleClick = useCallback(
    async (row: PageRow, colIdx: number) => {
      if (!activeSheet || !lastStepIsPivot || !lastStep || lastStep.step.type !== 'pivot') return;
      const pivotCols = stepsState?.workingSheetMeta.pivotCols;
      const colDesc = pivotCols?.find((d) => d.colIdx === colIdx);
      if (!colDesc || colDesc.role === 'rowDim') return;

      const rowDimCount = lastStep.step.config.rowFields.length;
      const rowTarget: DrillRowTarget = row.isTotalRow
        ? { kind: 'total' }
        : { kind: 'keys', values: row.cells.slice(0, rowDimCount) };
      const colTarget: DrillColTarget =
        colDesc.role === 'rowTotalMetric'
          ? { kind: 'total' }
          : { kind: 'value', value: colDesc.colDimValue ?? '' };

      try {
        const res = await pivotDrillDetail({
          sourceSheetId: activeSheet.sheetId,
          sourceStepIndex: stepsState?.pivotSourceStepIndex,
          pivotConfig: lastStep.step.config,
          rowTarget,
          colTarget,
          taskId: createTaskId('drill'),
        });
        setDrillModal({ open: true, label: res.label, resultSheet: res.resultSheet });
      } catch (err: unknown) {
        pushToast({
          type: 'error',
          message: `透视下钻失败：${unpackAppError(err).message}`,
          persistent: true,
        });
      }
    },
    [activeSheet, lastStep, lastStepIsPivot, pushToast, stepsState],
  );

  const handleRunCompareOrJoin = async (): Promise<void> => {
    if (!activeSheet) return;
    const taskId = opTask.beginTask('combine');
    setBusy(true);
    try {
      if (tempResult) {
        void closeTempSheet(tempResult.sheet.sheetId).catch(() => {});
        setTempResult(null);
      }

      if (combineMode === 'compare') {
        const res = await compareSheets({
          baselineSheetId: activeSheet.sheetId,
          targetSheetId,
          config: {
            keyPairs: [{ baselineCol: leftKeyCol, targetCol: rightKeyCol }],
            ignoreTrim: compareIgnoreTrim,
            ignoreCase: compareIgnoreCase,
          },
          taskId,
          onProgress: (p) => setActiveProgress(p),
        });
        setTempResult({ sheet: res.resultSheet, summary: res.summary, title: '差异对比结果' });
      } else if (combineMode === 'join') {
        const res = await joinOrUnionSheets({
          leftSheetId: activeSheet.sheetId,
          rightSheetIds: [targetSheetId],
          config: {
            kind: 'join',
            joinType,
            keyPairs: [{ leftCol: leftKeyCol, rightCol: rightKeyCol }],
            duplicateMode: joinDupMode,
          },
          taskId,
          onProgress: (p) => setActiveProgress(p),
        });
        setTempResult({ sheet: res.resultSheet, summary: res.summary, title: `关联_${joinType}` });
      } else {
        const extra = unionSheetIds.filter((id) => id !== activeSheet.sheetId);
        if (extra.length === 0) {
          pushToast({ type: 'warning', message: '纵向合并至少需要选择 2 张工作表' });
          return;
        }
        const res = await joinOrUnionSheets({
          leftSheetId: activeSheet.sheetId,
          rightSheetIds: extra,
          config: {
            kind: 'union',
            includeSourceColumn: unionIncludeSource,
          },
          taskId,
          onProgress: (p) => setActiveProgress(p),
        });
        setTempResult({ sheet: res.resultSheet, summary: res.summary, title: '纵向合并结果' });
      }
    } catch (err: unknown) {
      const appErr = unpackAppError(err);
      if (appErr.code !== 'CANCELLED') {
        pushToast({ type: 'error', message: appErr.message, persistent: true });
      }
    } finally {
      setBusy(false);
      setActiveProgress(null);
      opTask.clearIfCurrent(taskId);
    }
  };

  const shortcutHandlers = useMemo(
    () => ({
      onUndo: () => {
        if (steps.length === 0) return false;
        void handleUndo();
        return true;
      },
      hasBlockingModal: () => Boolean(document.querySelector('[data-modal-blocking="true"]')),
    }),
    [handleUndo, steps.length],
  );
  useGlobalShortcuts(shortcutHandlers);

  if (!activeDataset || !activeSheet || !workingSheet) {
    return (
      <EmptyDataState
        title="尚未加载可加工的数据源"
        description="导入本地表格后，即可在此执行清洗规整、复合筛选、公式计算列、合规脱敏、多值透视下钻与跨表对比关联。"
      />
    );
  }

  const previewSheet = tempResult?.sheet ?? workingSheet;
  const showCarriedBanner =
    Boolean(lastRecordedRecipe && lastRecordedRecipe.length > 0) &&
    steps.length === 0 &&
    carriedDismissedFor !== activeSheet.sheetId;
  const targetSheetObj = allSheets.find((s) => s.sheet.sheetId === targetSheetId)?.sheet;

  return (
    <div className="h-full w-full flex flex-col overflow-hidden bg-slate-50 dark:bg-[#0b0f19]">
      {/* Top persistent recipe & preview pipeline bar */}
      <header
        data-testid="steps-panel"
        className="px-4 py-2 border-b border-slate-200 dark:border-slate-800 bg-white dark:bg-[#0e1524] space-y-2 shrink-0 text-xs"
      >
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-2.5">
            <label className="inline-flex items-center gap-1.5 text-slate-600 dark:text-slate-300">
              <span>数据文件</span>
              <select
                value={activeDatasetIndex}
                onChange={(e) => {
                  const idx = Number(e.target.value);
                  setActiveSelection(idx, 0);
                  void workspaceSetActive(idx, 0).catch(() => {});
                }}
                className="max-w-[180px] px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
              >
                {datasets.map((ds, idx) => (
                  <option key={ds.datasetId} value={idx}>
                    {ds.fileName}
                  </option>
                ))}
              </select>
            </label>

            <label className="inline-flex items-center gap-1.5 text-slate-600 dark:text-slate-300">
              <span>工作表</span>
              <select
                value={activeSheetIndex}
                onChange={(e) => {
                  const shIdx = Number(e.target.value);
                  setActiveSelection(activeDatasetIndex, shIdx);
                  void workspaceSetActive(activeDatasetIndex, shIdx).catch(() => {});
                }}
                className="max-w-[160px] px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
              >
                {activeDataset.sheets.map((sh, idx) => (
                  <option key={sh.sheetId} value={idx}>
                    {sh.name}
                  </option>
                ))}
              </select>
            </label>

            <span className="text-slate-500 dark:text-slate-400 tabular-nums whitespace-nowrap">
              当前预览 <strong className="text-slate-900 dark:text-slate-100">{previewSheet.rowCount}</strong> 行 ×{' '}
              <strong className="text-slate-900 dark:text-slate-100">{previewSheet.headers.length}</strong> 列
            </span>
          </div>

          <div className="flex flex-wrap items-center gap-1.5">
            <button
              type="button"
              disabled={steps.length === 0 || busy}
              onClick={() => void handleUndo()}
              className="inline-flex items-center gap-1 px-2 py-1 rounded border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 disabled:opacity-40 whitespace-nowrap"
            >
              <Undo2 className="w-3.5 h-3.5" />
              撤销
            </button>
            <button
              type="button"
              disabled={steps.length === 0 || busy}
              onClick={() => void handleReset()}
              className="inline-flex items-center gap-1 px-2 py-1 rounded border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 disabled:opacity-40 whitespace-nowrap"
            >
              <RotateCcw className="w-3.5 h-3.5" />
              重置
            </button>
            <button
              type="button"
              disabled={steps.length === 0 || busy}
              onClick={() => void handleSaveRecipeFile()}
              className="inline-flex items-center gap-1 px-2 py-1 rounded border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 disabled:opacity-40 whitespace-nowrap"
            >
              <Save className="w-3.5 h-3.5" />
              保存步骤
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => void handleLoadRecipeFile()}
              className="inline-flex items-center gap-1 px-2 py-1 rounded border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 disabled:opacity-40 whitespace-nowrap"
            >
              <FolderOpen className="w-3.5 h-3.5" />
              加载步骤
            </button>
            <button
              type="button"
              disabled={(steps.length === 0 && !tempResult) || busy}
              onClick={() => void handleSaveAsNewSheet()}
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded bg-blue-600 hover:bg-blue-700 text-white font-medium disabled:opacity-40 whitespace-nowrap"
            >
              <Plus className="w-3.5 h-3.5" />
              另存为新工作表
            </button>
            <button
              type="button"
              disabled={steps.length === 0 || busy || Boolean(tempResult)}
              onClick={() => setOverwriteConfirmOpen(true)}
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded border border-amber-400 dark:border-amber-700 bg-amber-50 dark:bg-amber-950/40 text-amber-800 dark:text-amber-300 font-medium disabled:opacity-40 whitespace-nowrap"
            >
              覆盖当前表
            </button>
          </div>
        </div>

        {/* Recorded steps strip */}
        {steps.length > 0 && (
          <ol
            data-testid="steps-list"
            className="flex flex-wrap items-center gap-1.5 pt-1 border-t border-slate-100 dark:border-slate-800"
          >
            {steps.map((s) => (
              <li
                key={s.stepIndex}
                className="inline-flex items-center gap-1 px-2 py-0.5 rounded-full bg-blue-50 dark:bg-blue-950/60 border border-blue-200 dark:border-blue-800/80 text-blue-800 dark:text-blue-200 text-[11px]"
              >
                <span className="font-semibold tabular-nums">{s.stepIndex + 1}.</span>
                <span>{s.label}</span>
              </li>
            ))}
          </ol>
        )}

        {/* Carried steps replay offer */}
        {showCarriedBanner && lastRecordedRecipe && (
          <div
            data-testid="carried-steps"
            className="flex items-center justify-between gap-2 px-3 py-1.5 rounded-lg bg-blue-50 dark:bg-blue-950/40 border border-blue-200 dark:border-blue-800 text-blue-800 dark:text-blue-200"
          >
            <span className="inline-flex items-center gap-1.5">
              <Play className="w-3.5 h-3.5" />
              检测到刚记录的 {lastRecordedRecipe.length} 个步骤，是否直接在当前工作表重放？
            </span>
            <div className="flex items-center gap-1.5">
              <button
                type="button"
                disabled={busy}
                onClick={() => void handleReplaySteps(lastRecordedRecipe)}
                className="px-2.5 py-0.5 rounded bg-blue-600 text-white font-medium hover:bg-blue-700"
              >
                在当前表重放
              </button>
              <button
                type="button"
                onClick={() => setCarriedDismissedFor(activeSheet.sheetId)}
                className="px-2 py-0.5 rounded border border-blue-300 dark:border-blue-700 hover:bg-blue-100 dark:hover:bg-blue-900/50"
              >
                忽略
              </button>
            </div>
          </div>
        )}
      </header>

      {/* Main split: left 6-tab tool panel + right live virtual preview */}
      <div className="flex-1 min-h-0 flex overflow-hidden">
        <aside className="w-[340px] shrink-0 h-full flex flex-col border-r border-slate-200 dark:border-slate-800 bg-white dark:bg-[#0e1524] overflow-hidden">
          {/* 6 compact tool tabs */}
          <div className="grid grid-cols-3 gap-1 p-2 border-b border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-[#111827] text-xs shrink-0">
            {(
              [
                { id: 'clean', label: '清洗', icon: Sparkles },
                { id: 'filter', label: '筛选', icon: Filter },
                { id: 'expr', label: '公式列', icon: Calculator },
                { id: 'mask', label: '脱敏', icon: Shield },
                { id: 'pivot', label: '透视表', icon: Table2 },
                { id: 'compare', label: '对比/关联', icon: GitCompare },
              ] as const
            ).map((t) => {
              const Icon = t.icon;
              const active = toolTab === t.id;
              return (
                <button
                  key={t.id}
                  type="button"
                  onClick={() => setToolTab(t.id)}
                  className={`flex items-center justify-center gap-1 py-1.5 px-1.5 rounded-md font-medium whitespace-nowrap transition-colors ${
                    active
                      ? 'bg-blue-600 text-white shadow-sm'
                      : 'text-slate-700 dark:text-slate-300 hover:bg-slate-200/70 dark:hover:bg-slate-800'
                  }`}
                >
                  <Icon className="w-3.5 h-3.5 shrink-0" />
                  <span>{t.label}</span>
                </button>
              );
            })}
          </div>

          {/* Tool tab content */}
          <div className="flex-1 overflow-y-auto p-3.5 space-y-4 text-xs">
            {/* TAB 1: CLEAN */}
            {toolTab === 'clean' && (
              <>
                <div className="space-y-2">
                  <div className="font-semibold text-slate-700 dark:text-slate-200">一键规整</div>
                  <div className="grid grid-cols-2 gap-1.5">
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() => void executeStep({ type: 'trim' })}
                      className="px-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 text-left font-medium"
                    >
                      修剪全部空格
                    </button>
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() => void executeStep({ type: 'removeEmptyRows' })}
                      className="px-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 text-left font-medium"
                    >
                      清除空白行
                    </button>
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() =>
                        void executeStep({
                          type: 'normalizeNumbers',
                          cols: workingSheet.headers,
                        })
                      }
                      className="px-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 text-left font-medium"
                    >
                      统一数值格式
                    </button>
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() =>
                        void executeStep({
                          type: 'normalizeDates',
                          cols: workingSheet.headers,
                        })
                      }
                      className="px-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 text-left font-medium"
                    >
                      统一 ISO 日期
                    </button>
                  </div>
                </div>

                {/* Dedupe */}
                <div className="pt-3 border-t border-slate-200 dark:border-slate-800 space-y-2">
                  <div className="font-semibold text-slate-700 dark:text-slate-200">
                    去重（按 Excel 语义保留首行）
                  </div>
                  <select
                    value={dedupeCol}
                    onChange={(e) => setDedupeCol(e.target.value)}
                    className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
                  >
                    <option value="__ALL__">全部列均相同</option>
                    {workingSheet.headers.map((h) => (
                      <option key={h} value={h}>
                        按列「{h}」去重
                      </option>
                    ))}
                  </select>
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() =>
                      void executeStep({
                        type: 'dedupe',
                        cols: dedupeCol === '__ALL__' ? undefined : [dedupeCol],
                      })
                    }
                    className="w-full py-1.5 rounded-md bg-blue-600 hover:bg-blue-700 text-white font-medium"
                  >
                    执行去重
                  </button>
                </div>

                {/* Replace text */}
                <div className="pt-3 border-t border-slate-200 dark:border-slate-800 space-y-2">
                  <div className="font-semibold text-slate-700 dark:text-slate-200">查找替换</div>
                  <select
                    value={replaceCol}
                    onChange={(e) => setReplaceCol(e.target.value)}
                    className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
                  >
                    {workingSheet.headers.map((h) => (
                      <option key={h} value={h}>
                        {h}
                      </option>
                    ))}
                  </select>
                  <div className="grid grid-cols-2 gap-1.5">
                    <input
                      type="text"
                      value={replaceFind}
                      onChange={(e) => setReplaceFind(e.target.value)}
                      placeholder="查找内容"
                      className="px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                    />
                    <input
                      type="text"
                      value={replaceWith}
                      onChange={(e) => setReplaceWith(e.target.value)}
                      placeholder="替换为"
                      className="px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                    />
                  </div>
                  <div className="flex items-center justify-between">
                    <label className="flex items-center gap-1.5 cursor-pointer">
                      <input
                        type="checkbox"
                        checked={replaceCase}
                        onChange={(e) => setReplaceCase(e.target.checked)}
                      />
                      <span>区分大小写</span>
                    </label>
                    <button
                      type="button"
                      disabled={busy || !replaceFind}
                      onClick={() =>
                        void executeStep({
                          type: 'replaceText',
                          col: replaceCol,
                          find: replaceFind,
                          replace: replaceWith,
                          caseSensitive: replaceCase,
                        })
                      }
                      className="px-3 py-1 rounded bg-slate-800 dark:bg-slate-700 text-white hover:bg-slate-700 disabled:opacity-40"
                    >
                      执行替换
                    </button>
                  </div>
                </div>

                {/* Split column */}
                <div className="pt-3 border-t border-slate-200 dark:border-slate-800 space-y-2">
                  <div className="font-semibold text-slate-700 dark:text-slate-200">
                    按分隔符拆分列
                  </div>
                  <div className="grid grid-cols-3 gap-1.5">
                    <select
                      value={splitCol}
                      onChange={(e) => setSplitCol(e.target.value)}
                      className="col-span-2 px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
                    >
                      {workingSheet.headers.map((h) => (
                        <option key={h} value={h}>
                          {h}
                        </option>
                      ))}
                    </select>
                    <input
                      type="text"
                      value={splitDelim}
                      onChange={(e) => setSplitDelim(e.target.value)}
                      placeholder="分隔符"
                      className="px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                    />
                  </div>
                  <input
                    type="text"
                    value={splitNewCols}
                    onChange={(e) => setSplitNewCols(e.target.value)}
                    placeholder="新列名（逗号分隔，2~32 列）"
                    className="w-full px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                  />
                  <button
                    type="button"
                    disabled={busy || !splitDelim}
                    onClick={() => {
                      const newCols = splitNewCols
                        .split(/[,，]/)
                        .map((s) => s.trim())
                        .filter(Boolean);
                      void executeStep({
                        type: 'splitColumn',
                        col: splitCol,
                        delimiter: splitDelim,
                        newCols,
                      });
                    }}
                    className="w-full py-1 rounded border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 font-medium"
                  >
                    拆分列
                  </button>
                </div>

                {/* Fill missing */}
                <div className="pt-3 border-t border-slate-200 dark:border-slate-800 space-y-2">
                  <div className="font-semibold text-slate-700 dark:text-slate-200">空值处理</div>
                  <select
                    value={fillCol}
                    onChange={(e) => setFillCol(e.target.value)}
                    className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
                  >
                    {workingSheet.headers.map((h) => (
                      <option key={h} value={h}>
                        {h}
                      </option>
                    ))}
                  </select>
                  <div className="flex items-center gap-1.5">
                    <select
                      value={fillStrategy}
                      onChange={(e) =>
                        setFillStrategy(e.target.value as 'drop_row' | 'default_value')
                      }
                      className="px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
                    >
                      <option value="default_value">填充默认值</option>
                      <option value="drop_row">删除空值行</option>
                    </select>
                    {fillStrategy === 'default_value' && (
                      <input
                        type="text"
                        value={fillDefault}
                        onChange={(e) => setFillDefault(e.target.value)}
                        className="flex-1 min-w-0 px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                      />
                    )}
                  </div>
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() =>
                      void executeStep({
                        type: 'fillMissing',
                        col: fillCol,
                        strategy: fillStrategy,
                        defaultValue: fillStrategy === 'default_value' ? fillDefault : undefined,
                      })
                    }
                    className="w-full py-1 rounded border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 font-medium"
                  >
                    应用空值处理
                  </button>
                </div>

                {/* Delete columns */}
                <div className="pt-3 border-t border-slate-200 dark:border-slate-800 space-y-2">
                  <button
                    type="button"
                    onClick={() => setShowDeleteCols((v) => !v)}
                    className="w-full flex items-center justify-between px-2.5 py-1.5 rounded-md border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800 font-medium"
                  >
                    <span>删除列（选择待移除列）</span>
                    <Trash2 className="w-3.5 h-3.5 text-rose-500" />
                  </button>
                  {showDeleteCols && (
                    <div className="p-2 rounded border border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-[#111827] space-y-2">
                      <div className="max-h-36 overflow-y-auto space-y-1">
                        {workingSheet.headers.map((h) => {
                          const checked = deleteSelectedCols.includes(h);
                          return (
                            <label key={h} className="flex items-center gap-2 cursor-pointer">
                              <input
                                type="checkbox"
                                checked={checked}
                                onChange={() =>
                                  setDeleteSelectedCols((prev) =>
                                    prev.includes(h) ? prev.filter((c) => c !== h) : [...prev, h],
                                  )
                                }
                              />
                              <span className="truncate">{h}</span>
                            </label>
                          );
                        })}
                      </div>
                      <button
                        type="button"
                        disabled={busy || deleteSelectedCols.length === 0}
                        onClick={() => {
                          const cols = [...deleteSelectedCols];
                          setDeleteSelectedCols([]);
                          void executeStep({ type: 'deleteColumns', cols });
                        }}
                        className="w-full py-1 rounded bg-rose-600 hover:bg-rose-700 text-white font-medium disabled:opacity-40"
                      >
                        删除所选 ({deleteSelectedCols.length})
                      </button>
                    </div>
                  )}
                </div>
              </>
            )}

            {/* TAB 2: COMPOSITE FILTER */}
            {toolTab === 'filter' && (
              <div className="space-y-3">
                <div className="flex items-center justify-between">
                  <span className="font-semibold text-slate-700 dark:text-slate-200">
                    组合逻辑
                  </span>
                  <div className="inline-flex rounded border border-slate-300 dark:border-slate-700 overflow-hidden">
                    {(['AND', 'OR'] as const).map((logic) => (
                      <button
                        key={logic}
                        type="button"
                        onClick={() => setFilterLogic(logic)}
                        className={`px-2.5 py-0.5 ${
                          filterLogic === logic
                            ? 'bg-blue-600 text-white'
                            : 'bg-white dark:bg-[#0b0f19] text-slate-600 dark:text-slate-300'
                        }`}
                      >
                        {logic === 'AND' ? '且 (AND)' : '或 (OR)'}
                      </button>
                    ))}
                  </div>
                </div>

                <div className="space-y-2">
                  {filterRules.map((rule, idx) => (
                    <div
                      key={idx}
                      className="p-2 rounded border border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-[#111827] space-y-1.5"
                    >
                      <div className="flex items-center gap-1">
                        <select
                          value={rule.col}
                          onChange={(e) =>
                            setFilterRules((prev) =>
                              prev.map((r, i) => (i === idx ? { ...r, col: e.target.value } : r)),
                            )
                          }
                          className="flex-1 min-w-0 px-1.5 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                        >
                          {workingSheet.headers.map((h) => (
                            <option key={h} value={h}>
                              {h}
                            </option>
                          ))}
                        </select>
                        <button
                          type="button"
                          onClick={() => setFilterRules((prev) => prev.filter((_, i) => i !== idx))}
                          aria-label="移除筛选条件"
                          className="p-1 text-slate-400 hover:text-rose-500"
                        >
                          <Trash2 className="w-3.5 h-3.5" />
                        </button>
                      </div>
                      <div className="flex items-center gap-1.5">
                        <select
                          value={rule.op}
                          onChange={(e) =>
                            setFilterRules((prev) =>
                              prev.map((r, i) =>
                                i === idx ? { ...r, op: e.target.value as FilterOperator } : r,
                              ),
                            )
                          }
                          className="px-1.5 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                        >
                          {FILTER_OPS.map((o) => (
                            <option key={o.value} value={o.value}>
                              {o.label}
                            </option>
                          ))}
                        </select>
                        {rule.op !== 'is_empty' && rule.op !== 'not_empty' && (
                          <input
                            type="text"
                            value={rule.value}
                            onChange={(e) =>
                              setFilterRules((prev) =>
                                prev.map((r, i) =>
                                  i === idx ? { ...r, value: e.target.value } : r,
                                ),
                              )
                            }
                            placeholder="比较值"
                            className="flex-1 min-w-0 px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                          />
                        )}
                      </div>
                    </div>
                  ))}
                </div>

                <div className="flex items-center gap-2">
                  <button
                    type="button"
                    disabled={filterRules.length >= 20}
                    onClick={() =>
                      setFilterRules((prev) => [
                        ...prev,
                        { col: workingSheet.headers[0] ?? '', op: 'contains', value: '' },
                      ])
                    }
                    className="flex-1 py-1.5 rounded border border-slate-300 dark:border-slate-700 hover:bg-slate-100 dark:hover:bg-slate-800"
                  >
                    + 添加筛选条件
                  </button>
                  <button
                    type="button"
                    onClick={() => setFilterRules([])}
                    className="px-3 py-1.5 rounded border border-slate-300 dark:border-slate-700 text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-slate-800"
                  >
                    清空条件
                  </button>
                </div>

                <button
                  type="button"
                  disabled={busy || filterRules.length === 0}
                  onClick={() =>
                    void executeStep({
                      type: 'filter',
                      logic: filterLogic,
                      conditions: filterRules.map((r) => ({
                        col: r.col,
                        op: r.op,
                        value:
                          r.op === 'is_empty' || r.op === 'not_empty' ? undefined : r.value,
                      })),
                    })
                  }
                  className="w-full py-1.5 rounded-md bg-blue-600 hover:bg-blue-700 text-white font-medium disabled:opacity-40"
                >
                  执行筛选
                </button>
              </div>
            )}

            {/* TAB 3: AST COMPUTED EXPRESSION */}
            {toolTab === 'expr' && (
              <div className="space-y-3">
                <div>
                  <label className="block text-slate-600 dark:text-slate-300 mb-1">新列名</label>
                  <input
                    type="text"
                    value={exprNewCol}
                    onChange={(e) => setExprNewCol(e.target.value)}
                    placeholder="如：毛利率 / 客户分级"
                    className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                  />
                </div>

                <div>
                  <div className="text-[11px] text-slate-500 dark:text-slate-400 mb-1">
                    点击插入列引用（支持 27 个白名单函数）
                  </div>
                  <div className="flex flex-wrap gap-1 max-h-24 overflow-y-auto">
                    {workingSheet.headers.map((h) => (
                      <button
                        key={h}
                        type="button"
                        onClick={() => setExprText((prev) => `${prev}[${h.replace(/\]/g, ']]')}]`)}
                        className="px-1.5 py-0.5 rounded bg-slate-100 dark:bg-slate-800 hover:bg-blue-100 dark:hover:bg-blue-900/50 text-[11px] font-mono"
                      >
                        [{h}]
                      </button>
                    ))}
                  </div>
                </div>

                <div>
                  <label className="block text-slate-600 dark:text-slate-300 mb-1">表达式</label>
                  <textarea
                    rows={4}
                    value={exprText}
                    onChange={(e) => setExprText(e.target.value)}
                    placeholder='例如：ROUND([金额] * 1.13, 2) 或 IF([金额] >= 1000, "大额", "常规")'
                    className="w-full px-2.5 py-2 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19] font-mono text-xs focus:outline-none focus:ring-1 focus:ring-blue-500"
                  />
                </div>

                {/* Live 5-row AST validation preview */}
                {exprPreview && (
                  <div
                    className={`p-2.5 rounded-lg border text-[11px] ${
                      exprPreview.ok
                        ? 'border-emerald-200 dark:border-emerald-800/80 bg-emerald-50/70 dark:bg-emerald-950/30'
                        : 'border-rose-200 dark:border-rose-800/80 bg-rose-50/70 dark:bg-rose-950/30 text-rose-700 dark:text-rose-300'
                    }`}
                  >
                    {exprPreview.ok && exprPreview.samples ? (
                      <>
                        <div className="font-semibold text-emerald-700 dark:text-emerald-300 mb-1">
                          前 {exprPreview.samples.length} 行实时预览：
                        </div>
                        <ul className="space-y-0.5 font-mono text-slate-800 dark:text-slate-200">
                          {exprPreview.samples.map((s, idx) => (
                            <li key={idx}>
                              #{idx + 1}: {s === '' ? '(空)' : s}
                            </li>
                          ))}
                        </ul>
                      </>
                    ) : (
                      <div>{exprPreview.error?.message ?? '表达式语法校验失败'}</div>
                    )}
                  </div>
                )}

                <button
                  type="button"
                  disabled={busy || !exprNewCol.trim() || !exprText.trim() || exprPreview?.ok === false}
                  onClick={() =>
                    void executeStep({
                      type: 'computeExpr',
                      newCol: exprNewCol.trim(),
                      expr: exprText.trim(),
                    })
                  }
                  className="w-full py-1.5 rounded-md bg-blue-600 hover:bg-blue-700 text-white font-medium disabled:opacity-40"
                >
                  生成计算列
                </button>
              </div>
            )}

            {/* TAB 4: PII MASKING */}
            {toolTab === 'mask' && (
              <div className="space-y-3">
                <div>
                  <label className="block text-slate-600 dark:text-slate-300 mb-1">目标脱敏列</label>
                  <select
                    value={maskCol}
                    onChange={(e) => setMaskCol(e.target.value)}
                    className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
                  >
                    {workingSheet.headers.map((h) => (
                      <option key={h} value={h}>
                        {h}
                      </option>
                    ))}
                  </select>
                </div>

                <div>
                  <label className="block text-slate-600 dark:text-slate-300 mb-1">脱敏策略</label>
                  <select
                    value={maskStrategy}
                    onChange={(e) => setMaskStrategy(e.target.value as MaskStrategy)}
                    className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
                  >
                    <option value="phone">手机号（138****8888）</option>
                    <option value="id_card">身份证号（保留前 3 后 4 位）</option>
                    <option value="name">姓名（保留首字 + **）</option>
                    <option value="email">电子邮箱（保留首字母与域名）</option>
                    <option value="all">全部隐藏（******）</option>
                  </select>
                </div>

                <button
                  type="button"
                  disabled={busy || !maskCol}
                  onClick={() =>
                    void executeStep({
                      type: 'mask',
                      col: maskCol,
                      strategy: maskStrategy,
                    })
                  }
                  className="w-full py-1.5 rounded-md bg-blue-600 hover:bg-blue-700 text-white font-medium disabled:opacity-40"
                >
                  执行合规脱敏
                </button>
              </div>
            )}

            {/* TAB 5: MULTI-METRIC PIVOT TABLE */}
            {toolTab === 'pivot' && (
              <div data-testid="pivot-panel" className="space-y-3">
                <div>
                  <label className="block text-slate-600 dark:text-slate-300 mb-1">
                    主行维度（必填）
                  </label>
                  <select
                    value={pivotRow1}
                    onChange={(e) => setPivotRow1(e.target.value)}
                    className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
                  >
                    {pivotSourceHeaders.map((h) => (
                      <option key={h} value={h}>
                        {h}
                      </option>
                    ))}
                  </select>
                </div>

                <div>
                  <label className="block text-slate-600 dark:text-slate-300 mb-1">
                    二级行维度（可选）
                  </label>
                  <select
                    value={pivotRow2}
                    onChange={(e) => setPivotRow2(e.target.value)}
                    className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
                  >
                    <option value="">（无二级行维度）</option>
                    {pivotSourceHeaders
                      .filter((h) => h !== pivotRow1)
                      .map((h) => (
                        <option key={h} value={h}>
                          {h}
                        </option>
                      ))}
                  </select>
                </div>

                <div>
                  <label className="block text-slate-600 dark:text-slate-300 mb-1">
                    列交叉维度（可选，最多 200 唯一值）
                  </label>
                  <select
                    value={pivotColDim}
                    onChange={(e) => setPivotColDim(e.target.value)}
                    className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
                  >
                    <option value="">（无列交叉）</option>
                    {pivotSourceHeaders.map((h) => (
                      <option key={h} value={h}>
                        {h}
                      </option>
                    ))}
                  </select>
                </div>

                {/* Metrics (1..8) */}
                <div className="space-y-2 pt-2 border-t border-slate-200 dark:border-slate-800">
                  <div className="flex items-center justify-between">
                    <span className="font-semibold text-slate-700 dark:text-slate-200">
                      度量值（{pivotMetrics.length} / 8）
                    </span>
                    {pivotMetrics.length < 8 && (
                      <button
                        type="button"
                        onClick={() =>
                          setPivotMetrics((prev) => [
                            ...prev,
                            {
                              id: `m${Date.now()}`,
                              valueField: pivotSourceHeaders[0] ?? '',
                              aggType: 'sum',
                              valueMode: 'raw',
                            },
                          ])
                        }
                        className="text-blue-600 dark:text-blue-400 hover:underline"
                      >
                        + 添加度量
                      </button>
                    )}
                  </div>
                  {pivotMetrics.map((m, idx) => (
                    <div
                      key={m.id}
                      className="p-2 rounded border border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-[#111827] space-y-1.5"
                    >
                      <div className="flex items-center gap-1">
                        <select
                          aria-label={`度量列 ${idx + 1}`}
                          value={m.valueField}
                          onChange={(e) =>
                            setPivotMetrics((prev) =>
                              prev.map((x, i) =>
                                i === idx ? { ...x, valueField: e.target.value } : x,
                              ),
                            )
                          }
                          className="flex-1 min-w-0 px-1.5 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                        >
                          {pivotSourceHeaders.map((h) => (
                            <option key={h} value={h}>
                              {h}
                            </option>
                          ))}
                        </select>
                        {pivotMetrics.length > 1 && (
                          <button
                            type="button"
                            onClick={() =>
                              setPivotMetrics((prev) => prev.filter((_, i) => i !== idx))
                            }
                            className="p-1 text-slate-400 hover:text-rose-500"
                          >
                            <Trash2 className="w-3.5 h-3.5" />
                          </button>
                        )}
                      </div>
                      <div className="grid grid-cols-2 gap-1.5">
                        <select
                          aria-label={`聚合方式 ${idx + 1}`}
                          value={m.aggType}
                          onChange={(e) =>
                            setPivotMetrics((prev) =>
                              prev.map((x, i) =>
                                i === idx
                                  ? { ...x, aggType: e.target.value as PivotMetric['aggType'] }
                                  : x,
                              ),
                            )
                          }
                          className="px-1.5 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                        >
                          <option value="sum">求和 (SUM)</option>
                          <option value="avg">平均值 (AVG)</option>
                          <option value="count">计数 (COUNT)</option>
                          <option value="distinct">去重计数</option>
                          <option value="max">最大值 (MAX)</option>
                          <option value="min">最小值 (MIN)</option>
                        </select>
                        <select
                          aria-label={`值显示方式 ${idx + 1}`}
                          value={m.valueMode}
                          onChange={(e) =>
                            setPivotMetrics((prev) =>
                              prev.map((x, i) =>
                                i === idx
                                  ? {
                                      ...x,
                                      valueMode: e.target.value as PivotMetric['valueMode'],
                                    }
                                  : x,
                              ),
                            )
                          }
                          className="px-1.5 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                        >
                          <option value="raw">原始数值</option>
                          <option value="percent_total">占总计百分比</option>
                          <option value="percent_row">占行汇总百分比</option>
                          <option value="percent_col">占列汇总百分比</option>
                        </select>
                      </div>
                    </div>
                  ))}
                </div>

                {/* Searchable slicer */}
                <div className="space-y-1.5 pt-2 border-t border-slate-200 dark:border-slate-800">
                  <div className="font-medium text-slate-600 dark:text-slate-300">
                    前置切片器（可选）
                  </div>
                  <select
                    value={slicerCol}
                    onChange={(e) => {
                      setSlicerCol(e.target.value);
                      setSlicerSearch('');
                    }}
                    className="w-full px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
                  >
                    <option value="">（不添加切片器）</option>
                    {pivotSourceHeaders.map((h) => (
                      <option key={h} value={h}>
                        按列「{h}」切片
                      </option>
                    ))}
                  </select>
                  {slicerCol && (
                    <div className="space-y-1">
                      <input
                        type="text"
                        value={slicerSearch}
                        onChange={(e) => setSlicerSearch(e.target.value)}
                        placeholder="搜索切片取值…"
                        className="w-full px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19]"
                      />
                      <div className="max-h-28 overflow-y-auto rounded border border-slate-200 dark:border-slate-800 p-1 space-y-0.5 bg-slate-50 dark:bg-[#0b0f19]">
                        {slicerCandidates.map((val) => {
                          const existing = pivotPreFilters.find((pf) => pf.col === slicerCol);
                          const checked = existing?.selectedValues.includes(val) ?? false;
                          return (
                            <button
                              key={val}
                              type="button"
                              onClick={() => {
                                setPivotPreFilters((prev) => {
                                  const cur = prev.find((p) => p.col === slicerCol);
                                  const set = new Set(cur?.selectedValues ?? []);
                                  if (set.has(val)) set.delete(val);
                                  else set.add(val);
                                  const rest = prev.filter((p) => p.col !== slicerCol);
                                  return set.size > 0
                                    ? [...rest, { col: slicerCol, selectedValues: Array.from(set) }]
                                    : rest;
                                });
                              }}
                              className="w-full flex items-center gap-1.5 px-1.5 py-0.5 rounded hover:bg-slate-200/70 dark:hover:bg-slate-800 text-left"
                            >
                              <span
                                className={`w-3 h-3 rounded border flex items-center justify-center ${
                                  checked
                                    ? 'bg-blue-600 border-blue-600 text-white'
                                    : 'border-slate-400'
                                }`}
                              >
                                {checked && <Check className="w-2.5 h-2.5" />}
                              </span>
                              <span className="truncate">{val || '(空白)'}</span>
                            </button>
                          );
                        })}
                      </div>
                    </div>
                  )}
                </div>

                {/* Totals & sort */}
                <div className="space-y-1.5 pt-2 border-t border-slate-200 dark:border-slate-800">
                  <select
                    value={pivotSortKind}
                    onChange={(e) => setPivotSortKind(e.target.value as PivotSortBy['kind'])}
                    className="w-full px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
                  >
                    <option value="default">排序：默认顺序</option>
                    <option value="row_asc">按行维度升序</option>
                    <option value="row_desc">按行维度降序</option>
                    <option value="metric_desc">按主度量降序</option>
                    <option value="metric_asc">按主度量升序</option>
                  </select>
                  <div className="flex items-center gap-4">
                    <label className="flex items-center gap-1.5 cursor-pointer">
                      <input
                        type="checkbox"
                        checked={pivotShowRowTotals}
                        onChange={(e) => setPivotShowRowTotals(e.target.checked)}
                      />
                      <span>显示行总计</span>
                    </label>
                    <label className="flex items-center gap-1.5 cursor-pointer">
                      <input
                        type="checkbox"
                        checked={pivotShowColTotals}
                        onChange={(e) => setPivotShowColTotals(e.target.checked)}
                      />
                      <span>显示列总计</span>
                    </label>
                  </div>
                </div>

                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void handleRunPivot()}
                  className="w-full py-2 rounded-md bg-blue-600 hover:bg-blue-700 text-white font-medium"
                >
                  生成并预览透视表
                </button>

                {lastStepIsPivot && (
                  <>
                    <div
                      data-testid="double-click-hint"
                      className="text-[11px] text-slate-500 dark:text-slate-400 text-center"
                    >
                      双击任意透视数值格或总计格可下钻查看源明细
                    </div>
                    <button
                      type="button"
                      disabled={busy}
                      onClick={() =>
                        void handleSaveAsNewSheet(`透视表_${activeSheet.name}`, true)
                      }
                      className="w-full inline-flex items-center justify-center gap-1.5 py-1.5 rounded-md border border-blue-500 text-blue-600 dark:text-blue-400 hover:bg-blue-50 dark:hover:bg-blue-950/40 font-medium"
                    >
                      <BarChart3 className="w-3.5 h-3.5" />
                      以透视表绘制图表
                    </button>
                  </>
                )}
              </div>
            )}

            {/* TAB 6: COMPARE / JOIN / UNION */}
            {toolTab === 'compare' && (
              <div className="space-y-3">
                <div className="grid grid-cols-3 gap-1 p-1 rounded-lg bg-slate-100 dark:bg-slate-800">
                  {(
                    [
                      { id: 'compare', label: '基准对比' },
                      { id: 'join', label: '多表关联' },
                      { id: 'union', label: '纵向合并' },
                    ] as const
                  ).map((m) => (
                    <button
                      key={m.id}
                      type="button"
                      data-testid={m.id === 'compare' ? 'merge-mode-compare' : `merge-mode-${m.id}`}
                      onClick={() => setCombineMode(m.id)}
                      className={`py-1 rounded text-[11px] font-medium ${
                        combineMode === m.id
                          ? 'bg-white dark:bg-[#0e1524] text-blue-600 dark:text-blue-400 shadow-sm'
                          : 'text-slate-600 dark:text-slate-400'
                      }`}
                    >
                      {m.label}
                    </button>
                  ))}
                </div>

                {combineMode !== 'union' ? (
                  <>
                    <div>
                      <label className="block text-slate-600 dark:text-slate-300 mb-1">
                        {combineMode === 'compare' ? '对比表（目标表）' : '关联右表'}
                      </label>
                      <select
                        value={targetSheetId}
                        onChange={(e) => {
                          const nextId = e.target.value;
                          setTargetSheetId(nextId);
                          const sh = allSheets.find((s) => s.sheet.sheetId === nextId)?.sheet;
                          if (sh) setRightKeyCol(sh.headers[0] ?? '');
                        }}
                        className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
                      >
                        {allSheets.map((item) => (
                          <option key={item.sheet.sheetId} value={item.sheet.sheetId}>
                            {item.fileName} / {item.sheet.name}
                          </option>
                        ))}
                      </select>
                    </div>

                    <div className="grid grid-cols-2 gap-2">
                      <div>
                        <label className="block text-slate-600 dark:text-slate-300 mb-1">
                          左表主键列
                        </label>
                        <select
                          value={leftKeyCol}
                          onChange={(e) => setLeftKeyCol(e.target.value)}
                          className="w-full px-1.5 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
                        >
                          {activeSheet.headers.map((h) => (
                            <option key={h} value={h}>
                              {h}
                            </option>
                          ))}
                        </select>
                      </div>
                      <div>
                        <label className="block text-slate-600 dark:text-slate-300 mb-1">
                          右表主键列
                        </label>
                        <select
                          value={rightKeyCol}
                          onChange={(e) => setRightKeyCol(e.target.value)}
                          className="w-full px-1.5 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
                        >
                          {(targetSheetObj?.headers ?? []).map((h) => (
                            <option key={h} value={h}>
                              {h}
                            </option>
                          ))}
                        </select>
                      </div>
                    </div>

                    {combineMode === 'compare' ? (
                      <div className="space-y-1.5">
                        <label className="flex items-center gap-2 cursor-pointer">
                          <input
                            type="checkbox"
                            checked={compareIgnoreTrim}
                            onChange={(e) => setCompareIgnoreTrim(e.target.checked)}
                          />
                          <span>忽略键与值的首尾空白</span>
                        </label>
                        <label className="flex items-center gap-2 cursor-pointer">
                          <input
                            type="checkbox"
                            checked={compareIgnoreCase}
                            onChange={(e) => setCompareIgnoreCase(e.target.checked)}
                          />
                          <span>忽略英文大小写</span>
                        </label>
                      </div>
                    ) : (
                      <div className="space-y-2">
                        <div>
                          <label className="block text-slate-600 dark:text-slate-300 mb-1">
                            JOIN 类型
                          </label>
                          <select
                            value={joinType}
                            onChange={(e) =>
                              setJoinType(e.target.value as 'inner' | 'left' | 'right' | 'full')
                            }
                            className="w-full px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
                          >
                            <option value="left">LEFT JOIN（保留左表全部行）</option>
                            <option value="inner">INNER JOIN（仅保留双表命中）</option>
                            <option value="right">RIGHT JOIN（保留右表全部行）</option>
                            <option value="full">FULL OUTER JOIN（双表全保留）</option>
                          </select>
                        </div>
                        <div>
                          <label className="block text-slate-600 dark:text-slate-300 mb-1">
                            右表多行匹配模式
                          </label>
                          <select
                            value={joinDupMode}
                            onChange={(e) =>
                              setJoinDupMode(e.target.value as 'first_match' | 'all_matches')
                            }
                            className="w-full px-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827]"
                          >
                            <option value="first_match">首条匹配（类 Excel VLOOKUP）</option>
                            <option value="all_matches">全部展开（上限 500 万行保护）</option>
                          </select>
                        </div>
                      </div>
                    )}
                  </>
                ) : (
                  <div className="space-y-2">
                    <div className="font-medium text-slate-600 dark:text-slate-300">
                      选择要纵向合并的工作表（已选 {unionSheetIds.length} 张）
                    </div>
                    <div className="max-h-44 overflow-y-auto space-y-1 p-2 rounded border border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-[#111827]">
                      {allSheets.map((item) => {
                        const checked = unionSheetIds.includes(item.sheet.sheetId);
                        return (
                          <label
                            key={item.sheet.sheetId}
                            className="flex items-center gap-2 cursor-pointer"
                          >
                            <input
                              type="checkbox"
                              checked={checked}
                              onChange={() =>
                                setUnionSheetIds((prev) =>
                                  prev.includes(item.sheet.sheetId)
                                    ? prev.filter((id) => id !== item.sheet.sheetId)
                                    : [...prev, item.sheet.sheetId],
                                )
                              }
                            />
                            <span className="truncate">
                              {item.fileName} / {item.sheet.name}
                            </span>
                          </label>
                        );
                      })}
                    </div>
                    <label className="flex items-center gap-2 cursor-pointer">
                      <input
                        type="checkbox"
                        checked={unionIncludeSource}
                        onChange={(e) => setUnionIncludeSource(e.target.checked)}
                      />
                      <span>追加「数据来源表」标识列</span>
                    </label>
                  </div>
                )}

                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void handleRunCompareOrJoin()}
                  className="w-full py-2 rounded-md bg-blue-600 hover:bg-blue-700 text-white font-medium"
                >
                  {combineMode === 'compare'
                    ? '执行基准/对比分析'
                    : combineMode === 'join'
                      ? '执行多表关联'
                      : '执行纵向合并'}
                </button>

                {tempResult && (
                  <div className="p-2.5 rounded-lg border border-blue-200 dark:border-blue-800 bg-blue-50/70 dark:bg-blue-950/40 space-y-1.5 text-[11px]">
                    <div className="font-semibold text-blue-800 dark:text-blue-200 flex items-center justify-between">
                      <span>{tempResult.title}</span>
                      <button
                        type="button"
                        onClick={() => {
                          void closeTempSheet(tempResult.sheet.sheetId).catch(() => {});
                          setTempResult(null);
                        }}
                        className="text-slate-500 hover:underline font-normal"
                      >
                        退出预览
                      </button>
                    </div>
                    <div
                      data-testid="compare-summary"
                      className="tabular-nums text-slate-700 dark:text-slate-300 space-y-0.5"
                    >
                      <div>结果行数：{tempResult.summary.resultRows.toLocaleString('zh-CN')}</div>
                      {tempResult.summary.modified !== undefined && (
                        <div>
                          修改 <strong data-count="changed">{tempResult.summary.modified}</strong> ·
                          新增 <strong data-count="added">{tempResult.summary.added}</strong> ·
                          删除 <strong data-count="removed">{tempResult.summary.removed}</strong> ·
                          未变 <strong data-count="unchanged">{tempResult.summary.unchanged}</strong>
                        </div>
                      )}
                      {(tempResult.summary.dupBaselineKeys ?? 0) +
                        (tempResult.summary.dupTargetKeys ?? 0) >
                        0 && (
                        <div className="text-amber-700 dark:text-amber-300">
                          重复键：基准 {tempResult.summary.dupBaselineKeys} / 对比{' '}
                          {tempResult.summary.dupTargetKeys}
                        </div>
                      )}
                    </div>
                  </div>
                )}
              </div>
            )}
          </div>
        </aside>

        {/* Right live preview grid */}
        <div className="flex-1 min-w-0 h-full relative">
          {busy && (
            <div className="absolute top-3 right-4 z-30 inline-flex items-center gap-1.5 px-3 py-1 rounded-full bg-white/95 dark:bg-[#111827]/95 border border-slate-300 dark:border-slate-700 shadow text-xs">
              <Loader2 className="w-3.5 h-3.5 animate-spin text-blue-600" />
              <span>正在向量化计算…</span>
            </div>
          )}

          <VirtualDataGrid
            ref={gridRef}
            sheet={previewSheet}
            valueMode={valueMode}
            useWorkingSteps={!tempResult && steps.length > 0}
            onCellDoubleClick={
              !tempResult && lastStepIsPivot
                ? (row, colIdx) => void handlePivotDoubleClick(row, colIdx)
                : undefined
            }
          />
        </div>
      </div>

      <ConfirmDialog
        open={overwriteConfirmOpen}
        testId="confirm-overwrite"
        title="覆盖当前工作表？"
        description={`将把当前 ${steps.length} 个加工步骤的计算结果写入「${activeSheet.name}」并清空该表的手工编辑记录（原磁盘源文件不会被修改）。确定覆盖吗？`}
        confirmLabel="确认覆盖"
        danger
        onConfirm={() => void handleCommitOverwrite()}
        onCancel={() => setOverwriteConfirmOpen(false)}
      />

      <PivotDrillModal
        open={drillModal.open}
        label={drillModal.label}
        resultSheet={drillModal.resultSheet}
        onClose={() => setDrillModal({ open: false, label: '', resultSheet: null })}
      />
    </div>
  );
};

export default ProcessView;
