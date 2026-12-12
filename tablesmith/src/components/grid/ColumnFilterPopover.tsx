import React, { useEffect, useState } from 'react';
import { Check, Loader2, Search, X } from 'lucide-react';
import { queryColumnDistinctValues } from '../../ipc/client';
import { createTaskId } from '../../ipc/progress';
import type { ColumnFilterSpec, ColumnProfile, FilterOperator, ValueMode } from '../../types';

interface ColumnFilterPopoverProps {
  sheetId: string;
  colIdx: number;
  headerName: string;
  profile: ColumnProfile;
  valueMode: ValueMode;
  useWorkingSteps?: boolean;
  anchorRect: { top: number; left: number };
  existingFilter?: ColumnFilterSpec;
  onApply: (spec: ColumnFilterSpec | null) => void;
  onClose: () => void;
}

const OPERATORS: ReadonlyArray<{ value: FilterOperator; label: string; needsValue: boolean }> = [
  { value: 'contains', label: '包含', needsValue: true },
  { value: 'not_contains', label: '不包含', needsValue: true },
  { value: 'eq', label: '等于', needsValue: true },
  { value: 'neq', label: '不等于', needsValue: true },
  { value: 'gt', label: '大于', needsValue: true },
  { value: 'gte', label: '大于等于', needsValue: true },
  { value: 'lt', label: '小于', needsValue: true },
  { value: 'lte', label: '小于等于', needsValue: true },
  { value: 'is_empty', label: '为空', needsValue: false },
  { value: 'not_empty', label: '不为空', needsValue: false },
];

