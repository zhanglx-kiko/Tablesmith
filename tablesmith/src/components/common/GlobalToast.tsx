import React from 'react';
import { AlertCircle, AlertTriangle, CheckCircle2, FolderOpen, Info, X } from 'lucide-react';
import { showInFolder, unpackAppError } from '../../ipc/client';
import { useDataStore } from '../../store/useDataStore';

const GlobalToast: React.FC = () => {
  const toasts = useDataStore((s) => s.toasts);
  const dismissToast = useDataStore((s) => s.dismissToast);
  const pushToast = useDataStore((s) => s.pushToast);

  if (toasts.length === 0) return null;

  const handleOpenFolder = async (path: string): Promise<void> => {
    try {
      await showInFolder(path);
    } catch (err: unknown) {
      pushToast({
        type: 'error',
        message: `无法打开文件夹：${unpackAppError(err).message}`,
        persistent: true,
      });
    }
  };

  return (
    <div
      className="fixed bottom-10 right-4 z-[90] flex flex-col gap-2 max-w-md pointer-events-none no-print"
      aria-live="polite"
    >
      {toasts.map((toast) => {
        const icon =
          toast.type === 'success' ? (
            <CheckCircle2 className="w-4 h-4 text-emerald-500 shrink-0 mt-0.5" />
          ) : toast.type === 'warning' ? (
            <AlertTriangle className="w-4 h-4 text-amber-500 shrink-0 mt-0.5" />
          ) : toast.type === 'error' ? (
            <AlertCircle className="w-4 h-4 text-rose-500 shrink-0 mt-0.5" />
          ) : (
            <Info className="w-4 h-4 text-blue-500 shrink-0 mt-0.5" />
          );

        const borderTone =
          toast.type === 'error'
            ? 'border-rose-300 dark:border-rose-700/80'
            : toast.type === 'warning'
              ? 'border-amber-300 dark:border-amber-700/80'
              : toast.type === 'success'
                ? 'border-emerald-300 dark:border-emerald-700/80'
                : 'border-slate-200 dark:border-slate-700';

        return (
          <div
            key={toast.id}
            data-testid="toast"
            data-type={toast.type}
            role={toast.type === 'error' ? 'alert' : 'status'}
            className={`pointer-events-auto flex items-start gap-2.5 px-3.5 py-2.5 rounded-lg border ${borderTone} bg-white/95 dark:bg-[#111827]/95 backdrop-blur-md shadow-lg text-[13px] text-slate-900 dark:text-slate-100`}
          >
            {icon}
            <div className="flex-1 min-w-0 leading-relaxed break-words">
              <div>{toast.message}</div>
              {toast.actionPath && (
                <button
                  type="button"
                  onClick={() => void handleOpenFolder(toast.actionPath ?? '')}
                  className="mt-1.5 inline-flex items-center gap-1 text-xs font-medium text-blue-600 dark:text-blue-400 hover:underline"
                >
                  <FolderOpen className="w-3.5 h-3.5" />
                  {toast.actionLabel ?? '在文件夹中显示'}
                </button>
              )}
            </div>
            <button
              type="button"
              onClick={() => dismissToast(toast.id)}
              aria-label="关闭提示"
              className="p-0.5 rounded text-slate-400 hover:text-slate-700 dark:hover:text-slate-200 shrink-0"
            >
              <X className="w-4 h-4" />
            </button>
          </div>
        );
      })}
    </div>
  );
};

export default GlobalToast;
