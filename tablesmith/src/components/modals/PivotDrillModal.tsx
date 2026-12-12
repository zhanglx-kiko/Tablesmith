import React, { useEffect, useState } from 'react';
import { Save, Table2, X } from 'lucide-react';
import { closeTempSheet, saveResultAsSheet, unpackAppError } from '../../ipc/client';
import { selectActiveDataset, useDataStore } from '../../store/useDataStore';
import type { SheetMeta } from '../../types';
import VirtualDataGrid from '../grid/VirtualDataGrid';

interface PivotDrillModalProps {
  open: boolean;
  label: string;
  resultSheet: SheetMeta | null;
  onClose: () => void;
}

const PivotDrillModal: React.FC<PivotDrillModalProps> = ({
  open,
  label,
  resultSheet,
  onClose,
}) => {
  const activeDataset = useDataStore(selectActiveDataset);
  const appendSheetToDataset = useDataStore((s) => s.appendSheetToDataset);
  const valueMode = useDataStore((s) => s.valueMode);
  const pushToast = useDataStore((s) => s.pushToast);
  const [saving, setSaving] = useState(false);

  const handleClose = (): void => {
    if (resultSheet) {
      void closeTempSheet(resultSheet.sheetId).catch(() => {});
    }
    onClose();
  };

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent): void => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        handleClose();
      }
    };
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, resultSheet]);

  if (!open || !resultSheet) return null;

  const handleSaveSheet = async (): Promise<void> => {
    if (!activeDataset || saving) return;
    setSaving(true);
    try {
      const safeName = `明细_${label}`.slice(0, 31);
      const res = await saveResultAsSheet({
        source: { kind: 'temp', tempSheetId: resultSheet.sheetId },
        targetDatasetId: activeDataset.datasetId,
        sheetName: safeName,
      });
      appendSheetToDataset(activeDataset.datasetId, res.newSheetMeta, false);
      pushToast({
        type: 'success',
        message: `已将 ${resultSheet.rowCount.toLocaleString('zh-CN')} 行下钻明细另存为工作表「${res.newSheetMeta.name}」`,
      });
      handleClose();
    } catch (err: unknown) {
      pushToast({
        type: 'error',
        message: `保存明细失败：${unpackAppError(err).message}`,
        persistent: true,
      });
    } finally {
      setSaving(false);
    }
  };

  return (
    <div
      data-testid="pivot-detail"
      data-modal-blocking="true"
      className="fixed inset-0 z-[78] flex items-center justify-center bg-slate-950/60 backdrop-blur-sm p-6"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) handleClose();
      }}
    >
      <div className="w-full max-w-6xl h-[82vh] flex flex-col rounded-xl border border-slate-300 dark:border-slate-700 bg-white dark:bg-[#0e1524] shadow-2xl overflow-hidden">
        <div className="px-4 py-3 flex items-center justify-between gap-3 border-b border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-[#162032] shrink-0">
          <div className="flex items-center gap-2 min-w-0">
            <Table2 className="w-4 h-4 text-blue-600 dark:text-blue-400 shrink-0" />
            <div className="min-w-0">
              <div
                id="pivot-detail-title"
                className="text-sm font-semibold text-slate-900 dark:text-slate-100 truncate"
              >
                透视源明细下钻：{label}
              </div>
              <div
                data-testid="pivot-detail-summary"
                className="text-xs text-slate-500 dark:text-slate-400 tabular-nums"
              >
                命中 {resultSheet.rowCount.toLocaleString('zh-CN')} 行源记录 ·{' '}
                {resultSheet.headers.length} 列
              </div>
            </div>
          </div>

          <div className="flex items-center gap-2 shrink-0">
            <button
              type="button"
              disabled={saving || !activeDataset}
              onClick={() => void handleSaveSheet()}
              className="inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium bg-blue-600 hover:bg-blue-700 text-white disabled:opacity-50"
            >
              <Save className="w-3.5 h-3.5" />
              {saving ? '保存中…' : '另存为新工作表'}
            </button>
            <button
              type="button"
              onClick={handleClose}
              aria-label="关闭明细弹窗"
              className="p-1.5 rounded-lg text-slate-500 hover:text-slate-900 dark:hover:text-slate-100 hover:bg-slate-200/70 dark:hover:bg-slate-800"
            >
              <X className="w-4 h-4" />
            </button>
          </div>
        </div>

        <div className="flex-1 min-h-0">
          <VirtualDataGrid sheet={resultSheet} valueMode={valueMode} />
        </div>
      </div>
    </div>
  );
};

export default PivotDrillModal;
