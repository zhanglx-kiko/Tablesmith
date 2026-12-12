import { useCallback, useEffect, useMemo, useRef } from 'react';
import { cancelTask } from '../ipc/client';
import { createTaskId } from '../ipc/progress';

export interface CancelableTaskHandle {
  beginTask: (prefix?: string) => string;
  cancelCurrent: () => Promise<void>;
  isCurrent: (taskId: string) => boolean;
  clearIfCurrent: (taskId: string) => void;
}

/**
 * Tracks a single in-flight cancelable Rust task tied to a component/view lifecycle.
 * Automatically calls `cancel_task` when a new task replaces it or when the component unmounts.
 */
export function useCancelableTask(): CancelableTaskHandle {
  const currentIdRef = useRef<string | null>(null);

  const cancelCurrent = useCallback(async (): Promise<void> => {
    const prev = currentIdRef.current;
    currentIdRef.current = null;
    if (prev) {
      await cancelTask(prev).catch(() => false);
    }
  }, []);

  const beginTask = useCallback((prefix = 'task'): string => {
    const prev = currentIdRef.current;
    if (prev) {
      void cancelTask(prev).catch(() => false);
    }
    const next = createTaskId(prefix);
    currentIdRef.current = next;
    return next;
  }, []);

  const isCurrent = useCallback((taskId: string): boolean => {
    return currentIdRef.current === taskId;
  }, []);

  const clearIfCurrent = useCallback((taskId: string): void => {
    if (currentIdRef.current === taskId) {
      currentIdRef.current = null;
    }
  }, []);

  useEffect(() => {
    return () => {
      const pending = currentIdRef.current;
      currentIdRef.current = null;
      if (pending) {
        void cancelTask(pending).catch(() => false);
      }
    };
  }, []);

  return useMemo(
    () => ({ beginTask, cancelCurrent, isCurrent, clearIfCurrent }),
    [beginTask, cancelCurrent, isCurrent, clearIfCurrent],
  );
}
