import React, { useEffect } from 'react';
import { Clock, FileSpreadsheet, Trash2, X } from 'lucide-react';
import { useDataStore } from '../../store/useDataStore';

interface RecentHistoryModalProps {
  open: boolean;
  onClose: () => void;
}

const RecentHistoryModal: React.FC<RecentHistoryModalProps> = ({ open, onClose }) => {
  const recentHistory = useDataStore((s) => s.recentHistory);
  const clearRecentHistory = useDataStore((s) => s.clearRecentHistory);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent): void => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  }, [open, onClose]);

  if (!open) return null;

  return (
    <div
      data-modal-blocking="true"
      className="fixed inset-0 z-[78] flex items-center justify-center bg-slate-950/55 backdrop-blur-sm p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="w-full max-w-lg rounded-xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-[#111827] shadow-xl overflow-hidden">
        <div className="flex items-center justify-between px-5 py-3.5 border-b border-slate-200 dark:border-slate-800">
          <div className="flex items-center gap-2 text-sm font-semibold text-slate-900 dark:text-slate-100">
            <Clock className="w-4 h-4 text-blue-600 dark:text-blue-400" />
            <span>最近导入记录（最多保留 25 条元数据）</span>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label="关闭最近记录"
            className="p-1 rounded text-slate-400 hover:text-slate-700 dark:hover:text-slate-200"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="max-h-96 overflow-y-auto divide-y divide-slate-200 dark:divide-slate-800">
          {recentHistory.length === 0 ? (
            <div className="py-12 text-center text-sm text-slate-500 dark:text-slate-400">
              暂无历史导入记录
            </div>
          ) : (
            recentHistory.map((item) => (
              <div
                key={`${item.fileName}_${item.importedAt}`}
                className="px-5 py-3 flex items-center justify-between gap-3 text-xs"
              >
                <div className="flex items-center gap-2.5 min-w-0">
                  <FileSpreadsheet className="w-4 h-4 text-blue-600 dark:text-blue-400 shrink-0" />
                  <div className="min-w-0">
                    <div className="font-medium text-slate-900 dark:text-slate-100 truncate">
                      {item.fileName}
                    </div>
                    <div className="text-[11px] text-slate-500 dark:text-slate-400 tabular-nums">
                      {item.fileType.toUpperCase()} · {item.sheetCount} 张表 ·{' '}
                      {item.totalRows.toLocaleString('zh-CN')} 行
                    </div>
                  </div>
                </div>
                <span className="text-[11px] text-slate-400 dark:text-slate-500 tabular-nums shrink-0">
                  {new Date(item.importedAt).toLocaleString('zh-CN')}
                </span>
              </div>
            ))
          )}
        </div>

        <div className="flex items-center justify-between px-5 py-3 bg-slate-50 dark:bg-[#0e1524] border-t border-slate-200 dark:border-slate-800">
          {recentHistory.length > 0 ? (
            <button
              type="button"
              onClick={clearRecentHistory}
              className="inline-flex items-center gap-1 text-xs text-rose-600 dark:text-rose-400 hover:underline"
            >
              <Trash2 className="w-3.5 h-3.5" />
              清空记录
            </button>
          ) : (
            <span />
          )}
          <button
            type="button"
            onClick={onClose}
            className="px-3.5 py-1.5 rounded-lg text-xs font-medium bg-slate-200 dark:bg-slate-800 text-slate-800 dark:text-slate-200 hover:bg-slate-300 dark:hover:bg-slate-700"
          >
            关闭
          </button>
        </div>
      </div>
    </div>
  );
};

export default RecentHistoryModal;
