import type { FormulaSheetPatch, RawWorkbook } from '../../types';
import type { WorkerRequest, WorkerResponse } from './spreadsheetFallback.worker';

const IDLE_TERMINATE_MS = 30_000;
const CHUNK_ROWS = 50_000;

let workerInstance: Worker | null = null;
let idleTimer: number | null = null;
let requestSeq = 0;

function resetIdleTimer(): void {
  if (idleTimer !== null) {
    window.clearTimeout(idleTimer);
  }
  idleTimer = window.setTimeout(() => {
    terminateFallbackWorker();
  }, IDLE_TERMINATE_MS);
}

function getWorker(): Worker {
  if (!workerInstance) {
    workerInstance = new Worker(
      new URL('./spreadsheetFallback.worker.ts', import.meta.url),
      { type: 'module' },
    );
  }
  resetIdleTimer();
  return workerInstance;
}

export function terminateFallbackWorker(): void {
  if (idleTimer !== null) {
    window.clearTimeout(idleTimer);
    idleTimer = null;
  }
  if (workerInstance) {
    workerInstance.terminate();
    workerInstance = null;
  }
}

export async function parseFallbackWorkbookChunks(
  bytes: ArrayBuffer,
  onChunk: (workbook: RawWorkbook, chunkIndex: number, isLastChunk: boolean) => Promise<void>,
): Promise<void> {
  const worker = getWorker();
  requestSeq += 1;
  const id = requestSeq;

  const chunks: Array<{ workbook: RawWorkbook; chunkIndex: number; isLastChunk: boolean }> = [];

  await new Promise<void>((resolve, reject) => {
    const onMessage = (event: MessageEvent<WorkerResponse>): void => {
      const msg = event.data;
      if (msg.id !== id) return;
      if (msg.kind === 'error') {
        worker.removeEventListener('message', onMessage);
        worker.removeEventListener('error', onError);
        reject(new Error(msg.message));
        return;
      }
      if (msg.kind === 'workbookChunk') {
        chunks.push({
          workbook: msg.workbook,
          chunkIndex: msg.chunkIndex,
          isLastChunk: msg.isLastChunk,
        });
        if (msg.isLastChunk) {
          worker.removeEventListener('message', onMessage);
          worker.removeEventListener('error', onError);
          resolve();
        }
      }
    };
    const onError = (err: ErrorEvent): void => {
      worker.removeEventListener('message', onMessage);
      worker.removeEventListener('error', onError);
      reject(new Error(err.message || '兜底解析线程异常'));
    };

    worker.addEventListener('message', onMessage);
    worker.addEventListener('error', onError);
    const req: WorkerRequest = { id, kind: 'parseWorkbook', bytes, chunkSize: CHUNK_ROWS };
    worker.postMessage(req, [bytes]);
  });

  resetIdleTimer();
  for (const ch of chunks) {
    await onChunk(ch.workbook, ch.chunkIndex, ch.isLastChunk);
  }
}

export async function extractFallbackFormulas(
  bytes: ArrayBuffer,
  sheetNames: string[],
): Promise<FormulaSheetPatch[]> {
  const worker = getWorker();
  requestSeq += 1;
  const id = requestSeq;

  const patches = await new Promise<FormulaSheetPatch[]>((resolve, reject) => {
    const onMessage = (event: MessageEvent<WorkerResponse>): void => {
      const msg = event.data;
      if (msg.id !== id) return;
      worker.removeEventListener('message', onMessage);
      worker.removeEventListener('error', onError);
      if (msg.kind === 'error') {
        reject(new Error(msg.message));
      } else if (msg.kind === 'formulas') {
        resolve(msg.patches);
      }
    };
    const onError = (err: ErrorEvent): void => {
      worker.removeEventListener('message', onMessage);
      worker.removeEventListener('error', onError);
      reject(new Error(err.message || '公式提取线程异常'));
    };
    worker.addEventListener('message', onMessage);
    worker.addEventListener('error', onError);
    const req: WorkerRequest = { id, kind: 'extractFormulas', bytes, sheetNames };
    worker.postMessage(req, [bytes]);
  });

  resetIdleTimer();
  return patches;
}
