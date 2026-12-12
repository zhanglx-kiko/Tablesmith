import { useEffect } from 'react';

export interface ShortcutHandlers {
  onOpenFile?: () => void;
  onSearch?: () => void;
  onCopyRange?: () => boolean;
  onUndo?: () => boolean;
  onRedo?: () => boolean;
  onPrintReport?: () => boolean;
  onEscape?: () => boolean;
  hasBlockingModal?: () => boolean;
}

export function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  const tag = target.tagName;
  return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT';
}

export function hasNativeTextSelection(): boolean {
  const sel = window.getSelection();
  return Boolean(sel && !sel.isCollapsed && sel.toString().length > 0);
}

/**
 * Pure key arbitration function tested directly by unit tests (SRS §4.4 & SDD §5.4).
 */
export function resolveGlobalShortcutAction(params: {
  key: string;
  ctrlOrMeta: boolean;
  shift: boolean;
  isEditable: boolean;
  hasNativeSelection: boolean;
  hasBlockingModal: boolean;
}): 'escape' | 'open_file' | 'print' | 'search' | 'copy_range' | 'undo' | 'redo' | 'ignore' {
  if (params.key === 'Escape') {
    return 'escape';
  }
  if (params.hasBlockingModal) {
    return 'ignore';
  }
  if (!params.ctrlOrMeta) {
    return 'ignore';
  }
  const lower = params.key.toLowerCase();
  if (lower === 'o') {
    return 'open_file';
  }
  if (lower === 'p') {
    return 'print';
  }
  if (lower === 'f') {
    return 'search';
  }
  if (lower === 'c') {
    if (params.isEditable || params.hasNativeSelection) {
      return 'ignore';
    }
    return 'copy_range';
  }
  if (lower === 'z' && !params.shift) {
    if (params.isEditable) return 'ignore';
    return 'undo';
  }
  if (lower === 'y' || (lower === 'z' && params.shift)) {
    if (params.isEditable) return 'ignore';
    return 'redo';
  }
  return 'ignore';
}

export function useGlobalShortcuts(handlers: ShortcutHandlers): void {
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent): void => {
      const action = resolveGlobalShortcutAction({
        key: event.key,
        ctrlOrMeta: event.ctrlKey || event.metaKey,
        shift: event.shiftKey,
        isEditable: isEditableTarget(event.target),
        hasNativeSelection: hasNativeTextSelection(),
        hasBlockingModal: handlers.hasBlockingModal?.() ?? false,
      });

      switch (action) {
        case 'escape': {
          if (handlers.onEscape?.()) {
            event.preventDefault();
            event.stopPropagation();
          }
          break;
        }
        case 'open_file': {
          if (handlers.onOpenFile) {
            event.preventDefault();
            handlers.onOpenFile();
          }
          break;
        }
        case 'print': {
          if (handlers.onPrintReport?.()) {
            event.preventDefault();
          }
          break;
        }
        case 'search': {
          if (handlers.onSearch) {
            event.preventDefault();
            handlers.onSearch();
          }
          break;
        }
        case 'copy_range': {
          if (handlers.onCopyRange?.()) {
            event.preventDefault();
          }
          break;
        }
        case 'undo': {
          if (handlers.onUndo?.()) {
            event.preventDefault();
          }
          break;
        }
        case 'redo': {
          if (handlers.onRedo?.()) {
            event.preventDefault();
          }
          break;
        }
        case 'ignore':
          break;
      }
    };

    window.addEventListener('keydown', onKeyDown, true);
    return () => {
      window.removeEventListener('keydown', onKeyDown, true);
    };
  }, [handlers]);
}
