import React, { useEffect, useState } from 'react';
import { AlertTriangle, Download, FolderOpen, X } from 'lucide-react';
import { exportDataset, pickExportDir, unpackAppError } from '../../ipc/client';
import { createTaskId } from '../../ipc/progress';
import { useDataStore } from '../../store/useDataStore';
import type { ExportFormat, ExportOptions, ValueMode } from '../../types';

interface ExportModalProps {
  open: boolean;
  sheetIds: string[];
  defaultBaseName: string;
  format: ExportFormat;
  options: ExportOptions;
  hasDisplay: boolean;
  useWorkingSteps?: boolean;
  onClose: () => void;
}

function stripTrailingExt(name: string, ext: string): string {
  const lower = name.trim();
  const suffix = `.${ext.toLowerCase()}`;
  return lower.toLowerCase().endsWith(suffix) ? lower.slice(0, -suffix.length) : lower;
}

function joinExportPath(dir: string, fileName: string): string {
  const cleanDir = dir.replace(/[/\\]+$/, '');
  const sep = cleanDir.includes('\\') ? '\\' : '/';
  return `${cleanDir}${sep}${fileName}`;
}

const ExportModal: React.FC<ExportModalProps> = ({
  open,
  sheetIds,
  defaultBaseName,
  format,
  options,
  hasDisplay,
  useWorkingSteps,
  onClose,
}) => {
  const lastExportDir = useDataStore((s) => s.lastExportDir);
  const setLastExportDir = useDataStore((s) => s.setLastExportDir);
  const setActiveProgress = useDataStore((s) => s.setActiveProgress);
  const pushToast = useDataStore((s) => s.pushToast);

  const [fileNameInput, setFileNameInput] = useState(defaultBaseName);
  const [valueMode, setValueMode] = useState<ValueMode>('raw');
  const [submitting, setSubmitting] = useState(false);

  useEffect(() => {
    if (open) {
      setFileNameInput(stripTrailingExt(defaultBaseName, format));
      setValueMode('raw');
    }
  }, [open, defaultBaseName, format]);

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

  const handlePickDir = async (): Promise<string | null> => {
    try {
      const res = await pickExportDir();
      if (res.dirPath) {
        setLastExportDir(res.dirPath);
        return res.dirPath;
      }
      return null;
    } catch (err: unknown) {
      pushToast({
        type: 'error',
        message: `选择导出目录失败：${unpackAppError(err).message}`,
        persistent: true,
      });
      return null;
    }
  };

  const handleSubmit = async (e: React.FormEvent): Promise<void> => {
    e.preventDefault();
    if (submitting || sheetIds.length === 0) return;

    let targetDir = lastExportDir;
    if (!targetDir) {
      const picked = await handlePickDir();
      if (!picked) return;
      targetDir = picked;
    }

    const base = stripTrailingExt(fileNameInput, format) || 'export';
    const fullPath = joinExportPath(targetDir, `${base}.${format}`);
    const taskId = createTaskId('export');

    setSubmitting(true);
    try {
      const res = await exportDataset({
        sheetIds,
        format,
        targetPath: fullPath,
        valueMode: hasDisplay ? valueMode : 'raw',
        options,
        useWorkingSteps,
        taskId,
        onProgress: (p) => setActiveProgress(p),
      });
      pushToast({
        type: 'success',
        message: `已导出：${res.savedPath}`,
        actionLabel: '在文件夹中显示',
        actionPath: res.savedPath,
      });
      onClose();
    } catch (err: unknown) {
      const appErr = unpackAppError(err);
      if (appErr.code !== 'CANCELLED') {
        pushToast({
          type: 'error',
          message: `导出失败：${appErr.message}`,
          persistent: true,
        });
      }
    } finally {
      setSubmitting(false);
      setActiveProgress(null);
    }
  };

  return (
    <div
      data-modal-blocking="true"
      className="fixed inset-0 z-[78] flex items-center justify-center bg-slate-950/55 backdrop-blur-sm p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !submitting) onClose();
      }}
    >
      <form
        onSubmit={(e) => void handleSubmit(e)}
        className="w-full max-w-md rounded-xl border border-slate-200 dark:border-slate-700 bg-white dark:bg-[#111827] shadow-xl overflow-hidden"
      >
        <div className="flex items-center justify-between px-5 py-3.5 border-b border-slate-200 dark:border-slate-800">
          <div className="flex items-center gap-2 text-sm font-semibold text-slate-900 dark:text-slate-100">
            <Download className="w-4 h-4 text-blue-600 dark:text-blue-400" />
            <span>导出为 .{format.toUpperCase()}</span>
          </div>
          <button
            type="button"
            onClick={onClose}
            disabled={submitting}
            aria-label="关闭导出弹窗"
            className="p-1 rounded text-slate-400 hover:text-slate-700 dark:hover:text-slate-200"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        <div className="p-5 space-y-4 text-xs">
          <div>
            <label className="block font-medium text-slate-700 dark:text-slate-300 mb-1.5">
              文件名（自动补全 .{format} 并防覆盖递增）
            </label>
            <div className="flex items-center gap-1.5">
              <input
                type="text"
                value={fileNameInput}
                onChange={(e) => setFileNameInput(e.target.value)}
                required
                className="flex-1 px-2.5 py-1.5 rounded-lg border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0b0f19] text-slate-900 dark:text-slate-100 focus:outline-none focus:ring-1 focus:ring-blue-500"
              />
              <span className="text-slate-500 dark:text-slate-400 font-mono">.{format}</span>
            </div>
          </div>

          <div>
            <div className="flex items-center justify-between mb-1.5">
              <label className="font-medium text-slate-700 dark:text-slate-300">目标目录</label>
              <button
                type="button"
                onClick={() => void handlePickDir()}
                className="inline-flex items-center gap-1 text-blue-600 dark:text-blue-400 hover:underline"
              >
                <FolderOpen className="w-3.5 h-3.5" />
                更改目录
              </button>
            </div>
            <div className="px-2.5 py-1.5 rounded-lg border border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-[#0b0f19] text-slate-600 dark:text-slate-300 font-mono text-[11px] break-all">
              {lastExportDir || '未选择目录（点击导出时选择受信任本地目录）'}
            </div>
          </div>

          {hasDisplay && (
            <div data-testid="export-content" className="space-y-2">
              <div className="font-medium text-slate-700 dark:text-slate-300">导出数值内容</div>
              <label className="flex items-start gap-2 p-2 rounded-lg border border-slate-200 dark:border-slate-800 cursor-pointer hover:bg-slate-50 dark:hover:bg-slate-800/60">
                <input
                  type="radio"
                  name="export-value-mode"
                  value="raw"
                  checked={valueMode === 'raw'}
                  onChange={() => setValueMode('raw')}
                  className="mt-0.5"
                />
                <div>
                  <div className="font-medium text-slate-900 dark:text-slate-100">
                    完整原始值（推荐）
                  </div>
                  <div className="text-[11px] text-slate-500 dark:text-slate-400">
                    保留完整数值精度、前导零与无损往返语义
                  </div>
                </div>
              </label>
              <label className="flex items-start gap-2 p-2 rounded-lg border border-slate-200 dark:border-slate-800 cursor-pointer hover:bg-slate-50 dark:hover:bg-slate-800/60">
                <input
                  type="radio"
                  name="export-value-mode"
                  value="excel"
                  checked={valueMode === 'excel'}
                  onChange={() => setValueMode('excel')}
                  className="mt-0.5"
                />
                <div>
                  <div className="font-medium text-slate-900 dark:text-slate-100">
                    Excel 格式文本
                  </div>
                  <div className="text-[11px] text-slate-500 dark:text-slate-400">
                    输出货币符号、千分位与百分比等显示字符串
                  </div>
                </div>
              </label>
              {valueMode === 'excel' && (
                <div className="flex items-start gap-2 p-2.5 rounded-lg bg-amber-50 dark:bg-amber-950/40 border border-amber-200 dark:border-amber-800/70 text-[11px] text-amber-800 dark:text-amber-300">
                  <AlertTriangle className="w-4 h-4 shrink-0 mt-0.5" />
                  <span>
                    Excel 格式文本会写入千分位/货币符号等格式化文本，将舍入小数尾数且不再作为原生数值导入。
                  </span>
                </div>
              )}
            </div>
          )}
        </div>

        <div className="flex items-center justify-end gap-2 px-5 py-3 bg-slate-50 dark:bg-[#0e1524] border-t border-slate-200 dark:border-slate-800">
          <button
            type="button"
            disabled={submitting}
            onClick={onClose}
            className="px-3.5 py-1.5 rounded-lg text-xs font-medium border border-slate-300 dark:border-slate-700 text-slate-700 dark:text-slate-200 hover:bg-slate-100 dark:hover:bg-slate-800"
          >
            取消
          </button>
          <button
            type="submit"
            disabled={submitting}
            className="px-4 py-1.5 rounded-lg text-xs font-medium bg-blue-600 hover:bg-blue-700 text-white disabled:opacity-50"
          >
            {submitting ? '导出中…' : '导出'}
          </button>
        </div>
      </form>
    </div>
  );
};

export default ExportModal;
