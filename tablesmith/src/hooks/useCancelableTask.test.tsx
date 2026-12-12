// @vitest-environment jsdom
import React, { useEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { act } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { useCancelableTask, type CancelableTaskHandle } from './useCancelableTask';

vi.mock('../ipc/client', () => ({
  cancelTask: vi.fn().mockResolvedValue(true),
}));

(globalThis as unknown as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

describe('useCancelableTask', () => {
  it('returns a referentially stable handle across re-renders to prevent useEffect loops', async () => {
    const handles: CancelableTaskHandle[] = [];
    let effectRuns = 0;

    const Harness: React.FC<{ tick: number }> = ({ tick }) => {
      const task = useCancelableTask();
      const [items, setItems] = useState<number[]>([]);
      handles.push(task);

      useEffect(() => {
        effectRuns += 1;
        setItems((prev) => (prev.length === 0 ? prev : []));
      }, [task]);

      return React.createElement('div', null, `${tick}:${items.length}`);
    };

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    await act(async () => {
      root.render(React.createElement(Harness, { tick: 1 }));
    });
    await act(async () => {
      root.render(React.createElement(Harness, { tick: 2 }));
    });

    expect(handles.length).toBeGreaterThanOrEqual(2);
    expect(handles[0]).toBe(handles[1]);
    expect(effectRuns).toBe(1);

    await act(async () => {
      root.unmount();
    });
    container.remove();
  });
});
