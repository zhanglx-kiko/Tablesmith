import { useCallback, useMemo, useRef } from 'react';
import {
  appendSheetFormulas,
  cancelTask,
  importClipboardText,
  importFileToWorkspace,
  importRawWorkbook,
  pickOpenFiles,
  readFileBytes,
  unpackAppError,
  workspaceSetActive,
} from '../ipc/client';
import { createTaskId } from '../ipc/progress';
import {
  extractFallbackFormulas,
  parseFallbackWorkbookChunks,
} from '../services/fallback/fallbackClient';
import { useDataStore } from '../store/useDataStore';

export interface FileImportControls {
  importFilePaths: (paths: string[]) => Promise<void>;
  pickAndImportFiles: () => Promise<void>;
  importFromClipboard: () => Promise<void>;
  cancelActiveImport: () => Promise<void>;
}

export function useFileImport(): FileImportControls {
  const activeTaskIdRef = useRef<string | null>(null);
  const addDataset = useDataStore((s) => s.addDataset);
  const setActiveProgress = useDataStore((s) => s.setActiveProgress);
  const pushToast = useDataStore((s) => s.pushToast);

  const cancelActiveImport = useCallback(async (): Promise<void> => {
    const id = activeTaskIdRef.current;
    if (id) {
      await cancelTask(id).catch(() => false);
    }
  }, []);

  const importSinglePath = useCallback(
    async (filePath: string): Promise<void> => {
      const taskId = createTaskId('import');
      activeTaskIdRef.current = taskId;
      const baseName = filePath.split(/[/\\]/).pop() ?? filePath;

      try {
        const outcome = await importFileToWorkspace(filePath, taskId, (progress) => {
          setActiveProgress(progress);
        });

        if (outcome.kind === 'imported') {
          addDataset(outcome.dataset, outcome.workspaceBytes);
          const nextIdx = useDataStore.getState().datasets.length - 1;
          void workspaceSetActive(nextIdx, 0).catch(() => {});
          if (outcome.dataset.importNotes.length > 0) {
            pushToast({
              type: 'info',
              message: `已导入「${outcome.dataset.fileName}」，包含 ${outcome.dataset.importNotes.length} 条导入说明`,
            });
          } else {
            pushToast({
              type: 'success',
              message: `已导入「${outcome.dataset.fileName}」（${outcome.dataset.sheets.length} 张工作表）`,
            });
          }
          return;
        }

        if (outcome.kind === 'needsFormulaBytes') {
          const datasetWithFormulas = {
            ...outcome.dataset,
            sheets: outcome.dataset.sheets.map((s) => ({ ...s })),
          };
          try {
            const bytes = await readFileBytes(filePath);
            const sheetNames = datasetWithFormulas.sheets.map((s) => s.name);
            const patches = await extractFallbackFormulas(bytes, sheetNames);
            if (patches.length > 0) {
              const res = await appendSheetFormulas(datasetWithFormulas.datasetId, patches);
              if (res.updatedCount > 0) {
                for (const patch of patches) {
                  const target = datasetWithFormulas.sheets[patch.sheetIndex];
                  if (target && patch.formulas.length > 0) {
                    target.hasFormulas = true;
                  }
                }
              }
            }
          } catch {
            // Formula extraction failure is non-fatal; values are already safely imported
          }
          addDataset(datasetWithFormulas, outcome.workspaceBytes);
          const nextIdx = useDataStore.getState().datasets.length - 1;
          void workspaceSetActive(nextIdx, 0).catch(() => {});
          pushToast({
            type: 'success',
            message: `已导入「${datasetWithFormulas.fileName}」（${datasetWithFormulas.sheets.length} 张工作表）`,
          });
          return;
        }

        // NeedsFallback: read ZIP-preflighted bytes from Rust and parse in isolated SheetJS Worker
        setActiveProgress({
          taskId,
          phase: 'reading',
          processedRows: 0,
          message: `正在使用隔离引擎解析「${outcome.fileName}」…`,
        });
        const bytes = await readFileBytes(filePath);
        let sessionId: string | undefined;
        let finalDataset = undefined;
        let finalBytes = 0;

        await parseFallbackWorkbookChunks(bytes, async (workbook, chunkIndex, isLastChunk) => {
          const resp = await importRawWorkbook({
            fileName: outcome.fileName,
            fileType: outcome.fileType,
            workbook,
            taskId,
            sessionId,
            chunkIndex,
            isLastChunk,
          });
          sessionId = resp.sessionId;
          if (resp.dataset) {
            finalDataset = resp.dataset;
            finalBytes = resp.workspaceBytes ?? 0;
          }
        });

        if (finalDataset) {
          addDataset(finalDataset, finalBytes);
          const nextIdx = useDataStore.getState().datasets.length - 1;
          void workspaceSetActive(nextIdx, 0).catch(() => {});
          pushToast({
            type: 'success',
            message: `已导入「${outcome.fileName}」`,
          });
        }
      } catch (err: unknown) {
        const appErr = unpackAppError(err);
        if (appErr.code === 'CANCELLED') {
          return;
        }
        pushToast({
          type: 'error',
          message: `导入「${baseName}」失败：${appErr.message}`,
          persistent: true,
        });
      } finally {
        if (activeTaskIdRef.current === taskId) {
          activeTaskIdRef.current = null;
          setActiveProgress(null);
        }
      }
    },
    [addDataset, pushToast, setActiveProgress],
  );

  const importFilePaths = useCallback(
    async (paths: string[]): Promise<void> => {
      for (const p of paths) {
        await importSinglePath(p);
      }
    },
    [importSinglePath],
  );

  const pickAndImportFiles = useCallback(async (): Promise<void> => {
    try {
      const { paths } = await pickOpenFiles('import');
      if (paths.length > 0) {
        await importFilePaths(paths);
      }
    } catch (err: unknown) {
      pushToast({
        type: 'error',
        message: `选择导入文件失败：${unpackAppError(err).message}`,
        persistent: true,
      });
    }
  }, [importFilePaths, pushToast]);

  const importFromClipboard = useCallback(async (): Promise<void> => {
    const taskId = createTaskId('clip');
    activeTaskIdRef.current = taskId;
    try {
      let text = '';
      let html: string | undefined;

      if (navigator.clipboard && typeof navigator.clipboard.read === 'function') {
        try {
          const items = await navigator.clipboard.read();
          for (const item of items) {
            if (item.types.includes('text/html') && !html) {
              const blob = await item.getType('text/html');
              html = await blob.text();
            }
            if (item.types.includes('text/plain') && !text) {
              const blob = await item.getType('text/plain');
              text = await blob.text();
            }
          }
        } catch {
          text = await navigator.clipboard.readText();
        }
      } else if (navigator.clipboard && typeof navigator.clipboard.readText === 'function') {
        text = await navigator.clipboard.readText();
      }

      const res = await importClipboardText(text, html, taskId, (p) => setActiveProgress(p));
      addDataset(res.dataset, res.workspaceBytes);
      const nextIdx = useDataStore.getState().datasets.length - 1;
      void workspaceSetActive(nextIdx, 0).catch(() => {});
      pushToast({
        type: 'success',
        message: `已从剪贴板导入「${res.dataset.fileName}」`,
      });
    } catch (err: unknown) {
      const appErr = unpackAppError(err);
      if (appErr.code !== 'CANCELLED') {
        pushToast({
          type: 'error',
          message: `剪贴板导入失败：${appErr.message}`,
          persistent: true,
        });
      }
    } finally {
      if (activeTaskIdRef.current === taskId) {
        activeTaskIdRef.current = null;
        setActiveProgress(null);
      }
    }
  }, [addDataset, pushToast, setActiveProgress]);

  return useMemo(
    () => ({
      importFilePaths,
      pickAndImportFiles,
      importFromClipboard,
      cancelActiveImport,
    }),
    [importFilePaths, pickAndImportFiles, importFromClipboard, cancelActiveImport],
  );
}
