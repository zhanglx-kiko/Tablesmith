import React, { useState } from 'react';
import { History, MapPin, RotateCcw, Trash2, X } from 'lucide-react';
import type { CellEditRecord } from '../../types';
import ConfirmDialog from '../common/ConfirmDialog';

interface CellEditAuditDrawerProps {
  open: boolean;
  records: CellEditRecord[];
  onLocateCell: (rowId: number, colIdx: number) => void;
  onRestoreCell: (rowId: number, colIdx: number) => Promise<void>;
  onClearAll: () => Promise<void>;
  onClose: () => void;
}

const CellEditAuditDrawer: React.FC<CellEditAuditDrawerProps> = ({
  open,
  records,
  onLocateCell,
  onRestoreCell,
  onClearAll,
  onClose,
}) => {
  const [confirmClearOpen, setConfirmClearOpen] = useState(false);

  if (!open) return null;

  return (
    <>
      <aside
        data-testid="edit-audit-drawer"
        className="w-[360px] shrink-0 h-full flex flex-col border-l border-slate-200 dark:border-slate-800 bg-white dark:bg-[#0e1524] text-slate-900 dark:text-slate-100 no-print"
      >
        <div className="px-4 py-3 flex items-center justify-between border-b border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-[#162032] shrink-0">
          <div className="flex items-center gap-1.5 font-semibold text-sm">
            <History className="w-4 h-4 text-amber-500" />
            <span>已修改明细 ({records.length})</span>
          </div>
          <div className="flex items-center gap-1">
            {records.length > 0 && (
              <button
                type="button"
                onClick={() => setConfirmClearOpen(true)}
                className="inline-flex items-center gap-1 px-2 py-1 rounded text-xs font-medium text-rose-600 dark:text-rose-400 hover:bg-rose-50 dark:hover:bg-rose-950/40"
              >
                <Trash2 className="w-3.5 h-3.5" />
                全部还原
              </button>
            )}
            <button
              type="button"
              onClick={onClose}
              aria-label="关闭修改审计抽屉"
              className="p-1 rounded text-slate-500 hover:text-slate-900 dark:hover:text-slate-100"
            >
              <X className="w-4 h-4" />
            </button>
          </div>
        </div>

        <div className="flex-1 overflow-y-auto divide-y divide-slate-200 dark:divide-slate-800">
          {records.length === 0 ? (
            <div className="p-8 text-center text-xs text-slate-500 dark:text-slate-400">
              当前工作表暂无手工纠错记录。
            </div>
          ) : (
            records.map((rec) => (
              <div key={`${rec.rowId}_${rec.colIdx}`} className="p-3.5 space-y-1.5 text-xs">
                <div className="flex items-center justify-between gap-2">
                  <span className="font-semibold text-slate-800 dark:text-slate-200 truncate">
                    第 {rec.rowId + 1} 行 · {rec.header}
                  </span>
                  <div className="flex items-center gap-1 shrink-0">
                    <button
                      type="button"
                      onClick={() => onLocateCell(rec.rowId, rec.colIdx)}
                      className="inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded bg-slate-100 dark:bg-slate-800 hover:bg-blue-100 dark:hover:bg-blue-900/50 text-slate-700 dark:text-slate-300"
                    >
                      <MapPin className="w-3 h-3" />
                      定位
                    </button>
                    <button
                      type="button"
                      onClick={() => void onRestoreCell(rec.rowId, rec.colIdx)}
                      className="inline-flex items-center gap-0.5 px-1.5 py-0.5 rounded bg-amber-50 dark:bg-amber-950/40 hover:bg-amber-100 dark:hover:bg-amber-900/50 text-amber-700 dark:text-amber-300"
                    >
                      <RotateCcw className="w-3 h-3" />
                      还原
                    </button>
                  </div>
                </div>
                <div className="rounded bg-slate-50 dark:bg-[#0b0f19] border border-slate-200 dark:border-slate-800 px-2.5 py-1.5 font-mono text-[11px] space-y-0.5 break-all">
                  <div className="text-slate-400 dark:text-slate-500 line-through">
                    {rec.originalValue || '(空)'}
                  </div>
                  <div className="text-amber-700 dark:text-amber-300 font-medium">
                    {rec.currentValue || '(空)'}
                  </div>
                </div>
              </div>
            ))
          )}
        </div>
      </aside>

      <ConfirmDialog
        open={confirmClearOpen}
        title="全部还原手工纠错？"
        description={`确定将当前工作表中的 ${records.length} 处手工修改全部还原为导入时的原始值（并恢复原有格式与公式标记）吗？此操作无法撤销。`}
        confirmLabel="全部还原"
        danger
        onConfirm={() => {
          setConfirmClearOpen(false);
          void onClearAll();
        }}
        onCancel={() => setConfirmClearOpen(false)}
      />
    </>
  );
};

export default CellEditAuditDrawer;
