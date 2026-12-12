import React, { useState } from 'react';
import { Link, useLocation } from 'react-router-dom';
import {
  ArrowLeftRight,
  BarChart3,
  Clock,
  Database,
  FileText,
  HardDrive,
  Monitor,
  Moon,
  PanelLeftClose,
  PanelLeftOpen,
  Plus,
  SlidersHorizontal,
  Sun,
  Trash2,
  X,
} from 'lucide-react';
import { datasetRemove, unpackAppError, workspaceSetActive, workspaceVacuum } from '../../ipc/client';
import { useFileImport } from '../../hooks/useFileImport';
import { useDataStore } from '../../store/useDataStore';
import type { ThemeMode } from '../../types';

interface SidebarProps {
  onOpenRecentHistory: () => void;
}

const NAV_ITEMS = [
  { path: '/', label: '数据源', icon: Database },
  { path: '/convert', label: '格式转换', icon: ArrowLeftRight },
  { path: '/chart', label: '数据图表', icon: BarChart3 },
  { path: '/process', label: '数据处理', icon: SlidersHorizontal },
  { path: '/report', label: '导出报告', icon: FileText },
] as const;

const TWO_GB = 2 * 1024 * 1024 * 1024;

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

const Sidebar: React.FC<SidebarProps> = ({ onOpenRecentHistory }) => {
  const location = useLocation();
  const collapsed = useDataStore((s) => s.sidebarCollapsed);
  const setCollapsed = useDataStore((s) => s.setSidebarCollapsed);
  const datasets = useDataStore((s) => s.datasets);
  const activeDatasetIndex = useDataStore((s) => s.activeDatasetIndex);
  const setActiveSelection = useDataStore((s) => s.setActiveSelection);
  const removeDatasetLocal = useDataStore((s) => s.removeDatasetLocal);
  const workspaceBytes = useDataStore((s) => s.workspaceBytes);
  const setWorkspaceBytes = useDataStore((s) => s.setWorkspaceBytes);
  const themeMode = useDataStore((s) => s.themeMode);
  const setThemeMode = useDataStore((s) => s.setThemeMode);
  const recentHistory = useDataStore((s) => s.recentHistory);
  const clearRecentHistory = useDataStore((s) => s.clearRecentHistory);
  const pushToast = useDataStore((s) => s.pushToast);
  const { pickAndImportFiles } = useFileImport();

  const [confirmClearHistory, setConfirmClearHistory] = useState(false);
  const [vacuuming, setVacuuming] = useState(false);

  const handleSelectDataset = (idx: number): void => {
    setActiveSelection(idx, 0);
    void workspaceSetActive(idx, 0).catch(() => {});
  };

  const handleCloseDataset = async (datasetId: string, fileName: string): Promise<void> => {
    try {
      const res = await datasetRemove(datasetId);
      removeDatasetLocal(datasetId, res.workspaceBytes);
      const next = useDataStore.getState();
      void workspaceSetActive(next.activeDatasetIndex, next.activeSheetIndex).catch(() => {});
      pushToast({ type: 'info', message: `已关闭数据源「${fileName}」` });
    } catch (err: unknown) {
      pushToast({
        type: 'error',
        message: `关闭数据源失败：${unpackAppError(err).message}`,
        persistent: true,
      });
    }
  };

  const handleVacuum = async (): Promise<void> => {
    setVacuuming(true);
    try {
      const res = await workspaceVacuum();
      setWorkspaceBytes(res.workspaceBytes);
      pushToast({
        type: 'success',
        message: `工作区空间已整理（当前 ${formatBytes(res.workspaceBytes)}）`,
      });
    } catch (err: unknown) {
      pushToast({
        type: 'error',
        message: `整理空间失败：${unpackAppError(err).message}`,
        persistent: true,
      });
    } finally {
      setVacuuming(false);
    }
  };

  const themeOptions: ReadonlyArray<{ mode: ThemeMode; title: string; icon: React.ReactNode }> = [
    { mode: 'light', title: '浅色模式', icon: <Sun className="w-3.5 h-3.5" /> },
    { mode: 'dark', title: '深色模式', icon: <Moon className="w-3.5 h-3.5" /> },
    { mode: 'system', title: '跟随系统', icon: <Monitor className="w-3.5 h-3.5" /> },
  ];

  return (
    <aside
      className={`shrink-0 h-full flex flex-col border-r border-slate-200 dark:border-slate-800 bg-slate-100 dark:bg-[#111827] text-slate-900 dark:text-slate-100 select-none transition-[width] duration-200 no-print ${
        collapsed ? 'w-16' : 'w-60'
      }`}
    >
      {/* Brand header */}
      <div className="h-12 px-3 flex items-center justify-between border-b border-slate-200 dark:border-slate-800 shrink-0">
        {!collapsed && (
          <div className="flex items-center gap-2 min-w-0">
            <div className="w-6 h-6 rounded-md bg-blue-600 text-white flex items-center justify-center text-xs font-bold shrink-0">
              表
            </div>
            <span className="font-semibold text-sm tracking-tight truncate">Tablesmith</span>
          </div>
        )}
        <button
          type="button"
          onClick={() => setCollapsed(!collapsed)}
          aria-label={collapsed ? '展开侧边栏' : '收起侧边栏'}
          title={collapsed ? '展开侧边栏' : '收起侧边栏'}
          className={`p-1.5 rounded-md text-slate-500 dark:text-slate-400 hover:bg-slate-200/70 dark:hover:bg-slate-800 hover:text-slate-900 dark:hover:text-slate-100 ${
            collapsed ? 'mx-auto' : ''
          }`}
        >
          {collapsed ? <PanelLeftOpen className="w-4 h-4" /> : <PanelLeftClose className="w-4 h-4" />}
        </button>
      </div>

      {/* Primary navigation */}
      <nav className="p-2 flex flex-col gap-0.5 shrink-0" aria-label="主导航">
        {NAV_ITEMS.map((item) => {
          const Icon = item.icon;
          const active = location.pathname === item.path;
          return (
            <Link
              key={item.path}
              to={item.path}
              title={item.label}
              aria-label={item.label}
              aria-current={active ? 'page' : undefined}
              className={`flex items-center gap-2.5 px-2.5 py-2 rounded-lg text-[13px] font-medium whitespace-nowrap transition-colors ${
                collapsed ? 'justify-center px-0' : ''
              } ${
                active
                  ? 'bg-blue-600 text-white shadow-sm'
                  : 'text-slate-700 dark:text-slate-300 hover:bg-slate-200/75 dark:hover:bg-slate-800/80'
              }`}
            >
              <Icon className="w-4 h-4 shrink-0" />
              {!collapsed && <span className="truncate">{item.label}</span>}
            </Link>
          );
        })}
      </nav>

      {/* Open datasets list */}
      <div className="flex-1 min-h-0 flex flex-col border-t border-slate-200 dark:border-slate-800">
        {!collapsed ? (
          <>
            <div className="px-3 pt-2.5 pb-1.5 flex items-center justify-between">
              <span className="text-[11px] font-semibold uppercase tracking-wider text-slate-500 dark:text-slate-400">
                已打开 ({datasets.length})
              </span>
              <button
                type="button"
                onClick={() => void pickAndImportFiles()}
                title="导入数据文件 (Ctrl+O)"
                aria-label="导入数据文件"
                className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded text-xs font-medium text-blue-600 dark:text-blue-400 hover:bg-blue-50 dark:hover:bg-blue-950/50 whitespace-nowrap"
              >
                <Plus className="w-3.5 h-3.5" />
                导入
              </button>
            </div>
            <div className="flex-1 overflow-y-auto px-2 pb-2 space-y-0.5">
              {datasets.length === 0 ? (
                <div className="px-2 py-3 text-xs text-slate-500 dark:text-slate-400">
                  暂无已打开数据源
                </div>
              ) : (
                datasets.map((ds, idx) => {
                  const isActive = idx === activeDatasetIndex;
                  return (
                    <div
                      key={ds.datasetId}
                      onClick={() => handleSelectDataset(idx)}
                      className={`group flex items-center gap-1.5 rounded-md px-2 py-1.5 text-xs transition-colors cursor-pointer ${
                        isActive
                          ? 'bg-white dark:bg-[#0e1524] text-blue-700 dark:text-blue-300 font-semibold border border-slate-200 dark:border-slate-700'
                          : 'text-slate-700 dark:text-slate-300 hover:bg-slate-200/70 dark:hover:bg-slate-800/70'
                      }`}
                    >
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          handleSelectDataset(idx);
                        }}
                        title={ds.fileName}
                        className="flex-1 min-w-0 text-left truncate"
                      >
                        {ds.fileName}
                      </button>
                      <span className="text-[10px] text-slate-400 dark:text-slate-500 tabular-nums shrink-0">
                        {ds.sheets.length}表
                      </span>
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          void handleCloseDataset(ds.datasetId, ds.fileName);
                        }}
                        aria-label={`关闭数据源: ${ds.fileName}`}
                        title={`关闭数据源: ${ds.fileName}`}
                        className="p-0.5 rounded text-slate-400 hover:text-rose-600 dark:hover:text-rose-400 opacity-75 group-hover:opacity-100 shrink-0"
                      >
                        <X className="w-3.5 h-3.5" />
                      </button>
                    </div>
                  );
                })
              )}
            </div>

            {/* Recent history trigger + inline confirmation */}
            <div className="px-2.5 py-2 border-t border-slate-200 dark:border-slate-800 space-y-1.5">
              <div className="flex items-center justify-between gap-1">
                <button
                  type="button"
                  onClick={onOpenRecentHistory}
                  className="inline-flex items-center gap-1.5 text-xs text-slate-600 dark:text-slate-300 hover:text-blue-600 dark:hover:text-blue-400 whitespace-nowrap"
                >
                  <Clock className="w-3.5 h-3.5 shrink-0" />
                  <span>最近记录 ({recentHistory.length})</span>
                </button>
                {recentHistory.length > 0 && !confirmClearHistory && (
                  <button
                    type="button"
                    aria-label="清空历史记录"
                    title="清空历史记录"
                    onClick={() => setConfirmClearHistory(true)}
                    className="p-1 rounded text-slate-400 hover:text-rose-600 dark:hover:text-rose-400"
                  >
                    <Trash2 className="w-3.5 h-3.5" />
                  </button>
                )}
              </div>

              {confirmClearHistory && (
                <div
                  data-testid="confirm-clear-history"
                  className="rounded-md border border-rose-200 dark:border-rose-800/80 bg-rose-50/80 dark:bg-rose-950/40 p-2 text-[11px]"
                >
                  <div className="text-rose-700 dark:text-rose-300 font-medium">
                    确认清空全部最近导入记录？
                  </div>
                  <div className="mt-1.5 flex items-center gap-1.5">
                    <button
                      type="button"
                      onClick={() => {
                        clearRecentHistory();
                        setConfirmClearHistory(false);
                      }}
                      className="px-2 py-0.5 rounded bg-rose-600 text-white font-medium hover:bg-rose-700 whitespace-nowrap"
                    >
                      确认清空
                    </button>
                    <button
                      type="button"
                      onClick={() => setConfirmClearHistory(false)}
                      className="px-2 py-0.5 rounded border border-slate-300 dark:border-slate-700 text-slate-700 dark:text-slate-200 whitespace-nowrap"
                    >
                      取消
                    </button>
                  </div>
                </div>
              )}

              {/* Workspace storage size & >2GB gentle vacuum prompt */}
              <div className="flex items-center justify-between text-[11px] text-slate-500 dark:text-slate-400">
                <span className="inline-flex items-center gap-1 tabular-nums">
                  <HardDrive className="w-3 h-3 shrink-0" />
                  工作区 {formatBytes(workspaceBytes)}
                </span>
                {workspaceBytes > TWO_GB && (
                  <button
                    type="button"
                    disabled={vacuuming}
                    onClick={() => void handleVacuum()}
                    className="text-amber-600 dark:text-amber-400 hover:underline font-medium whitespace-nowrap"
                  >
                    {vacuuming ? '整理中…' : '整理工作区空间'}
                  </button>
                )}
              </div>
            </div>
          </>
        ) : (
          <div className="flex-1 flex flex-col items-center pt-2 gap-2">
            <button
              type="button"
              onClick={() => void pickAndImportFiles()}
              title="导入数据文件"
              aria-label="导入数据文件"
              className="p-2 rounded-lg text-blue-600 dark:text-blue-400 hover:bg-slate-200/75 dark:hover:bg-slate-800"
            >
              <Plus className="w-4 h-4" />
            </button>
            <button
              type="button"
              onClick={onOpenRecentHistory}
              title="最近记录"
              aria-label="最近记录"
              className="p-2 rounded-lg text-slate-600 dark:text-slate-400 hover:bg-slate-200/75 dark:hover:bg-slate-800"
            >
              <Clock className="w-4 h-4" />
            </button>
          </div>
        )}
      </div>

      {/* Bottom compact theme segmented control [ ☀️ | 🌙 | 💻 ] - zero single-char wrap */}
      <div className="p-2 border-t border-slate-200 dark:border-slate-800 shrink-0">
        {collapsed ? (
          <button
            type="button"
            onClick={() => {
              const next: ThemeMode =
                themeMode === 'light' ? 'dark' : themeMode === 'dark' ? 'system' : 'light';
              setThemeMode(next);
            }}
            title={
              themeMode === 'light' ? '浅色模式' : themeMode === 'dark' ? '深色模式' : '跟随系统'
            }
            aria-label="切换主题模式"
            className="w-full p-2 rounded-lg flex items-center justify-center bg-slate-200/75 dark:bg-slate-800 text-slate-700 dark:text-slate-200 hover:bg-slate-300/70 dark:hover:bg-slate-700"
          >
            {themeMode === 'light' ? (
              <Sun className="w-4 h-4" />
            ) : themeMode === 'dark' ? (
              <Moon className="w-4 h-4" />
            ) : (
              <Monitor className="w-4 h-4" />
            )}
          </button>
        ) : (
          <div
            role="group"
            aria-label="主题模式切换"
            className="grid grid-cols-3 gap-1 p-1 rounded-lg bg-slate-200/80 dark:bg-slate-800/90"
          >
            {themeOptions.map((opt) => {
              const active = themeMode === opt.mode;
              return (
                <button
                  key={opt.mode}
                  type="button"
                  title={opt.title}
                  aria-label={opt.title}
                  aria-pressed={active}
                  onClick={() => setThemeMode(opt.mode)}
                  className={`flex items-center justify-center py-1.5 rounded-md transition-colors whitespace-nowrap ${
                    active
                      ? 'bg-white dark:bg-[#0e1524] text-blue-600 dark:text-blue-400 shadow-sm'
                      : 'text-slate-600 dark:text-slate-400 hover:text-slate-900 dark:hover:text-slate-200'
                  }`}
                >
                  {opt.icon}
                </button>
              );
            })}
          </div>
        )}
      </div>
    </aside>
  );
};

export default Sidebar;
