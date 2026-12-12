import React from 'react';
import { workspaceSetActive } from '../../ipc/client';
import {
  selectActiveDataset,
  useDataStore,
} from '../../store/useDataStore';

interface TopContextBarProps {
  rightSlot?: React.ReactNode;
}

const TopContextBar: React.FC<TopContextBarProps> = ({ rightSlot }) => {
  const activeDataset = useDataStore(selectActiveDataset);
  const activeDatasetIndex = useDataStore((s) => s.activeDatasetIndex);
  const activeSheetIndex = useDataStore((s) => s.activeSheetIndex);
  const setActiveSelection = useDataStore((s) => s.setActiveSelection);

  if (!activeDataset) return null;

  const handleSelectSheet = (idx: number): void => {
    setActiveSelection(activeDatasetIndex, idx);
    void workspaceSetActive(activeDatasetIndex, idx).catch(() => {});
  };

  return (
    <header className="h-11 px-3 flex items-center justify-between gap-3 border-b border-slate-200 dark:border-slate-800 bg-white dark:bg-[#0e1524] shrink-0 no-print">
      <div className="flex items-center gap-2 min-w-0 flex-1 overflow-hidden">
        <span
          className="text-xs font-semibold text-slate-800 dark:text-slate-200 truncate max-w-[200px] shrink-0"
          title={activeDataset.fileName}
        >
          {activeDataset.fileName}
        </span>
        <span className="text-slate-300 dark:text-slate-700 shrink-0">|</span>
        <div
          data-testid="sheet-tabs"
          className="flex items-center gap-1 overflow-x-auto no-scrollbar py-1"
        >
          {activeDataset.sheets.map((sheet, idx) => {
            const isActive = idx === activeSheetIndex;
            return (
              <button
                key={sheet.sheetId}
                type="button"
                onClick={() => handleSelectSheet(idx)}
                title={
                  sheet.editCount > 0 || sheet.stepCount > 0
                    ? `${sheet.name}${sheet.editCount > 0 ? ` · 已手工修改 ${sheet.editCount} 处` : ''}${sheet.stepCount > 0 ? ` · 含 ${sheet.stepCount} 步未提交加工` : ''}`
                    : sheet.name
                }
                className={`inline-flex items-center gap-1.5 px-2.5 py-1 rounded-md text-xs whitespace-nowrap transition-colors shrink-0 ${
                  isActive
                    ? 'bg-blue-50 dark:bg-blue-950/60 text-blue-700 dark:text-blue-300 font-semibold border border-blue-200 dark:border-blue-800/80'
                    : 'text-slate-600 dark:text-slate-400 hover:bg-slate-100 dark:hover:bg-slate-800/80 border border-transparent'
                }`}
              >
                <span>{sheet.name}</span>
                {sheet.editCount > 0 && (
                  <span
                    aria-hidden="true"
                    className="w-1.5 h-1.5 rounded-full bg-amber-500 shrink-0"
                  />
                )}
                {sheet.stepCount > 0 && (
                  <span
                    aria-hidden="true"
                    className="w-1.5 h-1.5 rounded-full bg-blue-500 shrink-0"
                  />
                )}
              </button>
            );
          })}
        </div>
      </div>

      {rightSlot && <div className="flex items-center gap-1.5 shrink-0">{rightSlot}</div>}
    </header>
  );
};

export default TopContextBar;
