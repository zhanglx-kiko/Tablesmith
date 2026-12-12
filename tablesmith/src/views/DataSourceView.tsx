import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Activity,
  ChevronDown,
  ChevronUp,
  ClipboardPaste,
  Download,
  FileSpreadsheet,
  History,
  Info,
  Lock,
  LockOpen,
  Redo2,
  Search,
  Undo2,
  Upload,
} from 'lucide-react';
import {
  applyCellEdit,
  clearAllCellEdits,
  listCellEdits,
  redoCellEdit,
  restoreCellOriginal,
  runHealthCheck,
  searchSheet,
  undoCellEdit,
  unpackAppError,
} from '../ipc/client';
import { createTaskId } from '../ipc/progress';
import { useCancelableTask } from '../hooks/useCancelableTask';
import { useFileImport } from '../hooks/useFileImport';
import { useGlobalShortcuts } from '../hooks/useGlobalShortcuts';
import {
  selectActiveDataset,
  selectActiveSheet,
  useDataStore,
} from '../store/useDataStore';
import type {
  CellEditRecord,
  HealthReport,
  RangeStats,
  SearchHit,
} from '../types';
import CellEditAuditDrawer from '../components/drawers/CellEditAuditDrawer';
import HealthCheckDrawer from '../components/drawers/HealthCheckDrawer';
import FloatingSearchBar from '../components/grid/FloatingSearchBar';
import FormulaBar from '../components/grid/FormulaBar';
import VirtualDataGrid, {
  type ActiveCellInfo,
  type VirtualDataGridHandle,
} from '../components/grid/VirtualDataGrid';
import BottomStatusBar from '../components/layout/BottomStatusBar';
import TopContextBar from '../components/layout/TopContextBar';
import ExportModal from '../components/modals/ExportModal';

