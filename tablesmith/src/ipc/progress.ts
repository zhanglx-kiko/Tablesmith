import { Channel } from '@tauri-apps/api/core';
import type { TaskProgressPayload } from '../types';

let taskSeq = 0;

export function createTaskId(prefix = 'task'): string {
  taskSeq += 1;
  const rand = Math.random().toString(36).slice(2, 8);
  return `${prefix}_${Date.now()}_${taskSeq}_${rand}`;
}

export function createProgressChannel(
  onProgress?: (payload: TaskProgressPayload) => void,
): Channel<TaskProgressPayload> {
  const channel = new Channel<TaskProgressPayload>();
  channel.onmessage = (payload: TaskProgressPayload): void => {
    onProgress?.(payload);
  };
  return channel;
}
