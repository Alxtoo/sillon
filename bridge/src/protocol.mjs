import { AsyncLocalStorage } from 'node:async_hooks';

// Propagates cancellation through youtubei.js to every fetch in this handler.
export const requestContext = new AsyncLocalStorage();

import { createInterface } from 'node:readline';
import { redact, sanitize } from './redact.mjs';

export const PROTOCOL_VERSION = 1;

export class BridgeError extends Error {
  constructor(kind, message, retryable = false) {
    super(message);
    this.kind = kind;
    this.retryable = retryable;
  }
}

export function toWireError(e) {
  try {
    if (e instanceof BridgeError) return { kind: e.kind, message: redact(e.message), retryable: e.retryable };
    return { kind: 'internal', message: redact(e?.message ?? String(e)), retryable: false };
  } catch {
    return { kind: 'internal', message: 'internal error', retryable: false };
  }
}

/** Serves NDJSON requests from `input`, writing responses and events to `output`. */
export function startServer({ input, output, handlers }) {
  const write = (obj) => output.write(JSON.stringify(obj) + '\n');
  const emit = (event, data = {}) => write({ event, data: event === 'log' ? sanitize(data) : data });
  const rl = createInterface({ input, crlfDelay: Infinity });
  const active = new Map();
  rl.on('line', async (line) => {
    if (!line.trim()) return;
    let msg;
    try {
      msg = JSON.parse(line);
    } catch {
      emit('log', { level: 'error', message: 'unparseable request line' });
      return;
    }
    const { id, method, params = {} } = msg ?? {};
    if (!Number.isSafeInteger(id) || id < 0 || typeof method !== 'string') {
      emit('log', { level: 'error', message: 'request without numeric id or method' });
      return;
    }
    if (method.startsWith('__')) {
      write({ id, ok: false, error: toWireError(new BridgeError('bad_request', 'private method')) });
      return;
    }
    if (method === 'cancel') {
      if (!Number.isSafeInteger(params?.id) || params.id < 0 || params.id === id) {
        write({ id, ok: false, error: toWireError(new BridgeError('bad_request', 'invalid cancellation')) });
        return;
      }
      const operation = active.get(params.id);
      operation?.controller.abort();
      await operation?.done;
      write({ id, ok: true, result: { completed: true } });
      return;
    }
    const handler = Object.hasOwn(handlers, method) ? handlers[method] : undefined;
    if (params === null || typeof params !== 'object' || Array.isArray(params)) {
      write({ id, ok: false, error: toWireError(new BridgeError('bad_request', 'params must be an object')) });
      return;
    }
    if (typeof handler !== 'function') {
      write({ id, ok: false, error: toWireError(new BridgeError('bad_request', `unknown method ${method}`)) });
      return;
    }
    const controller = new AbortController();
    const done = requestContext.run(controller.signal, async () => {
      // Defer invocation until the operation is registered, including synchronous handlers.
      await Promise.resolve();
      try {
        const result = await handler(params, { emit, signal: controller.signal });
        write({ id, ok: true, result: result ?? null });
      } catch (e) {
        write({ id, ok: false, error: toWireError(e) });
      } finally { active.delete(id); }
    });
    active.set(id, { controller, done });
    await done;
  });
  return { emit, closed: new Promise((resolve) => rl.once('close', resolve)) };
}
