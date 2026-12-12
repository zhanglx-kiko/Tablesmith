import React from 'react';
import { Columns3, Maximize2, Minus, Plus } from 'lucide-react';
import { useDataStore } from '../../store/useDataStore';
import type { RangeStats, ValueMode } from '../../types';

interface BottomStatusBarProps {
  totalRows: number;
  filteredRows: number;
  colCount: number;
  hasDisplay: boolean;
  selectionStats: RangeStats | null;
  statsTruncated?: boolean;
  onFitColumns?: () => void;
  onAutoSizeColumns?: () => void;
}

const BottomStatusBar: React.FC<BottomStatusBarProps> = ({
  totalRows,
  filteredRows,
  colCount,
  hasDisplay,
  selectionStats,
  statsTruncated = false,
  onFitColumns,
  onAutoSizeColumns,
}) => {
  const valueMode = useDataStore((s) => s.valueMode);
  const setValueMode = useDataStore((s) => s.setValueMode);
  const tableZoom = useDataStore((s) => s.tableZoom);
  const setTableZoom = useDataStore((s) => s.setTableZoom);

  const isFiltered = filteredRows !== totalRows;

  return (
    <footer className="h-8 px-3 flex items-center justify-between gap-3 border-t border-slate-200 dark:border-slate-800 bg-slate-100 dark:bg-[#111827] text-[12px] text-slate-600 dark:text-slate-400 shrink-0 select-none no-print">
      {/* Left: counts + value semantics */}
      <div className="flex items-center gap-3 min-w-0 overflow-hidden">
        <span className="tabular-nums whitespace-nowrap">
          {isFiltered ? (
            <>
              筛选 <strong className="text-slate-900 dark:text-slate-100">{filteredRows.toLocaleString('zh-CN')}</strong> /{' '}
              {totalRows.toLocaleString('zh-CN')} 行
            </>
          ) : (
            <>
              共 <strong className="text-slate-900 dark:text-slate-100">{totalRows.toLocaleString('zh-CN')}</strong> 行
            </>
          )}
          {' · '}
          <strong className="text-slate-900 dark:text-slate-100">{colCount}</strong> 列
        </span>

        <span
          data-testid="value-semantics"
          className="text-[11px] text-slate-500 dark:text-slate-400 truncate hidden md:inline"
        >
          {hasDisplay && valueMode === 'excel'
            ? '显示：Excel 格式文本（运算与导出默认基于完整原始值）'
            : '显示：完整原始值'}
        </span>
      </div>

      {/* Middle: live range selection stats */}
      {selectionStats && selectionStats.count > 0 && (
        <div
          data-testid="selection-stats"
          className="flex items-center gap-2.5 text-[11px] text-slate-700 dark:text-slate-300 tabular-nums whitespace-nowrap"
        >
          <span>计数 {selectionStats.count.toLocaleString('zh-CN')}</span>
          {selectionStats.numericCount > 0 && (
            <>
              <span>
                求和{' '}
                {Number.isInteger(selectionStats.sum)
                  ? selectionStats.sum.toLocaleString('zh-CN')
                  : selectionStats.sum.toLocaleString('zh-CN', { maximumFractionDigits: 6 })}
              </span>
              <span>
                均值{' '}
                {selectionStats.avg.toLocaleString('zh-CN', { maximumFractionDigits: 4 })}
              </span>
            </>
          )}
          {statsTruncated && (
            <span className="text-amber-600 dark:text-amber-400">仅统计前 200,000 格</span>
          )}
        </div>
      )}

      {/* Right: Excel/Raw toggle + column sizing + zoom */}
      <div className="flex items-center gap-2 shrink-0">
        {hasDisplay && (
          <div
            data-testid="value-mode"
            className="inline-flex items-center rounded-md border border-slate-300 dark:border-slate-700 overflow-hidden bg-white dark:bg-[#0e1524]"
          >
            {(['excel', 'raw'] as readonly ValueMode[]).map((mode) => (
              <button
                key={mode}
                type="button"
                onClick={() => setValueMode(mode)}
                className={`px-2 py-0.5 text-[11px] font-medium whitespace-nowrap transition-colors ${
                  valueMode === mode
                    ? 'bg-blue-600 text-white'
                    : 'text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-slate-800'
                }`}
              >
                {mode === 'excel' ? 'Excel 格式' : '原始值'}
              </button>
            ))}
          </div>
        )}

        {onFitColumns && (
          <button
            type="button"
            onClick={onFitColumns}
            title="铺满窗口宽度"
            className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded hover:bg-slate-200/80 dark:hover:bg-slate-800 text-[11px] whitespace-nowrap"
          >
            <Maximize2 className="w-3 h-3" />
            铺满
          </button>
        )}

        {onAutoSizeColumns && (
          <button
            type="button"
            onClick={onAutoSizeColumns}
            title="按内容自适应列宽"
            className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded hover:bg-slate-200/80 dark:hover:bg-slate-800 text-[11px] whitespace-nowrap"
          >
            <Columns3 className="w-3 h-3" />
            自适应
          </button>
        )}

        <div className="inline-flex items-center gap-0.5 rounded-md border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0e1524] px-1">
          <button
            type="button"
            aria-label="缩小表格字号"
            onClick={() => setTableZoom(tableZoom - 10)}
            disabled={tableZoom <= 70}
            className="p-0.5 text-slate-500 hover:text-slate-900 dark:hover:text-slate-100 disabled:opacity-40"
          >
            <Minus className="w-3 h-3" />
          </button>
          <button
            type="button"
            title="重置为 100%"
            onClick={() => setTableZoom(100)}
            className="px-1 text-[11px] tabular-nums text-slate-700 dark:text-slate-200"
          >
            {tableZoom}%
          </button>
          <button
            type="button"
            aria-label="放大表格字号"
            onClick={() => setTableZoom(tableZoom + 10)}
            disabled={tableZoom >= 160}
            className="p-0.5 text-slate-500 hover:text-slate-900 dark:hover:text-slate-100 disabled:opacity-40"
          >
            <Plus className="w-3 h-3" />
          </button>
        </div>
      </div>
    </footer>
  );
};

export default BottomStatusBar;
