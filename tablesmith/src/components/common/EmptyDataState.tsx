import React from 'react';
import { useNavigate } from 'react-router-dom';
import { FileSpreadsheet, Upload } from 'lucide-react';

interface EmptyDataStateProps {
  title: string;
  description: string;
}

const EmptyDataState: React.FC<EmptyDataStateProps> = ({ title, description }) => {
  const navigate = useNavigate();

  return (
    <div className="h-full w-full flex items-center justify-center p-8 bg-slate-50 dark:bg-[#0b0f19]">
      <div className="max-w-md w-full rounded-xl border border-slate-200 dark:border-slate-800 bg-white dark:bg-[#0e1524] p-7 text-center">
        <div className="w-11 h-11 rounded-lg bg-blue-50 dark:bg-blue-950/50 text-blue-600 dark:text-blue-400 flex items-center justify-center mx-auto">
          <FileSpreadsheet className="w-6 h-6" />
        </div>
        <h2 className="mt-4 text-base font-semibold text-slate-900 dark:text-slate-100">{title}</h2>
        <p className="mt-1.5 text-sm text-slate-600 dark:text-slate-400 leading-relaxed">
          {description}
        </p>
        <button
          type="button"
          onClick={() => navigate('/')}
          className="mt-5 inline-flex items-center justify-center gap-1.5 px-4 py-2 rounded-lg text-sm font-medium bg-blue-600 hover:bg-blue-700 text-white transition-colors"
        >
          <Upload className="w-4 h-4" />
          前往导入文件
        </button>
      </div>
    </div>
  );
};

export default EmptyDataState;