const DataSourceView: React.FC = () => {
  const activeDataset = useDataStore(selectActiveDataset);
  const activeSheet = useDataStore(selectActiveSheet);
  const valueMode = useDataStore((s) => s.valueMode);
  const updateSheetMeta = useDataStore((s) => s.updateSheetMeta);
  const setActiveProgress = useDataStore((s) => s.setActiveProgress);
  const pushToast = useDataStore((s) => s.pushToast);

  const { pickAndImportFiles, importFromClipboard } = useFileImport();
  const healthTask = useCancelableTask();
  const searchTask = useCancelableTask();

  const gridRef = useRef<VirtualDataGridHandle | null>(null);

  const [totalRows, setTotalRows] = useState(0);
  const [filteredRows, setFilteredRows] = useState(0);
  const [activeCell, setActiveCell] = useState<ActiveCellInfo | null>(null);
  const [selectionStats, setSelectionStats] = useState<RangeStats | null>(null);
  const [statsTruncated, setStatsTruncated] = useState(false);
  const [notesExpanded, setNotesExpanded] = useState(false);

  // Search bar state
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState('');
  const [searchColIdx, setSearchColIdx] = useState<number | undefined>(undefined);
  const [searchCase, setSearchCase] = useState(false);
  const [searchExact, setSearchExact] = useState(false);
  const [searchMatchRaw, setSearchMatchRaw] = useState(false);
  const [searchHits, setSearchHits] = useState<SearchHit[]>([]);
  const [searchTotal, setSearchTotal] = useState(0);
  const [currentHitIdx, setCurrentHitIdx] = useState(0);
  const [searching, setSearching] = useState(false);

  // Located cell outline
  const [locatedCell, setLocatedCell] = useState<{ rowId: number; colIdx: number } | null>(null);

  // Health check drawer
  const [healthOpen, setHealthOpen] = useState(false);
  const [healthLoading, setHealthLoading] = useState(false);
  const [healthReport, setHealthReport] = useState<HealthReport | null>(null);

  // Controlled edit mode & audit drawer
  const [editMode, setEditMode] = useState(false);
  const [editDrawerOpen, setEditDrawerOpen] = useState(false);
  const [editRecords, setEditRecords] = useState<CellEditRecord[]>([]);

  // Quick export modal
  const [exportOpen, setExportOpen] = useState(false);

  // Collapse import-notes strip whenever switching datasets
  useEffect(() => {
    setNotesExpanded(false);
  }, [activeDataset?.datasetId]);

  // Reset per-sheet state when activeSheet changes
  useEffect(() => {
    setTotalRows(activeSheet?.rowCount ?? 0);
    setFilteredRows(activeSheet?.rowCount ?? 0);
    setActiveCell(null);
    setSelectionStats(null);
    setLocatedCell(null);
    setSearchHits([]);
    setSearchTotal(0);
    setCurrentHitIdx(0);
    setHealthReport(null);
    setEditMode(false);
    setEditRecords([]);
  }, [activeSheet?.sheetId, activeSheet?.rowCount]);

  // Debounced backend search
  useEffect(() => {
    if (!searchOpen || !activeSheet || !searchQuery.trim()) {
      setSearchHits((prev) => (prev.length === 0 ? prev : []));
      setSearchTotal(0);
      setCurrentHitIdx(0);
      return;
    }

    const timer = window.setTimeout(() => {
      const taskId = searchTask.beginTask('search');
      const qs = gridRef.current?.getQueryState() ?? { sortModel: [], filterModel: [] };
      setSearching(true);
      void searchSheet({
        sheetId: activeSheet.sheetId,
        query: searchQuery,
        colIdx: searchColIdx,
        caseSensitive: searchCase,
        exact: searchExact,
        sortModel: qs.sortModel,
        filterModel: qs.filterModel,
        filterValueMode: valueMode,
        searchValueMode: searchMatchRaw ? 'raw' : valueMode,
        limit: 10000,
        taskId,
      })
        .then((res) => {
          if (!searchTask.isCurrent(taskId)) return;
          setSearchHits(res.hits);
          setSearchTotal(res.totalMatches);
          setCurrentHitIdx(0);
          const first = res.hits[0];
          if (first) {
            setLocatedCell({ rowId: first.rowId, colIdx: first.colIdx });
            gridRef.current?.scrollToCell(first.rowIndex, first.colIdx);
          }
        })
        .catch(() => {
          // cancelled
        })
        .finally(() => {
          if (searchTask.isCurrent(taskId)) {
            setSearching(false);
            searchTask.clearIfCurrent(taskId);
          }
        });
    }, 180);

    return () => window.clearTimeout(timer);
  }, [
    searchOpen,
    activeSheet,
    searchQuery,
    searchColIdx,
    searchCase,
    searchExact,
    searchMatchRaw,
    valueMode,
    searchTask,
  ]);

  const jumpToHit = useCallback(
    (nextIdx: number) => {
      if (searchHits.length === 0) return;
      const wrapped = ((nextIdx % searchHits.length) + searchHits.length) % searchHits.length;
      setCurrentHitIdx(wrapped);
      const hit = searchHits[wrapped];
      if (hit) {
        setLocatedCell({ rowId: hit.rowId, colIdx: hit.colIdx });
        gridRef.current?.scrollToCell(hit.rowIndex, hit.colIdx);
      }
    },
    [searchHits],
  );

  const loadEditRecords = useCallback(async (sheetId: string) => {
    try {
      const list = await listCellEdits(sheetId);
      setEditRecords(list);
    } catch {
      setEditRecords([]);
    }
  }, []);

  const triggerHealthCheck = useCallback(async () => {
    if (!activeSheet) return;
    setHealthOpen(true);
    setEditDrawerOpen(false);
    setHealthLoading(true);
    const taskId = healthTask.beginTask('health');
    try {
      const report = await runHealthCheck(activeSheet.sheetId, taskId, (p) =>
        setActiveProgress(p),
      );
      if (healthTask.isCurrent(taskId)) {
        setHealthReport(report);
      }
    } catch (err: unknown) {
      const appErr = unpackAppError(err);
      if (appErr.code !== 'CANCELLED') {
        pushToast({
          type: 'error',
          message: `数据体检失败：${appErr.message}`,
          persistent: true,
        });
      }
    } finally {
      if (healthTask.isCurrent(taskId)) {
        setHealthLoading(false);
        setActiveProgress(null);
        healthTask.clearIfCurrent(taskId);
      }
    }
  }, [activeSheet, healthTask, pushToast, setActiveProgress]);

  const handleCommitCellEdit = useCallback(
    async (rowId: number, colIdx: number, newValue: string) => {
      if (!activeSheet) return;
      try {
        const res = await applyCellEdit(
          activeSheet.sheetId,
          rowId,
          colIdx,
          newValue,
          createTaskId('edit'),
          (p) => setActiveProgress(p),
        );
        updateSheetMeta(activeSheet.sheetId, (prev) => ({
          ...prev,
          editCount: res.editCount,
          stepCount: res.stepCount,
        }));
        if (res.stepReplayWarning) {
          pushToast({ type: 'warning', message: res.stepReplayWarning, persistent: true });
        }
        gridRef.current?.refreshCache();
        if (editDrawerOpen) {
          void loadEditRecords(activeSheet.sheetId);
        }
      } catch (err: unknown) {
        pushToast({
          type: 'error',
          message: `保存单元格修改失败：${unpackAppError(err).message}`,
          persistent: true,
        });
        gridRef.current?.refreshCache();
      } finally {
        setActiveProgress(null);
      }
    },
    [activeSheet, editDrawerOpen, loadEditRecords, pushToast, setActiveProgress, updateSheetMeta],
  );

  const handleUndoEdit = useCallback(async () => {
    if (!activeSheet || !editMode) return;
    try {
      const res = await undoCellEdit(activeSheet.sheetId, createTaskId('undo'), (p) =>
        setActiveProgress(p),
      );
      updateSheetMeta(activeSheet.sheetId, (prev) => ({
        ...prev,
        editCount: res.editCount,
        stepCount: res.stepCount,
      }));
      if (res.stepReplayWarning) {
        pushToast({ type: 'warning', message: res.stepReplayWarning, persistent: true });
      }
      gridRef.current?.refreshCache();
      if (editDrawerOpen) void loadEditRecords(activeSheet.sheetId);
    } catch (err: unknown) {
      pushToast({ type: 'error', message: unpackAppError(err).message, persistent: true });
    } finally {
      setActiveProgress(null);
    }
  }, [activeSheet, editDrawerOpen, editMode, loadEditRecords, pushToast, setActiveProgress, updateSheetMeta]);

  const handleRedoEdit = useCallback(async () => {
    if (!activeSheet || !editMode) return;
    try {
      const res = await redoCellEdit(activeSheet.sheetId, createTaskId('redo'), (p) =>
        setActiveProgress(p),
      );
      updateSheetMeta(activeSheet.sheetId, (prev) => ({
        ...prev,
        editCount: res.editCount,
        stepCount: res.stepCount,
      }));
      if (res.stepReplayWarning) {
        pushToast({ type: 'warning', message: res.stepReplayWarning, persistent: true });
      }
      gridRef.current?.refreshCache();
      if (editDrawerOpen) void loadEditRecords(activeSheet.sheetId);
    } catch (err: unknown) {
      pushToast({ type: 'error', message: unpackAppError(err).message, persistent: true });
    } finally {
      setActiveProgress(null);
    }
  }, [activeSheet, editDrawerOpen, editMode, loadEditRecords, pushToast, setActiveProgress, updateSheetMeta]);

  const handleRestoreCell = useCallback(
    async (rowId: number, colIdx: number) => {
      if (!activeSheet) return;
      try {
        const res = await restoreCellOriginal(activeSheet.sheetId, rowId, colIdx);
        updateSheetMeta(activeSheet.sheetId, (prev) => ({
          ...prev,
          editCount: res.editCount,
          stepCount: res.stepCount,
        }));
        if (res.stepReplayWarning) {
          pushToast({ type: 'warning', message: res.stepReplayWarning, persistent: true });
        }
        gridRef.current?.refreshCache();
        void loadEditRecords(activeSheet.sheetId);
      } catch (err: unknown) {
        pushToast({ type: 'error', message: unpackAppError(err).message, persistent: true });
      }
    },
    [activeSheet, loadEditRecords, pushToast, updateSheetMeta],
  );

  const handleClearAllEdits = useCallback(async () => {
    if (!activeSheet) return;
    try {
      const res = await clearAllCellEdits(activeSheet.sheetId);
      updateSheetMeta(activeSheet.sheetId, (prev) => ({
        ...prev,
        editCount: 0,
        stepCount: res.stepCount,
      }));
      if (res.stepReplayWarning) {
        pushToast({ type: 'warning', message: res.stepReplayWarning, persistent: true });
      }
      setEditRecords([]);
      gridRef.current?.refreshCache();
      pushToast({ type: 'success', message: `已还原 ${res.clearedCount} 处单元格修改` });
    } catch (err: unknown) {
      pushToast({ type: 'error', message: unpackAppError(err).message, persistent: true });
    }
  }, [activeSheet, pushToast, updateSheetMeta]);

  const handleRowCountsChange = useCallback((total: number, filtered: number) => {
    setTotalRows(total);
    setFilteredRows(filtered);
  }, []);

  const handleSelectionStatsChange = useCallback(
    (stats: RangeStats | null, truncated: boolean) => {
      setSelectionStats(stats);
      setStatsTruncated(truncated);
    },
    [],
  );

  const shortcutHandlers = useMemo(
    () => ({
      onSearch: () => {
        if (activeSheet) setSearchOpen(true);
      },
      onCopyRange: () => {
        if (!activeSheet) return false;
        void gridRef.current?.copySelection(false);
        return true;
      },
      onUndo: () => {
        if (!activeSheet || !editMode) return false;
        void handleUndoEdit();
        return true;
      },
      onRedo: () => {
        if (!activeSheet || !editMode) return false;
        void handleRedoEdit();
        return true;
      },
      onEscape: () => {
        if (exportOpen) {
          setExportOpen(false);
          return true;
        }
        if (healthOpen) {
          setHealthOpen(false);
          return true;
        }
        if (editDrawerOpen) {
          setEditDrawerOpen(false);
          return true;
        }
        if (searchOpen) {
          setSearchOpen(false);
          return true;
        }
        return false;
      },
      hasBlockingModal: () => Boolean(document.querySelector('[data-modal-blocking="true"]')),
    }),
    [activeSheet, editDrawerOpen, editMode, exportOpen, handleRedoEdit, handleUndoEdit, healthOpen, searchOpen],
  );

  useGlobalShortcuts(shortcutHandlers);

  // Empty welcome state
  if (!activeDataset || !activeSheet) {
    return (
      <div className="h-full w-full flex items-center justify-center p-8 bg-slate-50 dark:bg-[#0b0f19]">
        <div className="max-w-xl w-full rounded-xl border border-dashed border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0e1524] p-10 text-center">
          <div className="w-14 h-14 rounded-2xl bg-blue-50 dark:bg-blue-950/50 text-blue-600 dark:text-blue-400 flex items-center justify-center mx-auto">
            <FileSpreadsheet className="w-7 h-7" />
          </div>
          <h1 className="mt-5 text-lg font-semibold text-slate-900 dark:text-slate-100">
            导入本地数据文件，开始保真看表与分析
          </h1>
          <p className="mt-2 text-xs text-slate-500 dark:text-slate-400 leading-relaxed">
            支持拖放或批量选择 15 种本地格式：xlsx / xlsm / xlsb / xls / ods / csv / tsv / txt /
            json / jsonl / ndjson / yaml / yml / xml / xsd，纯本地离线运行。
          </p>
          <div className="mt-6 flex flex-wrap items-center justify-center gap-3">
            <button
              type="button"
              onClick={() => void pickAndImportFiles()}
              className="inline-flex items-center gap-2 px-4 py-2 rounded-lg text-sm font-medium bg-blue-600 hover:bg-blue-700 text-white shadow-sm"
            >
              <Upload className="w-4 h-4" />
              选择本地文件 (Ctrl+O)
            </button>
            <button
              type="button"
              onClick={() => void importFromClipboard()}
              className="inline-flex items-center gap-2 px-4 py-2 rounded-lg text-sm font-medium border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827] text-slate-700 dark:text-slate-200 hover:bg-slate-50 dark:hover:bg-slate-800"
            >
              <ClipboardPaste className="w-4 h-4" />
              从剪贴板导入
            </button>
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="h-full w-full flex flex-col overflow-hidden bg-slate-50 dark:bg-[#0b0f19]">
      <TopContextBar
        rightSlot={
          <>
            <button
              type="button"
              onClick={() => setSearchOpen((v) => !v)}
              title="表内搜索 (Ctrl+F)"
              className={`inline-flex items-center gap-1 px-2.5 py-1 rounded-md text-xs font-medium border whitespace-nowrap ${
                searchOpen
                  ? 'bg-blue-50 dark:bg-blue-950/60 border-blue-300 dark:border-blue-700 text-blue-700 dark:text-blue-300'
                  : 'border-slate-200 dark:border-slate-700 text-slate-700 dark:text-slate-200 hover:bg-slate-100 dark:hover:bg-slate-800'
              }`}
            >
              <Search className="w-3.5 h-3.5" />
              搜索
            </button>

            <button
              type="button"
              data-testid="health-toggle"
              onClick={() => {
                if (healthOpen) {
                  setHealthOpen(false);
                } else {
                  void triggerHealthCheck();
                }
              }}
              className={`inline-flex items-center gap-1 px-2.5 py-1 rounded-md text-xs font-medium border whitespace-nowrap ${
                healthOpen
                  ? 'bg-blue-50 dark:bg-blue-950/60 border-blue-300 dark:border-blue-700 text-blue-700 dark:text-blue-300'
                  : 'border-slate-200 dark:border-slate-700 text-slate-700 dark:text-slate-200 hover:bg-slate-100 dark:hover:bg-slate-800'
              }`}
            >
              <Activity className="w-3.5 h-3.5" />
              数据体检
            </button>

            <button
              type="button"
              data-testid="edit-toggle"
              onClick={() => setEditMode((v) => !v)}
              title="默认只读防误改；开启后可双击单元格直接纠错并记录审计日志"
              className={`inline-flex items-center gap-1 px-2.5 py-1 rounded-md text-xs font-medium border whitespace-nowrap ${
                editMode
                  ? 'bg-amber-50 dark:bg-amber-950/50 border-amber-300 dark:border-amber-700 text-amber-800 dark:text-amber-300'
                  : 'border-slate-200 dark:border-slate-700 text-slate-700 dark:text-slate-200 hover:bg-slate-100 dark:hover:bg-slate-800'
              }`}
            >
              {editMode ? <LockOpen className="w-3.5 h-3.5" /> : <Lock className="w-3.5 h-3.5" />}
              {editMode ? '编辑已解锁' : '纠错编辑'}
            </button>

            {editMode && (
              <>
                <button
                  type="button"
                  onClick={() => void handleUndoEdit()}
                  title="撤销单元格编辑 (Ctrl+Z)"
                  aria-label="撤销单元格编辑"
                  className="p-1.5 rounded-md border border-slate-200 dark:border-slate-700 text-slate-700 dark:text-slate-200 hover:bg-slate-100 dark:hover:bg-slate-800"
                >
                  <Undo2 className="w-3.5 h-3.5" />
                </button>
                <button
                  type="button"
                  onClick={() => void handleRedoEdit()}
                  title="重做单元格编辑 (Ctrl+Y)"
                  aria-label="重做单元格编辑"
                  className="p-1.5 rounded-md border border-slate-200 dark:border-slate-700 text-slate-700 dark:text-slate-200 hover:bg-slate-100 dark:hover:bg-slate-800"
                >
                  <Redo2 className="w-3.5 h-3.5" />
                </button>
              </>
            )}

            {activeSheet.editCount > 0 && (
              <button
                type="button"
                onClick={() => {
                  const next = !editDrawerOpen;
                  setEditDrawerOpen(next);
                  if (next) {
                    setHealthOpen(false);
                    void loadEditRecords(activeSheet.sheetId);
                  }
                }}
                className="inline-flex items-center gap-1 px-2.5 py-1 rounded-md text-xs font-medium bg-amber-50 dark:bg-amber-950/50 border border-amber-200 dark:border-amber-800 text-amber-800 dark:text-amber-300 whitespace-nowrap"
              >
                <History className="w-3.5 h-3.5" />
                已修改 {activeSheet.editCount}
              </button>
            )}

            <button
              type="button"
              onClick={() => setExportOpen(true)}
              className="inline-flex items-center gap-1 px-2.5 py-1 rounded-md text-xs font-medium bg-blue-600 hover:bg-blue-700 text-white whitespace-nowrap"
            >
              <Download className="w-3.5 h-3.5" />
              导出
            </button>
          </>
        }
      />

      {/* Import notes collapsible strip */}
      {activeDataset.importNotes.length > 0 && (
        <div
          data-testid="import-notes"
          className="px-3 py-1.5 border-b border-slate-200 dark:border-slate-800 bg-blue-50/70 dark:bg-blue-950/25 text-xs text-slate-700 dark:text-slate-300 shrink-0"
        >
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-1.5 min-w-0">
              <Info className="w-3.5 h-3.5 text-blue-600 dark:text-blue-400 shrink-0" />
              <span className="truncate">
                导入说明（{activeDataset.importNotes.length} 条）：
                {activeDataset.importNotes[0]}
              </span>
            </div>
            {activeDataset.importNotes.length >= 1 && (
              <button
                type="button"
                onClick={() => setNotesExpanded((v) => !v)}
                className="inline-flex items-center gap-0.5 text-blue-600 dark:text-blue-400 hover:underline shrink-0"
              >
                {notesExpanded ? '收起' : '展开全部'}
                {notesExpanded ? (
                  <ChevronUp className="w-3.5 h-3.5" />
                ) : (
                  <ChevronDown className="w-3.5 h-3.5" />
                )}
              </button>
            )}
          </div>
          {notesExpanded && (
            <ul className="mt-1.5 pl-5 list-disc space-y-0.5 text-[11px] text-slate-600 dark:text-slate-400">
              {activeDataset.importNotes.map((note, idx) => (
                <li key={idx}>{note}</li>
              ))}
            </ul>
          )}
        </div>
      )}

      {/* Formula bar */}
      <FormulaBar
        cellAddress={activeCell?.address ?? ''}
        formulaText={activeCell?.formulaText ?? ''}
        rawValue={activeCell?.rawValue ?? ''}
        isEdited={activeCell?.isEdited ?? false}
        originalValue={activeCell?.originalValue}
      />

      {/* Main grid + non-blocking right drawers */}
      <div className="flex-1 min-h-0 flex overflow-hidden relative">
        <div className="flex-1 min-w-0 h-full relative">
          <FloatingSearchBar
            open={searchOpen}
            query={searchQuery}
            headers={activeSheet.headers}
            colIdx={searchColIdx}
            caseSensitive={searchCase}
            exact={searchExact}
            matchRaw={searchMatchRaw}
            hasDisplay={activeSheet.hasDisplay}
            totalMatches={searchTotal}
            currentHitIndex={currentHitIdx}
            searching={searching}
            onQueryChange={setSearchQuery}
            onColIdxChange={setSearchColIdx}
            onToggleCase={() => setSearchCase((v) => !v)}
            onToggleExact={() => setSearchExact((v) => !v)}
            onToggleMatchRaw={() => setSearchMatchRaw((v) => !v)}
            onPrev={() => jumpToHit(currentHitIdx - 1)}
            onNext={() => jumpToHit(currentHitIdx + 1)}
            onClose={() => setSearchOpen(false)}
          />

          <VirtualDataGrid
            ref={gridRef}
            sheet={activeSheet}
            valueMode={valueMode}
            editMode={editMode}
            locatedCell={locatedCell}
            onRowCountsChange={handleRowCountsChange}
            onActiveCellChange={setActiveCell}
            onSelectionStatsChange={handleSelectionStatsChange}
            onCommitCellEdit={handleCommitCellEdit}
          />
        </div>

        <HealthCheckDrawer
          open={healthOpen}
          loading={healthLoading}
          report={healthReport}
          onRefresh={() => void triggerHealthCheck()}
          onLocateRow={(row1Based, colIdx) => {
            const rIdx = Math.max(0, row1Based - 1);
            const cIdx = colIdx ?? 0;
            gridRef.current?.clearFilters();
            setLocatedCell({ rowId: rIdx, colIdx: cIdx });
            window.setTimeout(() => {
              gridRef.current?.scrollToCell(rIdx, cIdx);
            }, 60);
          }}
          onClose={() => setHealthOpen(false)}
        />

        <CellEditAuditDrawer
          open={editDrawerOpen}
          records={editRecords}
          onLocateCell={(rowId, colIdx) => {
            setLocatedCell({ rowId, colIdx });
            gridRef.current?.scrollToCell(rowId, colIdx);
          }}
          onRestoreCell={handleRestoreCell}
          onClearAll={handleClearAllEdits}
          onClose={() => setEditDrawerOpen(false)}
        />
      </div>

      <BottomStatusBar
        totalRows={totalRows}
        filteredRows={filteredRows}
        colCount={activeSheet.headers.length}
        hasDisplay={activeSheet.hasDisplay}
        selectionStats={selectionStats}
        statsTruncated={statsTruncated}
        onFitColumns={() => gridRef.current?.fitColumns()}
        onAutoSizeColumns={() => gridRef.current?.autoSizeColumns()}
      />

      <ExportModal
        open={exportOpen}
        sheetIds={[activeSheet.sheetId]}
        defaultBaseName={`${activeDataset.fileName.replace(/\.[^.]+$/, '')}_${activeSheet.name}`}
        format="xlsx"
        options={{}}
        hasDisplay={activeSheet.hasDisplay}
        onClose={() => setExportOpen(false)}
      />
    </div>
  );
};

export default DataSourceView;
