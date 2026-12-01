import React from 'react';
import { useNavigate } from 'react-router-dom';
import { UploadCloud } from 'lucide-react';

interface EmptyDataStateProps {
  icon: React.ReactNode;
  title: string;
  description: string;
}

/**
 * Shared empty-state view for secondary tabs when no file has been loaded yet,
 * giving users a direct one-click path back to the import workspace.
 */
const EmptyDataState: React.FC<EmptyDataStateProps> = ({ icon, title, description }) => {
  const navigate = useNavigate();

  return (
    <div className="flex h-full flex-col items-center justify-center p-8 text-center">
      <div className="mb-3 text-gray-300 dark:text-gray-600">{icon}</div>
      <h3 className="text-base font-semibold text-gray-700 dark:text-gray-200">{title}</h3>
      <p className="mt-1 text-xs text-gray-500 dark:text-gray-400">{description}</p>
      <button
        type="button"
        onClick={() => navigate('/')}
        className="mt-4 inline-flex items-center gap-1.5 rounded-lg bg-blue-600 px-4 py-2 text-xs font-semibold text-white shadow-xs transition hover:bg-blue-700 active:scale-95 cursor-pointer"
      >
        <UploadCloud size={14} />
        前往导入文件
      </button>
    </div>
  );
};

export default EmptyDataState;
