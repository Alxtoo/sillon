import { readFileSync } from 'node:fs';
import { isDeepStrictEqual } from 'node:util';
import { createInterface } from 'node:readline';

let sessions = 0;
let cookies = [];
let generation;
let expectedCall;
const PROTOCOL = Number(process.argv[2] ?? 1);
const out = (o) => process.stdout.write(JSON.stringify(o) + '\n');
const rl = createInterface({ input: process.stdin });
rl.on('line', (line) => {
  const { id, method, params } = JSON.parse(line);
  if (method === 'expect.call') {
    expectedCall = params;
    return out({ id, ok: true, result: null });
  }
  if (method === 'more') return out({ id, ok: false, error: { kind: 'cursor_expired', message: 'cursor expired', retryable: false } });
  if (method === 'shelf' && Object.hasOwn(params, 'params') && typeof params.params !== 'string') {
    return out({ id, ok: false, error: { kind: 'bad_request', message: 'invalid params', retryable: false } });
  }
  if (expectedCall) {
    const expected = expectedCall;
    expectedCall = undefined;
    if (method !== expected.method || !isDeepStrictEqual(params, expected.params)) {
      return out({ id, ok: false, error: { kind: 'bad_request', message: 'unexpected call', retryable: false } });
    }
    return out({ id, ok: true, result: expected.result });
  }
  switch (method) {
    case 'hello': return out({ id, ok: true, result: { protocol: PROTOCOL, youtubei: 'fake' } });
    case 'session.current': return out({ id, ok: true, result: cookies });
    case 'session.count': return out({ id, ok: true, result: sessions });
    case 'session.set':
      sessions++;
      cookies = params.cookies;
      generation = params.session_generation;
      out({ event: 'log', data: { level: 'info', message: `session with ${params.cookies.length} cookies` } });
      return out({ id, ok: true, result: { signed_in: true, session_generation: generation } });
    case 'session.refresh': return out({ id, ok: true, result: null });
    case 'stream.resolve':
      if (params.video_id !== 'fakevideo01') return out({ id, ok: false, error: { kind: 'bad_request', message: 'wrong video_id', retryable: false } });
      return out({ id, ok: true, result: JSON.parse(readFileSync(new URL('../../../../bridge/fixtures/stream.resolve.json', import.meta.url), 'utf8')) });
    case 'echo': return out({ id, ok: true, result: params });
    case 'pid': return out({ id, ok: true, result: process.pid });
    case 'rotate.burst': {
      const messages = [{ event: 'cookies.updated', data: { cookies: params.cookies, session_generation: generation } }];
      for (let i = 0; i < 96; i++) messages.push({ event: 'noise' });
      messages.push({ id, ok: true, result: null });
      return process.stdout.write(messages.map((message) => JSON.stringify(message) + '\n').join(''));
    }
    case 'rotate':
      out({ event: 'cookies.updated', data: { cookies: params.cookies, session_generation: generation } });
      return out({ id, ok: true, result: null });
    case 'crash': process.exit(3);
    default: return out({ id, ok: false, error: { kind: 'bad_request', message: 'unknown', retryable: false } });
  }
});
rl.on('close', () => process.exit(0));
