import { describe, expect, it } from 'vitest';
import { resolveGlobalShortcutAction } from './useGlobalShortcuts';

describe('global shortcut focus arbitration (SRS §4.4)', () => {
  it('always routes Escape first regardless of modal or editable state', () => {
    expect(
      resolveGlobalShortcutAction({
        key: 'Escape',
        ctrlOrMeta: false,
        shift: false,
        isEditable: true,
        hasNativeSelection: true,
        hasBlockingModal: true,
      }),
    ).toBe('escape');
  });

  it('lets native Ctrl+C pass through inside inputs or when text is selected', () => {
    expect(
      resolveGlobalShortcutAction({
        key: 'c',
        ctrlOrMeta: true,
        shift: false,
        isEditable: true,
        hasNativeSelection: false,
        hasBlockingModal: false,
      }),
    ).toBe('ignore');
    expect(
      resolveGlobalShortcutAction({
        key: 'c',
        ctrlOrMeta: true,
        shift: false,
        isEditable: false,
        hasNativeSelection: true,
        hasBlockingModal: false,
      }),
    ).toBe('ignore');
    expect(
      resolveGlobalShortcutAction({
        key: 'c',
        ctrlOrMeta: true,
        shift: false,
        isEditable: false,
        hasNativeSelection: false,
        hasBlockingModal: false,
      }),
    ).toBe('copy_range');
  });

  it('isolates Ctrl+Z / Ctrl+Y / Cmd+Shift+Z from editable inputs', () => {
    expect(
      resolveGlobalShortcutAction({
        key: 'z',
        ctrlOrMeta: true,
        shift: false,
        isEditable: true,
        hasNativeSelection: false,
        hasBlockingModal: false,
      }),
    ).toBe('ignore');
    expect(
      resolveGlobalShortcutAction({
        key: 'z',
        ctrlOrMeta: true,
        shift: false,
        isEditable: false,
        hasNativeSelection: false,
        hasBlockingModal: false,
      }),
    ).toBe('undo');
    expect(
      resolveGlobalShortcutAction({
        key: 'z',
        ctrlOrMeta: true,
        shift: true,
        isEditable: false,
        hasNativeSelection: false,
        hasBlockingModal: false,
      }),
    ).toBe('redo');
    expect(
      resolveGlobalShortcutAction({
        key: 'y',
        ctrlOrMeta: true,
        shift: false,
        isEditable: false,
        hasNativeSelection: false,
        hasBlockingModal: false,
      }),
    ).toBe('redo');
  });

  it('blocks shortcuts other than Escape when a blocking confirmation modal is open', () => {
    expect(
      resolveGlobalShortcutAction({
        key: 'o',
        ctrlOrMeta: true,
        shift: false,
        isEditable: false,
        hasNativeSelection: false,
        hasBlockingModal: true,
      }),
    ).toBe('ignore');
  });
});
