import React, { useEffect, useRef } from 'react';
import { ChevronDown, ChevronUp, Search, X } from 'lucide-react';

interface FloatingSearchBarProps {
  open: boolean;
  query: string;
  headers: string[];
  colIdx: number | undefined;
  caseSensitive: boolean;
  exact: boolean;
  matchRaw: boolean;
  hasDisplay: boolean;
  totalMatches: number;
  currentHitIndex: number;
  searching: boolean;
  onQueryChange: (q: string) => void;
  onColIdxChange: (colIdx: number | undefined) => void;
  onToggleCase: () => void;
  onToggleExact: () => void;
  onToggleMatchRaw: () => void;
  onPrev: () => void;
  onNext: () => void;
  onClose: () => void;
}

const FloatingSearchBar: React.FC<FloatingSearchBarProps> = ({
  open,
  query,
  headers,
  colIdx,
  caseSensitive,
  exact,
  matchRaw,
  hasDisplay,
  totalMatches,
  currentHitIndex,
  searching,
  onQueryChange,
  onColIdxChange,
  onToggleCase,
  onToggleExact,
  onToggleMatchRaw,
  onPrev,
  onNext,
  onClose,
}) => {
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (open) {
      inputRef.current?.focus();
      inputRef.current?.select();
    }
  }, [open]);

  if (!open) return null;

  return (
    <div
      data-testid="floating-search-bar"
      className="absolute top-2 right-4 z-40 flex flex-wrap items-center gap-1.5 px-2.5 py-2 rounded-lg border border-slate-300 dark:border-slate-700 bg-white/95 dark:bg-[#111827]/95 backdrop-blur-md shadow-lg text-xs"
    >
      <div className="relative flex items-center">
        <Search className="w-3.5 h-3.5 text-slate-400 absolute left-2 pointer-events-none" />
        <input
          ref={inputRef}
          type="text"
          value={query}
          onChange={(e) => onQueryChange(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') {
              e.preventDefault();
              if (e.shiftKey) onPrev();
              else onNext();
            } else if (e.key === 'Escape') {
              e.preventDefault();
              e.stopPropagation();
              onClose();
            }
          }}
          placeholder="搜索单元格内容…"
          aria-label="表内搜索关键词"
          className="w-48 pl-7 pr-2 py-1 rounded border border-slate-300 dark:border-slate-700 bg-slate-50 dark:bg-[#0b0f19] text-slate-900 dark:text-slate-100 focus:outline-none focus:ring-1 focus:ring-blue-500"
        />
      </div>

      <select
        aria-label="搜索列范围"
        value={colIdx === undefined ? '__ALL__' : String(colIdx)}
        onChange={(e) => {
          const val = e.target.value;
          onColIdxChange(val === '__ALL__' ? undefined : Number(val));
        }}
        className="max-w-[120px] px-1.5 py-1 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19] text-slate-800 dark:text-slate-200"
      >
        <option value="__ALL__">全部列</option>
        {headers.map((h, i) => (
          <option key={i} value={String(i)}>
            {h}
          </option>
        ))}
      </select>

      <button
        type="button"
        title="区分大小写"
        aria-pressed={caseSensitive}
        onClick={onToggleCase}
        className={`px-1.5 py-1 rounded border font-mono font-semibold ${
          caseSensitive
            ? 'bg-blue-600 text-white border-blue-600'
            : 'border-slate-300 dark:border-slate-700 text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-slate-800'
        }`}
      >
        Aa
      </button>

      <button
        type="button"
        title="全单元格精确匹配"
        aria-pressed={exact}
        onClick={onToggleExact}
        className={`px-1.5 py-1 rounded border whitespace-nowrap ${
          exact
            ? 'bg-blue-600 text-white border-blue-600'
            : 'border-slate-300 dark:border-slate-700 text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-slate-800'
        }`}
      >
        精确
      </button>

      {hasDisplay && (
        <button
          type="button"
          title="按完整原始值匹配（而非 Excel 格式显示文本）"
          aria-pressed={matchRaw}
          onClick={onToggleMatchRaw}
          className={`px-1.5 py-1 rounded border whitespace-nowrap ${
            matchRaw
              ? 'bg-blue-600 text-white border-blue-600'
              : 'border-slate-300 dark:border-slate-700 text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-slate-800'
          }`}
        >
          按原始值
        </button>
      )}

      <span className="px-1.5 text-[11px] text-slate-500 dark:text-slate-400 tabular-nums whitespace-nowrap">
        {searching
          ? '搜索中…'
          : totalMatches > 0
            ? `${currentHitIndex + 1} / ${totalMatches.toLocaleString('zh-CN')}`
            : query.trim()
              ? '0 命中'
              : ''}
      </span>

      <button
        type="button"
        aria-label="上一处匹配"
        disabled={totalMatches === 0}
        onClick={onPrev}
        className="p-1 rounded hover:bg-slate-100 dark:hover:bg-slate-800 text-slate-600 dark:text-slate-300 disabled:opacity-40"
      >
        <ChevronUp className="w-3.5 h-3.5" />
      </button>
      <button
        type="button"
        aria-label="下一处匹配"
        disabled={totalMatches === 0}
        onClick={onNext}
        className="p-1 rounded hover:bg-slate-100 dark:hover:bg-slate-800 text-slate-600 dark:text-slate-300 disabled:opacity-40"
      >
        <ChevronDown className="w-3.5 h-3.5" />
      </button>
      <button
        type="button"
        aria-label="关闭搜索条"
        onClick={onClose}
        className="p-1 rounded hover:bg-slate-100 dark:hover:bg-slate-800 text-slate-500 hover:text-slate-800 dark:hover:text-slate-100"
      >
        <X className="w-3.5 h-3.5" />
      </button>
    </div>
  );
};

export default FloatingSearchBar;
