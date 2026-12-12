import React from 'react';

interface FormulaBarProps {
  cellAddress: string;
  formulaText: string;
  rawValue: string;
  isEdited: boolean;
  originalValue?: string;
}

const FormulaBar: React.FC<FormulaBarProps> = ({
  cellAddress,
  formulaText,
  rawValue,
  isEdited,
  originalValue,
}) => {
  const displayContent = isEdited
    ? `当前值: ${rawValue}（原值: ${originalValue ?? ''}）`
    : formulaText
      ? formulaText
      : rawValue;

  return (
    <div className="h-8 px-3 flex items-center gap-2 border-b border-slate-200 dark:border-slate-800 bg-slate-50 dark:bg-[#111827] text-xs shrink-0 no-print">
      <span className="inline-flex items-center justify-center min-w-[48px] px-1.5 py-0.5 rounded bg-white dark:bg-[#0e1524] border border-slate-200 dark:border-slate-700 font-mono text-[11px] font-semibold text-slate-700 dark:text-slate-200 tabular-nums">
        {cellAddress || '—'}
      </span>
      <span className="font-mono italic font-semibold text-slate-400 dark:text-slate-500 select-none">
        fx
      </span>
      <input
        type="text"
        readOnly
        aria-label="单元格原始值或公式栏"
        data-testid="formula-bar-text"
        value={displayContent}
        placeholder="点击单元格查看完整原始值或公式"
        title={displayContent}
        className="flex-1 min-w-0 bg-transparent border-none outline-none font-mono text-xs text-slate-800 dark:text-slate-200 placeholder:text-slate-400 dark:placeholder:text-slate-500 placeholder:font-sans truncate select-text"
      />
    </div>
  );
};

export default FormulaBar;
