import React, { Suspense, lazy, useEffect, useMemo, useState } from 'react';
import { Route, Routes, useLocation } from 'react-router-dom';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWebview } from '@tauri-apps/api/webview';
import { Loader2, Upload } from 'lucide-react';
import GlobalToast from './components/common/GlobalToast';
import TaskProgressBanner from './components/common/TaskProgressBanner';
import Sidebar from './components/layout/Sidebar';
import RecentHistoryModal from './components/modals/RecentHistoryModal';
import { useFileImport } from './hooks/useFileImport';
import { useGlobalShortcuts } from './hooks/useGlobalShortcuts';
import { useWorkspaceInit } from './hooks/useWorkspaceInit';
import { selectEffectiveDark, useDataStore } from './store/useDataStore';
import { TRUSTED_FILES_DROPPED_EVENT, type TrustedFilesDroppedPayload } from './types/ipc';
import DataSourceView from './views/DataSourceView';

const ConvertView = lazy(() => import('./views/ConvertView'));
const ChartView = lazy(() => import('./views/ChartView'));
const ProcessView = lazy(() => import('./views/ProcessView'));
const ReportView = lazy(() => import('./views/ReportView'));

const ViewFallback: React.FC = () => (
  <div className="h-full w-full flex items-center justify-center bg-slate-50 dark:bg-[#0b0f19] text-xs text-slate-500 dark:text-slate-400 gap-2">
    <Loader2 className="w-4 h-4 animate-spin text-blue-600 dark:text-blue-400" />
    <span>正在加载工作台…</span>
  </div>
);

const App: React.FC = () => {
  useWorkspaceInit();

  const location = useLocation();
  const isDark = useDataStore(selectEffectiveDark);
  const pushToast = useDataStore((s) => s.pushToast);
  const { importFilePaths, pickAndImportFiles } = useFileImport();

  const [dragging, setDragging] = useState(false);
  const [recentOpen, setRecentOpen] = useState(false);

  // Use native WebView drag events ONLY for drop-zone visual feedback; actual file import
  // runs strictly upon `tablesmith://files-dropped` emitted by Rust AFTER `AuthorizedReadRegistry` registration.
  useEffect(() => {
    let unlistenHover: (() => void) | null = null;
    let unlistenDropped: (() => void) | null = null;
    let active = true;

    void getCurrentWebview()
      .onDragDropEvent((event) => {
        if (!active) return;
        const payload = event.payload;
        if (payload.type === 'enter' || payload.type === 'over') {
          setDragging(true);
        } else if (payload.type === 'leave' || payload.type === 'drop') {
          setDragging(false);
        }
      })
      .then((fn) => {
        if (active) unlistenHover = fn;
        else fn();
      })
      .catch(() => {
        // desktop webview drag-drop hover subscription
      });

    void listen<TrustedFilesDroppedPayload>(TRUSTED_FILES_DROPPED_EVENT, (event) => {
      if (!active) return;
      setDragging(false);
      for (const errMsg of event.payload.errors) {
        pushToast({
          type: 'error',
          message: `拖放文件未通过安全核验：${errMsg}`,
          persistent: true,
        });
      }
      if (event.payload.paths.length > 0) {
        void importFilePaths(event.payload.paths);
      }
    })
      .then((fn) => {
        if (active) unlistenDropped = fn;
        else fn();
      })
      .catch(() => {
        // desktop event listener subscription
      });

    return () => {
      active = false;
      if (unlistenHover) unlistenHover();
      if (unlistenDropped) unlistenDropped();
    };
  }, [importFilePaths, pushToast]);

  const globalShortcutHandlers = useMemo(
    () => ({
      onOpenFile: () => {
        void pickAndImportFiles();
      },
      onEscape: () => {
        if (recentOpen) {
          setRecentOpen(false);
          return true;
        }
        return false;
      },
      hasBlockingModal: () => Boolean(document.querySelector('[data-modal-blocking="true"]')),
    }),
    [pickAndImportFiles, recentOpen],
  );

  useGlobalShortcuts(globalShortcutHandlers);

  return (
    <div
      data-dragging={dragging ? 'true' : undefined}
      className={`flex h-screen w-screen overflow-hidden ${
        isDark ? 'dark bg-[#0b0f19] text-slate-100' : 'bg-slate-50 text-slate-900'
      }`}
    >
      <GlobalToast />
      <TaskProgressBanner />

      <Sidebar onOpenRecentHistory={() => setRecentOpen(true)} />

      <main
        data-route={location.pathname}
        className="flex-1 min-w-0 h-full overflow-hidden bg-slate-50 dark:bg-[#0b0f19] text-slate-900 dark:text-slate-100 relative"
      >
        <Suspense fallback={<ViewFallback />}>
          <Routes>
            <Route path="/" element={<DataSourceView />} />
            <Route path="/convert" element={<ConvertView />} />
            <Route path="/chart" element={<ChartView />} />
            <Route path="/process" element={<ProcessView />} />
            <Route path="/report" element={<ReportView />} />
          </Routes>
        </Suspense>
      </main>

      {/* Frosted glass native drop overlay */}
      {dragging && (
        <div className="fixed inset-0 z-[95] flex items-center justify-center bg-blue-600/15 dark:bg-blue-950/55 backdrop-blur-md pointer-events-none">
          <div className="rounded-2xl border-2 border-dashed border-blue-500 bg-white/90 dark:bg-[#111827]/90 px-10 py-8 text-center shadow-2xl">
            <Upload className="w-10 h-10 text-blue-600 dark:text-blue-400 mx-auto" />
            <div className="mt-3 text-base font-semibold text-slate-900 dark:text-slate-100">
              松开鼠标即可导入数据文件
            </div>
            <div className="mt-1 text-xs text-slate-500 dark:text-slate-400">
              支持 15 种电子表格与结构化文本格式，单文件上限 200 MB
            </div>
          </div>
        </div>
      )}

      <RecentHistoryModal open={recentOpen} onClose={() => setRecentOpen(false)} />
    </div>
  );
};

export default App;
