import { create } from 'zustand';
import type {
  DatasetMeta,
  RecentFileRecord,
  RecipeStep,
  SheetMeta,
  TaskProgressPayload,
  ThemeMode,
  ToastItem,
  ValueMode,
  WorkspaceSnapshot,
} from '../types';

const STORAGE_KEYS = {
  theme: 'tablesmith_theme_mode',
  sidebar: 'tablesmith_sidebar_collapsed',
  zoom: 'tablesmith_table_zoom',
  valueMode: 'tablesmith_value_mode',
  recent: 'tablesmith_recent_history',
} as const;

function safeGetStorage(key: string): string | null {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function safeSetStorage(key: string, val: string): void {
  try {
    window.localStorage.setItem(key, val);
  } catch {
    // ignore storage quota errors
  }
}

function loadInitialTheme(): ThemeMode {
  const v = safeGetStorage(STORAGE_KEYS.theme);
  if (v === 'light' || v === 'dark' || v === 'system') return v;
  return 'system';
}

function loadInitialZoom(): number {
  const raw = Number(safeGetStorage(STORAGE_KEYS.zoom));
  if (Number.isFinite(raw) && raw >= 70 && raw <= 160) return raw;
  return 100;
}

function loadInitialValueMode(): ValueMode {
  const v = safeGetStorage(STORAGE_KEYS.valueMode);
  return v === 'raw' ? 'raw' : 'excel';
}

function loadRecentHistory(): RecentFileRecord[] {
  const raw = safeGetStorage(STORAGE_KEYS.recent);
  if (!raw) return [];
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter(
        (item): item is RecentFileRecord =>
          typeof item === 'object' &&
          item !== null &&
          typeof (item as Record<string, unknown>).fileName === 'string',
      )
      .slice(0, 25);
  } catch {
    return [];
  }
}

export function detectSystemPrefersDark(): boolean {
  try {
    return window.matchMedia('(prefers-color-scheme: dark)').matches;
  } catch {
    return false;
  }
}

export interface DataStoreState {
  isInitialized: boolean;
  datasets: DatasetMeta[];
  activeDatasetIndex: number;
  activeSheetIndex: number;
  lastExportDir?: string;
  workspaceBytes: number;
  themeMode: ThemeMode;
  systemPrefersDark: boolean;
  sidebarCollapsed: boolean;
  tableZoom: number;
  valueMode: ValueMode;
  recentHistory: RecentFileRecord[];
  pendingStepTemplate: RecipeStep | null;
  lastRecordedRecipe: RecipeStep[] | null;
  activeProgress: TaskProgressPayload | null;
  toasts: ToastItem[];

  hydrateWorkspace: (snap: WorkspaceSnapshot) => void;
  setActiveSelection: (datasetIndex: number, sheetIndex: number) => void;
  addDataset: (dataset: DatasetMeta, workspaceBytes: number) => void;
  removeDatasetLocal: (datasetId: string, workspaceBytes: number) => void;
  updateSheetMeta: (sheetId: string, updater: (prev: SheetMeta) => SheetMeta) => void;
  appendSheetToDataset: (datasetId: string, sheet: SheetMeta, activate?: boolean) => void;
  setWorkspaceBytes: (bytes: number) => void;
  setLastExportDir: (dir: string | undefined) => void;
  setThemeMode: (mode: ThemeMode) => void;
  setSystemPrefersDark: (isDark: boolean) => void;
  setSidebarCollapsed: (collapsed: boolean) => void;
  setTableZoom: (zoom: number) => void;
  setValueMode: (mode: ValueMode) => void;
  recordRecentFile: (rec: RecentFileRecord) => void;
  clearRecentHistory: () => void;
  setPendingStepTemplate: (step: RecipeStep | null) => void;
  setLastRecordedRecipe: (steps: RecipeStep[] | null) => void;
  setActiveProgress: (progress: TaskProgressPayload | null) => void;
  pushToast: (toast: Omit<ToastItem, 'id' | 'persistent'> & { persistent?: boolean }) => string;
  dismissToast: (id: string) => void;
}

