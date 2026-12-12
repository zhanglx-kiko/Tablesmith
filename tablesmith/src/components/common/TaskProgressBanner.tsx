import React from 'react';
import { Loader2, XCircle } from 'lucide-react';
import { cancelTask } from '../../ipc/client';
import { useDataStore } from '../../store/useDataStore';

const TaskProgressBanner: React.FC = () => {
  const progress = useDataStore((s) => s.activeProgress);
  if (!progress) return null;

  const pct =
    typeof progress.percent === 'number'
      ? Math.max(0, Math.min(100, Math.round(progress.percent)))
      : progress.totalRows && progress.totalRows > 0
        ? Math.max(0, Math.min(100, Math.round((progress.processedRows / progress.totalRows) * 100)))
        : null;

  const handleCancel = (): void => {
    void cancelTask(progress.taskId).catch(() => false);
  };

  return (
    <div
      data-testid="task-progress-banner"
      className="fixed bottom-10 left-1/2 -translate-x-1/2 z-[85] w-80 rounded-lg border border-slate-200 dark:border-slate-700 bg-white/95 dark:bg-[#111827]/95 backdrop-blur-md shadow-lg px-3.5 py-2.5 no-print"
    >
      <div className="flex items-center justify-between gap-2 text-xs font-medium text-slate-800 dark:text-slate-100">
        <span className="inline-flex items-center gap-1.5 truncate">
          <Loader2 className="w-3.5 h-3.5 animate-spin text-blue-600 dark:text-blue-400 shrink-0" />
          <span className="truncate">{progress.message}</span>
        </span>
        <button
          type="button"
          onClick={handleCancel}
          className="inline-flex items-center gap-1 px-2 py-0.5 rounded text-[11px] font-medium text-rose-600 dark:text-rose-400 hover:bg-rose-50 dark:hover:bg-rose-950/40 shrink-0"
        >
          <XCircle className="w-3.5 h-3.5" />
          取消任务
        </button>
      </div>
      <div className="mt-2 h-1.5 w-full rounded-full bg-slate-200 dark:bg-slate-800 overflow-hidden">
        {pct !== null ? (
          <div
            className="h-full bg-blue-600 dark:bg-blue-500 transition-[width] duration-150"
            style={{ width: `${pct}%` }}
          />
        ) : (
          <div className="h-full w-1/3 bg-blue-600 dark:bg-blue-500 animate-pulse" />
        )}
      </div>
      <div className="mt-1 flex items-center justify-between text-[11px] text-slate-500 dark:text-slate-400 tabular-nums">
        <span>
          已处理 {progress.processedRows.toLocaleString('zh-CN')} 行
          {progress.totalRows ? ` / ${progress.totalRows.toLocaleString('zh-CN')} 行` : ''}
        </span>
        {pct !== null && <span>{pct}%</span>}
      </div>
    </div>
  );
};

export default TaskProgressBanner;