const ColumnFilterPopover: React.FC<ColumnFilterPopoverProps> = ({
  sheetId,
  colIdx,
  headerName,
  profile,
  valueMode,
  useWorkingSteps,
  anchorRect,
  existingFilter,
  onApply,
  onClose,
}) => {
  const [tab, setTab] = useState<'values' | 'condition'>(
    existingFilter?.op ? 'condition' : 'values',
  );
  const [search, setSearch] = useState('');
  const [loading, setLoading] = useState(false);
  const [values, setValues] = useState<string[]>([]);
  const [totalDistinct, setTotalDistinct] = useState(0);
  const [truncated, setTruncated] = useState(false);
  const [selected, setSelected] = useState<Set<string>>(
    () => new Set(existingFilter?.selectedValues ?? []),
  );
  const [hasExplicitSelection, setHasExplicitSelection] = useState(
    Boolean(existingFilter?.selectedValues),
  );
  const [op, setOp] = useState<FilterOperator>(existingFilter?.op ?? 'contains');
  const [condValue, setCondValue] = useState(existingFilter?.value ?? '');

  useEffect(() => {
    let active = true;
    const timer = window.setTimeout(() => {
      setLoading(true);
      void queryColumnDistinctValues({
        sheetId,
        colIdx,
        search: search.trim() || undefined,
        limit: 200,
        valueMode,
        useWorkingSteps,
        taskId: createTaskId('distinct'),
      })
        .then((res) => {
          if (!active) return;
          setValues(res.values);
          setTotalDistinct(res.totalDistinct);
          setTruncated(res.truncated);
          if (!hasExplicitSelection) {
            setSelected(new Set(res.values));
          }
        })
        .catch(() => {
          if (active) setValues([]);
        })
        .finally(() => {
          if (active) setLoading(false);
        });
    }, 120);

    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [sheetId, colIdx, search, valueMode, useWorkingSteps, hasExplicitSelection]);

  const toggleVal = (v: string): void => {
    setHasExplicitSelection(true);
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(v)) next.delete(v);
      else next.add(v);
      return next;
    });
  };

  const selectAllVisible = (): void => {
    setHasExplicitSelection(true);
    setSelected(new Set(values));
  };

  const clearSelection = (): void => {
    setHasExplicitSelection(true);
    setSelected(new Set());
  };

  const handleConfirm = (): void => {
    if (tab === 'values') {
      if (!hasExplicitSelection || (selected.size === values.length && !search.trim() && !truncated)) {
        onApply(null);
      } else {
        onApply({
          colIdx,
          kind: profile,
          selectedValues: Array.from(selected),
        });
      }
    } else {
      const opMeta = OPERATORS.find((o) => o.value === op);
      if (opMeta?.needsValue && condValue === '') {
        onApply(null);
      } else {
        onApply({
          colIdx,
          kind: profile,
          op,
          value: opMeta?.needsValue ? condValue : undefined,
        });
      }
    }
    onClose();
  };

  const clampedLeft = Math.max(12, Math.min(anchorRect.left, window.innerWidth - 310));
  const clampedTop = Math.max(12, Math.min(anchorRect.top, window.innerHeight - 390));

  return (
    <div
      className="fixed inset-0 z-[75]"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        data-testid="column-filter-popover"
        style={{ top: clampedTop, left: clampedLeft }}
        className="fixed w-72 rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#111827] shadow-xl text-xs overflow-hidden"
      >
        <div className="flex items-center justify-between px-3 py-2 border-b border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-[#162032]">
          <span className="font-semibold text-slate-800 dark:text-slate-100 truncate">
            筛选：{headerName}
          </span>
          <button
            type="button"
            onClick={onClose}
            aria-label="关闭筛选浮层"
            className="p-0.5 rounded text-slate-400 hover:text-slate-700 dark:hover:text-slate-200"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        </div>

        {/* Mode tabs */}
        <div className="grid grid-cols-2 border-b border-slate-200 dark:border-slate-800">
          <button
            type="button"
            onClick={() => setTab('values')}
            className={`py-1.5 font-medium transition-colors ${
              tab === 'values'
                ? 'text-blue-600 dark:text-blue-400 border-b-2 border-blue-600 dark:border-blue-400'
                : 'text-slate-500 dark:text-slate-400'
            }`}
          >
            按值多选
          </button>
          <button
            type="button"
            onClick={() => setTab('condition')}
            className={`py-1.5 font-medium transition-colors ${
              tab === 'condition'
                ? 'text-blue-600 dark:text-blue-400 border-b-2 border-blue-600 dark:border-blue-400'
                : 'text-slate-500 dark:text-slate-400'
            }`}
          >
            按条件筛选
          </button>
        </div>

        {tab === 'values' ? (
          <div className="p-2.5 space-y-2">
            <div className="ts-search-input-wrap relative flex items-center">
              <Search className="w-3.5 h-3.5 text-slate-400 absolute left-2 pointer-events-none" />
              <input
                type="text"
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                placeholder="搜索候选取值…"
                className="w-full py-1 pr-2 rounded border border-slate-300 dark:border-slate-700 bg-slate-50 dark:bg-[#0b0f19] text-slate-900 dark:text-slate-100 focus:outline-none focus:ring-1 focus:ring-blue-500"
              />
            </div>

            <div className="flex items-center justify-between text-[11px] text-slate-500 dark:text-slate-400">
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  onClick={selectAllVisible}
                  className="text-blue-600 dark:text-blue-400 hover:underline"
                >
                  全选
                </button>
                <button
                  type="button"
                  onClick={clearSelection}
                  className="text-slate-600 dark:text-slate-300 hover:underline"
                >
                  全不选
                </button>
              </div>
              <span className="tabular-nums">共 {totalDistinct.toLocaleString('zh-CN')} 项</span>
            </div>

            <div className="h-44 overflow-y-auto rounded border border-slate-200 dark:border-slate-800 bg-slate-50/50 dark:bg-[#0b0f19] p-1 space-y-0.5">
              {loading ? (
                <div className="h-full flex items-center justify-center text-slate-400 gap-1.5">
                  <Loader2 className="w-3.5 h-3.5 animate-spin" />
                  <span>加载候选项…</span>
                </div>
              ) : values.length === 0 ? (
                <div className="h-full flex items-center justify-center text-slate-400">
                  无匹配值
                </div>
              ) : (
                values.map((val) => {
                  const checked = selected.has(val);
                  return (
                    <button
                      key={val}
                      type="button"
                      onClick={() => toggleVal(val)}
                      className="w-full flex items-center gap-2 px-1.5 py-1 rounded hover:bg-slate-200/70 dark:hover:bg-slate-800 text-left"
                    >
                      <span
                        className={`w-3.5 h-3.5 rounded border flex items-center justify-center shrink-0 ${
                          checked
                            ? 'bg-blue-600 border-blue-600 text-white'
                            : 'border-slate-300 dark:border-slate-600 bg-white dark:bg-[#111827]'
                        }`}
                      >
                        {checked && <Check className="w-2.5 h-2.5" />}
                      </span>
                      <span className="truncate text-slate-800 dark:text-slate-200">
                        {val === '' ? '(空白)' : val}
                      </span>
                    </button>
                  );
                })
              )}
            </div>

            {truncated && (
              <div className="text-[11px] text-amber-600 dark:text-amber-400">
                唯一值较多，已显示前 {values.length} 项；可输入关键词实时检索后端全量值。
              </div>
            )}
          </div>
        ) : (
          <div className="p-3 space-y-2.5">
            <div>
              <label className="block text-[11px] text-slate-500 dark:text-slate-400 mb-1">
                比较运算（列类型：{profile === 'number' ? '数值' : profile === 'date' ? '日期' : '文本'}）
              </label>
              <select
                value={op}
                onChange={(e) => setOp(e.target.value as FilterOperator)}
                className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19] text-slate-900 dark:text-slate-100"
              >
                {OPERATORS.map((o) => (
                  <option key={o.value} value={o.value}>
                    {o.label}
                  </option>
                ))}
              </select>
            </div>
            {op !== 'is_empty' && op !== 'not_empty' && (
              <div>
                <label className="block text-[11px] text-slate-500 dark:text-slate-400 mb-1">
                  目标值
                </label>
                <input
                  type="text"
                  value={condValue}
                  onChange={(e) => setCondValue(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') handleConfirm();
                  }}
                  placeholder="输入比较值…"
                  className="w-full px-2 py-1.5 rounded border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19] text-slate-900 dark:text-slate-100 focus:outline-none focus:ring-1 focus:ring-blue-500"
                />
              </div>
            )}
          </div>
        )}

        <div className="flex items-center justify-between px-3 py-2 border-t border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-[#0e1524]">
          <button
            type="button"
            onClick={() => {
              onApply(null);
              onClose();
            }}
            className="text-slate-600 dark:text-slate-300 hover:text-rose-600 dark:hover:text-rose-400"
          >
            清除此列筛选
          </button>
          <button
            type="button"
            onClick={handleConfirm}
            className="px-3 py-1 rounded bg-blue-600 hover:bg-blue-700 text-white font-medium"
          >
            应用筛选
          </button>
        </div>
      </div>
    </div>
  );
};

export default ColumnFilterPopover;
