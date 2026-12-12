import React, {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { AgGridReact } from 'ag-grid-react';
import {
  colorSchemeDark,
  colorSchemeLight,
  themeQuartz,
  type CellClassParams,
  type CellClickedEvent,
  type CellContextMenuEvent,
  type CellDoubleClickedEvent,
  type CellMouseDownEvent,
  type CellMouseOverEvent,
  type CellValueChangedEvent,
  type ColDef,
  type GridApi,
  type GridReadyEvent,
  type IDatasource,
  type IGetRowsParams,
  type RowClassParams,
  type SortChangedEvent,
} from 'ag-grid-community';
import { Filter, Pin, PinOff } from 'lucide-react';
import { copySheetRange, querySheetPage, unpackAppError } from '../../ipc/client';
import { createTaskId } from '../../ipc/progress';
import { selectEffectiveDark, useDataStore } from '../../store/useDataStore';
import type {
  CellRange,
  ColumnFilterSpec,
  PageRow,
  RangeStats,
  SheetMeta,
  SortSpec,
  ValueMode,
} from '../../types';
import ColumnFilterPopover from './ColumnFilterPopover';

export interface ActiveCellInfo {
  rowIndex: number;
  rowId: number;
  colIdx: number;
  address: string;
  rawValue: string;
  displayValue: string;
  formulaText: string;
  isEdited: boolean;
  originalValue?: string;
}

export interface VirtualDataGridHandle {
  refreshCache: () => void;
  scrollToCell: (rowIndex: number, colIdx: number) => void;
  clearFilters: () => void;
  fitColumns: () => void;
  autoSizeColumns: () => void;
  copySelection: (includeHeaders: boolean) => Promise<boolean>;
  getQueryState: () => { sortModel: SortSpec[]; filterModel: ColumnFilterSpec[] };
}

interface VirtualDataGridProps {
  sheet: SheetMeta;
  valueMode: ValueMode;
  useWorkingSteps?: boolean;
  editMode?: boolean;
  locatedCell?: { rowId: number; colIdx: number } | null;
  onRowCountsChange?: (totalRows: number, filteredRows: number) => void;
  onActiveCellChange?: (info: ActiveCellInfo | null) => void;
  onSelectionStatsChange?: (stats: RangeStats | null, truncated: boolean) => void;
  onCommitCellEdit?: (rowId: number, colIdx: number, newValue: string) => Promise<void>;
  onCellDoubleClick?: (row: PageRow, colIdx: number) => void;
}

interface ContextMenuState {
  x: number;
  y: number;
  colIdx: number;
}

function colIndexToLetter(index: number): string {
  let n = index;
  let s = '';
  while (true) {
    s = String.fromCharCode(65 + (n % 26)) + s;
    if (n < 26) break;
    n = Math.floor(n / 26) - 1;
  }
  return s;
}

function normalizeRange(r: CellRange): CellRange {
  return {
    r1: Math.min(r.r1, r.r2),
    c1: Math.min(r.c1, r.c2),
    r2: Math.max(r.r1, r.r2),
    c2: Math.max(r.c1, r.c2),
  };
}

function parseColIdx(colId: string | undefined): number | null {
  if (!colId || !colId.startsWith('c')) return null;
  const n = Number(colId.slice(1));
  return Number.isInteger(n) && n >= 0 ? n : null;
}

const VirtualDataGrid = forwardRef<VirtualDataGridHandle, VirtualDataGridProps>(
  (
    {
      sheet,
      valueMode,
      useWorkingSteps = false,
      editMode = false,
      locatedCell = null,
      onRowCountsChange,
      onActiveCellChange,
      onSelectionStatsChange,
      onCommitCellEdit,
      onCellDoubleClick,
    },
    ref,
  ) => {
    const isDark = useDataStore(selectEffectiveDark);
    const tableZoom = useDataStore((s) => s.tableZoom);
    const pushToast = useDataStore((s) => s.pushToast);

    const gridApiRef = useRef<GridApi<PageRow> | null>(null);
    const pendingScrollRef = useRef<{ rowIndex: number; colIdx: number } | null>(null);
    const [sortModel, setSortModel] = useState<SortSpec[]>([]);
    const [filterMap, setFilterMap] = useState<Record<number, ColumnFilterSpec>>({});
    const [frozenCols, setFrozenCols] = useState<number[]>([]);
    const [filterPopover, setFilterPopover] = useState<{
      colIdx: number;
      rect: { top: number; left: number };
    } | null>(null);
    const [contextMenu, setContextMenu] = useState<ContextMenuState | null>(null);

    const [activeCell, setActiveCell] = useState<{ rowId: number; colIdx: number } | null>(null);
    const [selectedRange, setSelectedRange] = useState<CellRange | null>(null);
    const locatedCellRef = useRef<{ rowId: number; colIdx: number } | null>(locatedCell);
    const activeCellRef = useRef<{ rowId: number; colIdx: number } | null>(activeCell);
    const selectedRangeRef = useRef<CellRange | null>(selectedRange);
    const draggingRef = useRef(false);
    const anchorRef = useRef<{ rowIndex: number; colIdx: number } | null>(null);

    const filterModel = useMemo(
      () => Object.values(filterMap),
      [filterMap],
    );

    // Reset per-sheet volatile state when switching sheets
    useEffect(() => {
      setSortModel([]);
      setFilterMap({});
      setFrozenCols([]);
      setActiveCell(null);
      setSelectedRange(null);
      setFilterPopover(null);
      setContextMenu(null);
      onActiveCellChange?.(null);
      onSelectionStatsChange?.(null, false);
    }, [sheet.sheetId, onActiveCellChange, onSelectionStatsChange]);

    // End drag selection on global mouseup
    useEffect(() => {
      const onMouseUp = (): void => {
        draggingRef.current = false;
      };
      window.addEventListener('mouseup', onMouseUp);
      return () => window.removeEventListener('mouseup', onMouseUp);
    }, []);

    // Debounced live Kahan selection stats
    useEffect(() => {
      if (!selectedRange) {
        onSelectionStatsChange?.(null, false);
        return;
      }
      const norm = normalizeRange(selectedRange);
      const timer = window.setTimeout(() => {
        void copySheetRange({
          sheetId: sheet.sheetId,
          range: norm,
          colIndices: sheet.headers.map((_, idx) => idx),
          sortModel,
          filterModel,
          valueMode,
          includeHeaders: false,
          statsOnly: true,
          useWorkingSteps,
          taskId: createTaskId('stats'),
        })
          .then((res) => {
            onSelectionStatsChange?.(res.stats, res.statsTruncated);
          })
          .catch(() => {
            // ignore transient cancellation
          });
      }, 80);
      return () => window.clearTimeout(timer);
    }, [
      selectedRange,
      sheet.sheetId,
      sheet.headers,
      sortModel,
      filterModel,
      valueMode,
      useWorkingSteps,
      onSelectionStatsChange,
    ]);

    const copySelection = useCallback(
      async (includeHeaders: boolean): Promise<boolean> => {
        if (!selectedRange) return false;
        const norm = normalizeRange(selectedRange);
        try {
          const res = await copySheetRange({
            sheetId: sheet.sheetId,
            range: norm,
            colIndices: sheet.headers.map((_, idx) => idx),
            sortModel,
            filterModel,
            valueMode,
            includeHeaders,
            statsOnly: false,
            useWorkingSteps,
            taskId: createTaskId('copy'),
          });
          if (res.tsv !== undefined) {
            await navigator.clipboard.writeText(res.tsv);
            const rowSpan = norm.r2 - norm.r1 + 1;
            const colSpan = norm.c2 - norm.c1 + 1;
            pushToast({
              type: 'success',
              message: `已复制 ${rowSpan.toLocaleString('zh-CN')} 行 × ${colSpan} 列${includeHeaders ? '（含表头）' : ''}`,
            });
            return true;
          }
          return false;
        } catch (err: unknown) {
          pushToast({
            type: 'error',
            message: `复制选区失败：${unpackAppError(err).message}`,
            persistent: true,
          });
          return false;
        }
      },
      [selectedRange, sheet.sheetId, sheet.headers, sortModel, filterModel, valueMode, useWorkingSteps, pushToast],
    );

    useImperativeHandle(
      ref,
      () => ({
        refreshCache: () => {
          gridApiRef.current?.refreshInfiniteCache();
        },
        scrollToCell: (rowIndex: number, colIdx: number) => {
          const api = gridApiRef.current;
          if (!api) return;
          api.ensureIndexVisible(rowIndex, 'middle');
          api.ensureColumnVisible(`c${colIdx}`, 'middle');
          pendingScrollRef.current = null;
        },
        clearFilters: () => {
          setFilterMap((prev) => (Object.keys(prev).length === 0 ? prev : {}));
        },
        fitColumns: () => {
          gridApiRef.current?.sizeColumnsToFit();
        },
        autoSizeColumns: () => {
          gridApiRef.current?.autoSizeAllColumns(false);
        },
        copySelection,
        getQueryState: () => ({ sortModel, filterModel }),
      }),
      [copySelection, sortModel, filterModel],
    );

    // Infinite datasource bound to Rust DuckDB query_sheet_page
    const datasource = useMemo<IDatasource>(() => {
      return {
        getRows: (params: IGetRowsParams) => {
          const startRow = params.startRow;
          const endRow = Math.min(params.endRow, startRow + 500);
          const taskId = createTaskId('page');

          void querySheetPage({
            sheetId: sheet.sheetId,
            startRow,
            endRow,
            sortModel,
            filterModel,
            valueMode,
            useWorkingSteps,
            taskId,
          })
            .then((res) => {
              onRowCountsChange?.(res.totalRows, res.filteredRows);
              params.successCallback(res.rows, res.filteredRows);
              const pending = pendingScrollRef.current;
              if (pending) {
                pendingScrollRef.current = null;
                window.setTimeout(() => {
                  gridApiRef.current?.ensureIndexVisible(pending.rowIndex, 'middle');
                  gridApiRef.current?.ensureColumnVisible(`c${pending.colIdx}`, 'middle');
                }, 30);
              }
            })
            .catch(() => {
              params.failCallback();
            });
        },
      };
    }, [
      sheet.sheetId,
      sheet.hasFormulas,
      sortModel,
      filterModel,
      valueMode,
      useWorkingSteps,
      onRowCountsChange,
    ]);

    useEffect(() => {
      const api = gridApiRef.current;
      if (api) {
        api.setGridOption('datasource', datasource);
      }
    }, [datasource]);

    // Sync highlight refs and refresh visual cell classes without rebuilding columnDefs
    useLayoutEffect(() => {
      locatedCellRef.current = locatedCell;
      activeCellRef.current = activeCell;
      selectedRangeRef.current = selectedRange;
      gridApiRef.current?.refreshCells({ force: true });
    }, [selectedRange, locatedCell, activeCell, valueMode, editMode]);

    const toggleFreezeColumn = useCallback(
      (colIdx: number) => {
        setFrozenCols((prev) => {
          if (prev.includes(colIdx)) {
            return prev.filter((c) => c !== colIdx);
          }
          if (prev.length >= 6) {
            pushToast({ type: 'warning', message: '最多同时冻结 6 列' });
            return prev;
          }
          return [...prev, colIdx];
        });
      },
      [pushToast],
    );

    const openFilterForColumn = useCallback((colIdx: number, anchorEl: HTMLElement) => {
      const rect = anchorEl.getBoundingClientRect();
      setFilterPopover({
        colIdx,
        rect: { top: rect.bottom + 4, left: rect.left - 180 },
      });
    }, []);

    const columnDefs = useMemo<ColDef<PageRow>[]>(() => {
      const rowNumCol: ColDef<PageRow> = {
        colId: '__rownum',
        headerName: '#',
        pinned: 'left',
        width: 62,
        minWidth: 50,
        maxWidth: 96,
        sortable: false,
        resizable: true,
        editable: false,
        suppressMovable: true,
        cellClass: 'ts-rownum-cell',
        valueGetter: (p) => {
          if (!p.data) return '';
          if (p.data.isTotalRow) return 'Σ';
          return p.node?.rowIndex !== null && p.node?.rowIndex !== undefined
            ? String(p.node.rowIndex + 1)
            : '';
        },
      };

      const dataCols: ColDef<PageRow>[] = sheet.headers.map((header, colIdx) => {
        const profile = sheet.columnProfiles[colIdx] ?? 'text';
        const isFrozen = frozenCols.includes(colIdx);
        const hasFilter = Boolean(filterMap[colIdx]);

        return {
          colId: `c${colIdx}`,
          headerName: header,
          pinned: isFrozen ? 'left' : null,
          minWidth: 96,
          width: Math.max(120, Math.min(260, header.length * 14 + 48)),
          sortable: true,
          resizable: true,
          editable: (p) =>
            Boolean(editMode && !useWorkingSteps && p.data && !p.data.isTotalRow),
          valueGetter: (p) => p.data?.cells[colIdx] ?? '',
          valueFormatter: (p) => {
            if (!p.data) return '';
            const editedOrig = p.data.edited?.[colIdx];
            if (editedOrig !== undefined) {
              return p.data.cells[colIdx] ?? '';
            }
            if (valueMode === 'excel' && p.data.display?.[colIdx] !== undefined) {
              return p.data.display[colIdx] ?? '';
            }
            return p.data.cells[colIdx] ?? '';
          },
          valueSetter: (p) => {
            if (!p.data) return false;
            const nextVal = String(p.newValue ?? '');
            const prevVal = p.data.cells[colIdx] ?? '';
            if (nextVal === prevVal) return false;
            p.data.cells[colIdx] = nextVal;
            return true;
          },
          tooltipValueGetter: (p) => {
            const row = p.data;
            if (!row) return undefined;
            const raw = row.cells[colIdx] ?? '';
            const editedOrig = row.edited?.[colIdx];
            const formula = row.formulas?.[colIdx];
            const disp = row.display?.[colIdx];

            if (editedOrig !== undefined) {
              return `已手工修改\n最初原值：${editedOrig}\n当前值：${raw}`;
            }
            if (formula) {
              if (valueMode === 'raw' && disp !== undefined && disp !== raw) {
                return `公式：=${formula}\nExcel 显示：${disp}`;
              }
              return `公式：=${formula}\n原始值：${raw}`;
            }
            if (disp !== undefined && disp !== raw) {
              return valueMode === 'excel' ? `原始值：${raw}` : `Excel 显示：${disp}`;
            }
            return raw.length > 40 ? raw : undefined;
          },
          cellClass: (p: CellClassParams<PageRow>): string[] => {
            const classes: string[] = [];
            if (profile === 'number') classes.push('ts-num-cell');
            const row = p.data;
            if (!row) return classes;

            // 5-state corner flags (edited amber overrides formula green)
            if (row.edited?.[colIdx] !== undefined) {
              classes.push('ts-edited-cell');
            } else if (row.formulas?.[colIdx]) {
              classes.push('ts-formula-cell');
            }

            const curLocated = locatedCellRef.current;
            const curActive = activeCellRef.current;
            const curRange = selectedRangeRef.current;
            if (curLocated && curLocated.rowId === row.rowId && curLocated.colIdx === colIdx) {
              classes.push('ts-located-cell');
            } else if (curActive && curActive.rowId === row.rowId && curActive.colIdx === colIdx) {
              classes.push('ts-selected-cell');
            }

            const rIdx = p.node?.rowIndex;
            if (curRange && rIdx !== null && rIdx !== undefined) {
              const norm = normalizeRange(curRange);
              if (rIdx >= norm.r1 && rIdx <= norm.r2 && colIdx >= norm.c1 && colIdx <= norm.c2) {
                classes.push('ts-range-cell');
              }
            }
            return classes;
          },
          headerComponentParams: {
            colIdx,
            headerName: header,
            isFrozen,
            hasFilter,
            onOpenFilter: openFilterForColumn,
          },
        };
      });

      return [rowNumCol, ...dataCols];
    }, [
      sheet.headers,
      sheet.columnProfiles,
      frozenCols,
      filterMap,
      editMode,
      useWorkingSteps,
      valueMode,
      openFilterForColumn,
    ]);

    const CustomHeader = useMemo(() => {
      const HeaderComp: React.FC<{
        displayName: string;
        colIdx?: number;
        isFrozen?: boolean;
        hasFilter?: boolean;
        progressSort?: (multiSort: boolean) => void;
        onOpenFilter?: (colIdx: number, el: HTMLElement) => void;
      }> = (props) => {
        if (props.colIdx === undefined) {
          return <span className="font-semibold text-xs">{props.displayName}</span>;
        }
        const cIdx = props.colIdx;
        return (
          <div className="flex items-center justify-between w-full gap-1 min-w-0">
            <button
              type="button"
              onClick={(e) => props.progressSort?.(e.shiftKey)}
              title={props.displayName}
              className="flex items-center gap-1 min-w-0 flex-1 text-left truncate font-semibold text-xs text-inherit"
            >
              {props.isFrozen && <Pin className="w-3 h-3 text-blue-500 shrink-0" />}
              <span className="truncate ag-header-cell-text">{props.displayName}</span>
            </button>
            <button
              type="button"
              aria-label={`筛选列 ${props.displayName}`}
              title={`筛选列：${props.displayName}`}
              onClick={(e) => {
                e.stopPropagation();
                props.onOpenFilter?.(cIdx, e.currentTarget);
              }}
              className={`p-1 rounded transition-colors shrink-0 ${
                props.hasFilter
                  ? 'text-blue-600 dark:text-blue-400 bg-blue-100 dark:bg-blue-900/50'
                  : 'text-slate-400 hover:text-blue-600 dark:hover:text-blue-400 hover:bg-slate-200/70 dark:hover:bg-slate-700/60'
              }`}
            >
              <Filter className="w-3 h-3" />
            </button>
          </div>
        );
      };
      return HeaderComp;
    }, []);

    const defaultColDef = useMemo<ColDef<PageRow>>(
      () => ({
        sortable: true,
        resizable: true,
        headerComponent: CustomHeader,
      }),
      [CustomHeader],
    );

    const handleGridReady = useCallback(
      (event: GridReadyEvent<PageRow>) => {
        gridApiRef.current = event.api;
        event.api.setGridOption('datasource', datasource);
      },
      [datasource],
    );

    const handleSortChanged = useCallback((event: SortChangedEvent<PageRow>) => {
      const cols = event.api.getColumnState();
      const next: SortSpec[] = cols
        .filter((c) => c.sort === 'asc' || c.sort === 'desc')
        .sort((a, b) => (a.sortIndex ?? 0) - (b.sortIndex ?? 0))
        .map((c) => {
          const idx = parseColIdx(c.colId);
          return idx !== null
            ? { colIdx: idx, direction: c.sort as 'asc' | 'desc' }
            : null;
        })
        .filter((x): x is SortSpec => x !== null);
      setSortModel(next);
    }, []);

    const handleCellClicked = useCallback(
      (event: CellClickedEvent<PageRow>) => {
        const colIdx = parseColIdx(event.column.getColId());
        const row = event.data;
        const rowIndex = event.rowIndex;
        if (colIdx === null || !row || rowIndex === null || rowIndex === undefined) return;

        setActiveCell({ rowId: row.rowId, colIdx });
        const raw = row.cells[colIdx] ?? '';
        const disp = row.display?.[colIdx] ?? raw;
        const formula = row.formulas?.[colIdx] ? `=${row.formulas[colIdx]}` : '';
        const editedOrig = row.edited?.[colIdx];

        onActiveCellChange?.({
          rowIndex,
          rowId: row.rowId,
          colIdx,
          address: `${colIndexToLetter(colIdx)}${rowIndex + 1}`,
          rawValue: raw,
          displayValue: disp,
          formulaText: formula,
          isEdited: editedOrig !== undefined,
          originalValue: editedOrig,
        });

        const mouseEvt = event.event as MouseEvent | undefined;
        if (mouseEvt?.shiftKey && anchorRef.current) {
          setSelectedRange({
            r1: anchorRef.current.rowIndex,
            c1: anchorRef.current.colIdx,
            r2: rowIndex,
            c2: colIdx,
          });
        } else {
          anchorRef.current = { rowIndex, colIdx };
          setSelectedRange({ r1: rowIndex, c1: colIdx, r2: rowIndex, c2: colIdx });
        }
      },
      [onActiveCellChange],
    );

    const handleCellMouseDown = useCallback((event: CellMouseDownEvent<PageRow>) => {
      const colIdx = parseColIdx(event.column.getColId());
      const rowIndex = event.rowIndex;
      if (colIdx === null || rowIndex === null || rowIndex === undefined) return;
      const mouseEvt = event.event as MouseEvent | undefined;
      if (mouseEvt && mouseEvt.button === 0 && !mouseEvt.shiftKey) {
        draggingRef.current = true;
        anchorRef.current = { rowIndex, colIdx };
        setSelectedRange({ r1: rowIndex, c1: colIdx, r2: rowIndex, c2: colIdx });
      }
    }, []);

    const handleCellMouseOver = useCallback((event: CellMouseOverEvent<PageRow>) => {
      if (!draggingRef.current || !anchorRef.current) return;
      const colIdx = parseColIdx(event.column.getColId());
      const rowIndex = event.rowIndex;
      if (colIdx === null || rowIndex === null || rowIndex === undefined) return;
      setSelectedRange({
        r1: anchorRef.current.rowIndex,
        c1: anchorRef.current.colIdx,
        r2: rowIndex,
        c2: colIdx,
      });
    }, []);

    const handleCellDoubleClicked = useCallback(
      (event: CellDoubleClickedEvent<PageRow>) => {
        if (editMode) return;
        const colIdx = parseColIdx(event.column.getColId());
        if (colIdx === null || !event.data) return;
        onCellDoubleClick?.(event.data, colIdx);
      },
      [editMode, onCellDoubleClick],
    );

    const handleCellValueChanged = useCallback(
      (event: CellValueChangedEvent<PageRow>) => {
        if (!editMode || !onCommitCellEdit || !event.data) return;
        const colIdx = parseColIdx(event.column.getColId());
        if (colIdx === null) return;
        const nextVal = String(event.newValue ?? '');
        void onCommitCellEdit(event.data.rowId, colIdx, nextVal);
      },
      [editMode, onCommitCellEdit],
    );

    const handleContextMenu = useCallback((event: CellContextMenuEvent<PageRow>) => {
      const mouseEvt = event.event as MouseEvent | undefined;
      if (!mouseEvt) return;
      mouseEvt.preventDefault();
      const colIdx = parseColIdx(event.column.getColId());
      if (colIdx === null) return;
      setContextMenu({ x: mouseEvt.clientX, y: mouseEvt.clientY, colIdx });
    }, []);

    const rowHeight = Math.round(34 * (tableZoom / 100));
    const headerHeight = Math.round(38 * (tableZoom / 100));
    const fontSize = Math.round(13 * (tableZoom / 100));

    const gridTheme = useMemo(() => {
      const base = themeQuartz.withPart(isDark ? colorSchemeDark : colorSchemeLight);
      return base.withParams(
        isDark
          ? {
              backgroundColor: '#0e1524',
              foregroundColor: '#f1f5f9',
              textColor: '#f1f5f9',
              chromeBackgroundColor: '#162032',
              headerBackgroundColor: '#162032',
              headerTextColor: '#e2e8f0',
              oddRowBackgroundColor: '#0f172a',
              rowHoverColor: 'rgba(30, 41, 59, 0.65)',
              selectedRowBackgroundColor: 'rgba(37, 99, 235, 0.28)',
              borderColor: '#1e293b',
              columnBorder: { style: 'solid', width: 1, color: '#1e293b' },
              rowBorder: { style: 'solid', width: 1, color: '#1e293b' },
              headerColumnBorder: { style: 'solid', width: 1, color: '#334155' },
              headerColumnResizeHandleColor: '#334155',
              headerColumnResizeHandleHeight: '68%',
              headerColumnResizeHandleWidth: 1,
              accentColor: '#3b82f6',
              inputBackgroundColor: '#0b0f19',
              inputBorder: { style: 'solid', width: 1, color: '#334155' },
              fontSize,
              rowHeight,
              headerHeight,
              wrapperBorderRadius: 0,
            }
          : {
              backgroundColor: '#ffffff',
              foregroundColor: '#0f172a',
              textColor: '#0f172a',
              chromeBackgroundColor: '#f1f5f9',
              headerBackgroundColor: '#f1f5f9',
              headerTextColor: '#0f172a',
              oddRowBackgroundColor: '#fbfcfe',
              rowHoverColor: '#eff6ff',
              selectedRowBackgroundColor: '#dbeafe',
              borderColor: '#e2e8f0',
              columnBorder: { style: 'solid', width: 1, color: '#e2e8f0' },
              rowBorder: { style: 'solid', width: 1, color: '#e2e8f0' },
              headerColumnBorder: { style: 'solid', width: 1, color: '#cbd5e1' },
              headerColumnResizeHandleColor: '#cbd5e1',
              headerColumnResizeHandleHeight: '68%',
              headerColumnResizeHandleWidth: 1,
              accentColor: '#2563eb',
              inputBackgroundColor: '#ffffff',
              inputBorder: { style: 'solid', width: 1, color: '#cbd5e1' },
              fontSize,
              rowHeight,
              headerHeight,
              wrapperBorderRadius: 0,
            },
      );
    }, [isDark, fontSize, rowHeight, headerHeight]);

    return (
      <div className="relative w-full h-full overflow-hidden">
        <div className="w-full h-full">
          <AgGridReact<PageRow>
            theme={gridTheme}
            rowModelType="infinite"
            columnDefs={columnDefs}
            defaultColDef={defaultColDef}
            cacheBlockSize={200}
            maxBlocksInCache={25}
            maxConcurrentDatasourceRequests={2}
            blockLoadDebounceMillis={40}
            rowHeight={rowHeight}
            headerHeight={headerHeight}
            tooltipShowDelay={350}
            animateRows={false}
            getRowId={(p) => (p.data ? String(p.data.rowId) : `loading_${Math.random()}`)}
            getRowClass={(p: RowClassParams<PageRow>) =>
              p.data?.isTotalRow ? 'ts-total-row' : undefined
            }
            onGridReady={handleGridReady}
            onSortChanged={handleSortChanged}
            onCellClicked={handleCellClicked}
            onCellMouseDown={handleCellMouseDown}
            onCellMouseOver={handleCellMouseOver}
            onCellDoubleClicked={handleCellDoubleClicked}
            onCellValueChanged={handleCellValueChanged}
            onCellContextMenu={handleContextMenu}
          />
        </div>

        {/* Active column filter status pill */}
        {filterModel.length > 0 && (
          <div
            data-testid="filter-status"
            className="absolute bottom-2 right-4 z-30 inline-flex items-center gap-2 px-2.5 py-1 rounded-full border border-blue-300 dark:border-blue-700 bg-white/95 dark:bg-[#111827]/95 backdrop-blur shadow text-xs text-slate-700 dark:text-slate-200"
          >
            <Filter className="w-3 h-3 text-blue-600 dark:text-blue-400" />
            <span>已启用 {filterModel.length} 项列头筛选</span>
            <button
              type="button"
              onClick={() => setFilterMap({})}
              className="text-blue-600 dark:text-blue-400 hover:underline font-medium"
            >
              清除筛选
            </button>
          </div>
        )}

        {/* Column filter popover */}
        {filterPopover && (
          <ColumnFilterPopover
            sheetId={sheet.sheetId}
            colIdx={filterPopover.colIdx}
            headerName={sheet.headers[filterPopover.colIdx] ?? ''}
            profile={sheet.columnProfiles[filterPopover.colIdx] ?? 'text'}
            valueMode={valueMode}
            useWorkingSteps={useWorkingSteps}
            anchorRect={filterPopover.rect}
            existingFilter={filterMap[filterPopover.colIdx]}
            onApply={(spec) => {
              setFilterMap((prev) => {
                const next = { ...prev };
                if (spec === null) delete next[filterPopover.colIdx];
                else next[filterPopover.colIdx] = spec;
                return next;
              });
            }}
            onClose={() => setFilterPopover(null)}
          />
        )}

        {/* Right-click context menu */}
        {contextMenu && (
          <div
            className="fixed inset-0 z-[76]"
            onMouseDown={(e) => {
              if (e.target === e.currentTarget) setContextMenu(null);
            }}
          >
            <div
              style={{
                top: Math.min(contextMenu.y, window.innerHeight - 190),
                left: Math.min(contextMenu.x, window.innerWidth - 210),
              }}
              className="fixed w-48 rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827] shadow-xl py-1 text-xs text-slate-800 dark:text-slate-100"
            >
              <button
                type="button"
                onClick={() => {
                  setContextMenu(null);
                  void copySelection(false);
                }}
                className="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800"
              >
                复制选区 (Ctrl+C)
              </button>
              <button
                type="button"
                onClick={() => {
                  setContextMenu(null);
                  void copySelection(true);
                }}
                className="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800"
              >
                复制选区（含表头）
              </button>
              <div className="my-1 border-t border-slate-200 dark:border-slate-800" />
              <button
                type="button"
                onClick={() => {
                  toggleFreezeColumn(contextMenu.colIdx);
                  setContextMenu(null);
                }}
                className="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 flex items-center gap-1.5"
              >
                {frozenCols.includes(contextMenu.colIdx) ? (
                  <>
                    <PinOff className="w-3.5 h-3.5" />
                    取消冻结此列
                  </>
                ) : (
                  <>
                    <Pin className="w-3.5 h-3.5" />
                    冻结此列（最多 6 列）
                  </>
                )}
              </button>
              {frozenCols.length > 0 && (
                <button
                  type="button"
                  onClick={() => {
                    setFrozenCols([]);
                    setContextMenu(null);
                  }}
                  className="w-full px-3 py-1.5 text-left hover:bg-slate-100 dark:hover:bg-slate-800 text-slate-500 dark:text-slate-400"
                >
                  取消全部冻结列
                </button>
              )}
            </div>
          </div>
        )}
      </div>
    );
  },
);

VirtualDataGrid.displayName = 'VirtualDataGrid';

export default VirtualDataGrid;