let toastSeq = 0;

export const useDataStore = create<DataStoreState>((set) => ({
  isInitialized: false,
  datasets: [],
  activeDatasetIndex: 0,
  activeSheetIndex: 0,
  lastExportDir: undefined,
  workspaceBytes: 0,
  themeMode: loadInitialTheme(),
  systemPrefersDark: detectSystemPrefersDark(),
  sidebarCollapsed: safeGetStorage(STORAGE_KEYS.sidebar) === '1',
  tableZoom: loadInitialZoom(),
  valueMode: loadInitialValueMode(),
  recentHistory: loadRecentHistory(),
  pendingStepTemplate: null,
  lastRecordedRecipe: null,
  activeProgress: null,
  toasts: [],

  hydrateWorkspace: (snap) =>
    set({
      isInitialized: true,
      datasets: snap.datasets,
      activeDatasetIndex: snap.activeDatasetIndex,
      activeSheetIndex: snap.activeSheetIndex,
      lastExportDir: snap.lastExportDir,
      workspaceBytes: snap.workspaceBytes,
    }),

  setActiveSelection: (datasetIndex, sheetIndex) =>
    set((state) => {
      if (state.datasets.length === 0) {
        return { activeDatasetIndex: 0, activeSheetIndex: 0 };
      }
      const dsIdx = Math.max(0, Math.min(datasetIndex, state.datasets.length - 1));
      const ds = state.datasets[dsIdx];
      const shLen = ds?.sheets.length ?? 0;
      const shIdx = shLen > 0 ? Math.max(0, Math.min(sheetIndex, shLen - 1)) : 0;
      return { activeDatasetIndex: dsIdx, activeSheetIndex: shIdx };
    }),

  addDataset: (dataset, workspaceBytes) =>
    set((state) => {
      const datasets = [...state.datasets, dataset];
      const totalRows = dataset.sheets.reduce((acc, s) => acc + s.rowCount, 0);
      const rec: RecentFileRecord = {
        fileName: dataset.fileName,
        fileType: dataset.fileType,
        sheetCount: dataset.sheets.length,
        totalRows,
        importedAt: Date.now(),
      };
      const recentHistory = [
        rec,
        ...state.recentHistory.filter((r) => r.fileName !== rec.fileName),
      ].slice(0, 25);
      safeSetStorage(STORAGE_KEYS.recent, JSON.stringify(recentHistory));
      return {
        datasets,
        activeDatasetIndex: datasets.length - 1,
        activeSheetIndex: 0,
        workspaceBytes,
        recentHistory,
      };
    }),

  removeDatasetLocal: (datasetId, workspaceBytes) =>
    set((state) => {
      const removeIdx = state.datasets.findIndex((d) => d.datasetId === datasetId);
      if (removeIdx < 0) return { workspaceBytes };
      const datasets = state.datasets.filter((d) => d.datasetId !== datasetId);
      if (datasets.length === 0) {
        return {
          datasets,
          activeDatasetIndex: 0,
          activeSheetIndex: 0,
          workspaceBytes,
        };
      }
      let nextDs = state.activeDatasetIndex;
      let nextSh = state.activeSheetIndex;
      if (removeIdx < state.activeDatasetIndex) {
        // Keep exact same active dataset & sheet without jump (SRS §4.2 #2)
        nextDs = state.activeDatasetIndex - 1;
      } else if (removeIdx === state.activeDatasetIndex) {
        nextDs = Math.min(removeIdx, datasets.length - 1);
        nextSh = 0;
      }
      return {
        datasets,
        activeDatasetIndex: nextDs,
        activeSheetIndex: nextSh,
        workspaceBytes,
      };
    }),

  updateSheetMeta: (sheetId, updater) =>
    set((state) => ({
      datasets: state.datasets.map((ds) => ({
        ...ds,
        sheets: ds.sheets.map((s) => (s.sheetId === sheetId ? updater(s) : s)),
      })),
    })),

  appendSheetToDataset: (datasetId, sheet, activate = false) =>
    set((state) => {
      let targetDsIdx = state.activeDatasetIndex;
      let targetShIdx = state.activeSheetIndex;
      const datasets = state.datasets.map((ds, idx) => {
        if (ds.datasetId !== datasetId) return ds;
        const sheets = [...ds.sheets, sheet];
        if (activate) {
          targetDsIdx = idx;
          targetShIdx = sheets.length - 1;
        }
        return { ...ds, sheets };
      });
      return {
        datasets,
        activeDatasetIndex: targetDsIdx,
        activeSheetIndex: targetShIdx,
      };
    }),

  setWorkspaceBytes: (workspaceBytes) => set({ workspaceBytes }),
  setLastExportDir: (lastExportDir) => set({ lastExportDir }),

  setThemeMode: (themeMode) => {
    safeSetStorage(STORAGE_KEYS.theme, themeMode);
    set({ themeMode });
  },

  setSystemPrefersDark: (systemPrefersDark) => set({ systemPrefersDark }),

  setSidebarCollapsed: (sidebarCollapsed) => {
    safeSetStorage(STORAGE_KEYS.sidebar, sidebarCollapsed ? '1' : '0');
    set({ sidebarCollapsed });
  },

  setTableZoom: (zoom) => {
    const clamped = Math.max(70, Math.min(160, Math.round(zoom / 5) * 5));
    safeSetStorage(STORAGE_KEYS.zoom, String(clamped));
    set({ tableZoom: clamped });
  },

  setValueMode: (valueMode) => {
    safeSetStorage(STORAGE_KEYS.valueMode, valueMode);
    set({ valueMode });
  },

  recordRecentFile: (rec) =>
    set((state) => {
      const next = [rec, ...state.recentHistory.filter((r) => r.fileName !== rec.fileName)].slice(
        0,
        25,
      );
      safeSetStorage(STORAGE_KEYS.recent, JSON.stringify(next));
      return { recentHistory: next };
    }),

  clearRecentHistory: () => {
    safeSetStorage(STORAGE_KEYS.recent, '[]');
    set({ recentHistory: [] });
  },

  setPendingStepTemplate: (pendingStepTemplate) => set({ pendingStepTemplate }),
  setLastRecordedRecipe: (lastRecordedRecipe) => set({ lastRecordedRecipe }),
  setActiveProgress: (activeProgress) => set({ activeProgress }),

  pushToast: (input) => {
    toastSeq += 1;
    const id = `toast_${Date.now()}_${toastSeq}`;
    const persistent = input.persistent ?? input.type === 'error';
    const item: ToastItem = {
      id,
      type: input.type,
      message: input.message,
      actionLabel: input.actionLabel,
      actionPath: input.actionPath,
      persistent,
    };
    set((state) => {
      const combined = [...state.toasts, item];
      const persistentItems = combined.filter((t) => t.persistent).slice(-12);
      const transientItems = combined.filter((t) => !t.persistent).slice(-4);
      return { toasts: [...persistentItems, ...transientItems] };
    });
    if (!persistent) {
      window.setTimeout(() => {
        useDataStore.getState().dismissToast(id);
      }, 4000);
    }
    return id;
  },

  dismissToast: (id) =>
    set((state) => ({
      toasts: state.toasts.filter((t) => t.id !== id),
    })),
}));

// Pure derived selectors (computed during render, zero mirrored useEffect state)
export function selectEffectiveDark(state: DataStoreState): boolean {
  return state.themeMode === 'system' ? state.systemPrefersDark : state.themeMode === 'dark';
}

export function selectActiveDataset(state: DataStoreState): DatasetMeta | null {
  return state.datasets[state.activeDatasetIndex] ?? null;
}

export function selectActiveSheet(state: DataStoreState): SheetMeta | null {
  const ds = state.datasets[state.activeDatasetIndex];
  return ds?.sheets[state.activeSheetIndex] ?? null;
}
