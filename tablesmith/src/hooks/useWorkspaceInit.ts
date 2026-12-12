import { useEffect } from 'react';
import { unpackAppError, workspaceInit } from '../ipc/client';
import { selectEffectiveDark, useDataStore } from '../store/useDataStore';

/**
 * Initialize local DuckDB workspace metadata on startup and synchronize OS light/dark theme
 * onto `document.documentElement.classList` without redundant mirrored effects.
 */
export function useWorkspaceInit(): void {
  const hydrateWorkspace = useDataStore((s) => s.hydrateWorkspace);
  const pushToast = useDataStore((s) => s.pushToast);
  const setSystemPrefersDark = useDataStore((s) => s.setSystemPrefersDark);
  const effectiveDark = useDataStore(selectEffectiveDark);

  useEffect(() => {
    const root = document.documentElement;
    if (effectiveDark) {
      root.classList.add('dark');
      root.style.colorScheme = 'dark';
    } else {
      root.classList.remove('dark');
      root.style.colorScheme = 'light';
    }
  }, [effectiveDark]);

  useEffect(() => {
    const mql = window.matchMedia('(prefers-color-scheme: dark)');
    const onChange = (e: MediaQueryListEvent): void => {
      setSystemPrefersDark(e.matches);
    };
    mql.addEventListener('change', onChange);
    return () => {
      mql.removeEventListener('change', onChange);
    };
  }, [setSystemPrefersDark]);

  useEffect(() => {
    let active = true;
    workspaceInit()
      .then((snap) => {
        if (!active) return;
        hydrateWorkspace(snap);
        if (snap.recoveredFromCorruption) {
          pushToast({
            type: 'warning',
            message:
              '检测到上次工作区数据库异常损坏，已自动隔离备份并重建空白工作区（磁盘上的源文件毫发无损）。',
            persistent: true,
          });
        }
      })
      .catch((err: unknown) => {
        if (!active) return;
        const appErr = unpackAppError(err);
        pushToast({
          type: 'error',
          message: `初始化工作区失败：${appErr.message}`,
          persistent: true,
        });
      });
    return () => {
      active = false;
    };
  }, [hydrateWorkspace, pushToast]);
}
