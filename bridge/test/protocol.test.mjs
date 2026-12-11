import { test } from 'node:test';
import assert from 'node:assert/strict';
import { PassThrough } from 'node:stream';
import { spawnSync } from 'node:child_process';
import { runInNewContext } from 'node:vm';
import { inspect } from 'node:util';
import pkg from '../package.json' with { type: 'json' };
import { startServer, BridgeError, toWireError } from '../src/protocol.mjs';
import { captureConsole } from '../src/console.mjs';

test('main answers hello on stdout and exits cleanly on stdin close', () => {
  const child = spawnSync(process.execPath, ['src/main.mjs'], {
    cwd: new URL('../', import.meta.url), encoding: 'utf8', timeout: 30000,
    input: JSON.stringify({ id: 1, method: 'hello', params: {} }) + '\n',
  });
  assert.ifError(child.error);
  assert.equal(child.status, 0);
  assert.equal(child.stderr, '');
  assert.deepEqual(JSON.parse(child.stdout), {
    id: 1, ok: true, result: { protocol: 1, youtubei: '18.1.0' },
  });
});

test('all Console output stays off process stdout', () => {
  const child = spawnSync(process.execPath, ['--input-type=module'], {
    cwd: new URL('../', import.meta.url), encoding: 'utf8', timeout: 5000,
    input: `import { captureConsole } from './src/console.mjs';
      captureConsole();
      console.log('Cookie: SID=fake-log');
      console.dir({ name: 'SID', value: 'fake-dir' });
      console.table([{ poToken: 'fake-table' }]);
      console.assert(false, 'Authorization: fake-assert');
      console.trace('SAPISID=fake-trace');`,
  });
  assert.ifError(child.error);
  assert.equal(child.status, 0);
  assert.equal(child.stdout, '');
  assert.ok(child.stderr.includes('[REDACTED]'));
  assert.ok(!child.stderr.includes('fake-'));
});

test('Node pin and pretest reject other versions', () => {
  assert.equal(pkg.engines.node, '24.4.0');
  const code = /^node -e "(.*)"$/.exec(pkg.scripts.pretest)[1];
  for (const version of ['v24.4.0', 'v24.4.1', 'v22.0.0']) {
    let exitCode = 0;
    runInNewContext(code, { process: { version, exit: (code) => { exitCode = code; } }, console: { error() {} } });
    assert.equal(exitCode, version === 'v24.4.0' ? 0 : 1);
  }
});

function harness(handlers) {
  const input = new PassThrough();
  const output = new PassThrough();
  const lines = [];
  let buf = '';
  output.on('data', (d) => {
    buf += d;
    let i;
    while ((i = buf.indexOf('\n')) >= 0) {
      lines.push(JSON.parse(buf.slice(0, i)));
      buf = buf.slice(i + 1);
    }
  });
  const server = startServer({ input, output, handlers });
  const send = (obj) => input.write(JSON.stringify(obj) + '\n');
  const next = async (pred) => {
    for (let t = 0; t < 400; t++) {
      const found = lines.find(pred);
      if (found) return found;
      await new Promise((r) => setTimeout(r, 5));
    }
    throw new Error('no matching line');
  };
  return { send, next, lines, input, server };
}

test('private method names are rejected before handler lookup', async () => {
  let accessed = false;
  const h = harness({ get __debugState() { accessed = true; return () => ({}); } });
  h.send({ id: 1, method: '__debugState', params: {} });
  const response = await h.next(line => line.id === 1);
  assert.equal(response.ok, false);
  assert.equal(response.error.kind, 'bad_request');
  assert.equal(accessed, false);
  h.input.end();
  await h.server.closed;
});

test('answers a request with its id and result', async () => {
  const h = harness({ echo: async (p) => p });
  h.send({ id: 7, method: 'echo', params: { a: 1 } });
  assert.deepEqual(await h.next((l) => l.id === 7), { id: 7, ok: true, result: { a: 1 } });
});

test('maps BridgeError to a wire error', async () => {
  const h = harness({ fail: async () => { throw new BridgeError('unplayable', 'gone', false); } });
  h.send({ id: 1, method: 'fail' });
  assert.deepEqual(await h.next((l) => l.id === 1), {
    id: 1, ok: false, error: { kind: 'unplayable', message: 'gone', retryable: false },
  });
});

test('unknown method is bad_request and does not touch prototype keys', async () => {
  const h = harness({});
  h.send({ id: 2, method: 'toString' });
  const res = await h.next((l) => l.id === 2);
  assert.equal(res.error.kind, 'bad_request');
});

test('unexpected errors are internal and redacted', async () => {
  const h = harness({ boom: async () => { throw new Error('failed with Cookie: SAPISID=abc'); } });
  h.send({ id: 3, method: 'boom' });
  const res = await h.next((l) => l.id === 3);
  assert.equal(res.error.kind, 'internal');
  assert.ok(!res.error.message.includes('abc'));
});

test('a slow request does not block a fast one', async () => {
  const h = harness({
    slow: () => new Promise((r) => setTimeout(() => r('slow'), 100)),
    fast: async () => 'fast',
  });
  h.send({ id: 10, method: 'slow' });
  h.send({ id: 11, method: 'fast' });
  await h.next((l) => l.id === 11);
  assert.equal(h.lines.findIndex((l) => l.id === 10), -1);
});

test('malformed lines produce a log event, not a crash', async () => {
  const h = harness({ echo: async (p) => p });
  h.input.write('{not json\n');
  h.send({ id: 4, method: 'echo', params: {} });
  await h.next((l) => l.id === 4);
  assert.ok(h.lines.some((l) => l.event === 'log'));
});

test('console output never reaches the protocol stream', async () => {
  const stderr = new PassThrough();
  let errText = '';
  stderr.on('data', (d) => { errText += d; });
  const restore = captureConsole(stderr);
  try {
    const h = harness({ noisy: async () => { console.log('library says Cookie: SID=leak'); return 'ok'; } });
    h.send({ id: 5, method: 'noisy' });
    assert.deepEqual(await h.next((l) => l.id === 5), { id: 5, ok: true, result: 'ok' });
    assert.ok(errText.includes('library says'));
    assert.ok(!errText.includes('leak'));
  } finally {
    restore();
  }
});

test('unknown method messages redact fake secrets', async () => {
  const h = harness({});
  h.send({ id: 12, method: 'missing Cookie: SID=fake-method-secret' });
  const res = await h.next((l) => l.id === 12);
  assert.equal(res.error.kind, 'bad_request');
  assert.ok(!JSON.stringify(res).includes('fake-method-secret'));
  h.input.end();
});

test('console log, dir and table redact structured values and formatting', async () => {
  const stderr = new PassThrough();
  let text = '';
  stderr.on('data', (chunk) => { text += chunk; });
  const original = console;
  const restore = captureConsole(stderr);
  try {
    console.log('Cookie: %s', 'custom=fake-format');
    console.dir({ name: 'SID', value: 'fake-dir' });
    console.table([{ name: 'APISID', value: 'fake-table', poToken: 'fake-token' }]);
    console.log({ authorization: 'fake-object' });
    await new Promise((resolve) => setImmediate(resolve));
    assert.ok(!text.includes('fake-'), text);
    assert.ok(text.includes('[REDACTED]'));
  } finally { restore(); }
  assert.equal(console, original);
});

test('rejects invalid params without invoking the handler and closes on EOF', async () => {
  const h = harness({ echo: () => { throw new Error('must not run'); } });
  for (const [id, params] of [[21, null], [22, []], [23, 'text']]) {
    h.send({ id, method: 'echo', params });
    assert.equal((await h.next((l) => l.id === id)).error.kind, 'bad_request');
  }
  h.input.end();
  await h.server.closed;
});

test('console preserves formatting until final text redaction', async () => {
  const stderr = new PassThrough();
  let text = '';
  stderr.on('data', (chunk) => { text += chunk; });
  const restore = captureConsole(stderr);
  try {
    console.log('SAPISIDHASH %s', '17_fake-format-hash');
    await new Promise((resolve) => setImmediate(resolve));
    assert.ok(!text.includes('fake-format-hash'), text);
  } finally { restore(); }
});

test('invalid ids and malformed requests never invoke handlers or echo input', async () => {
  let calls = 0;
  const h = harness({ echo: () => { calls++; } });
  for (const id of [-1, 1.5, Number.MAX_SAFE_INTEGER + 1, 'fake-id']) {
    h.send({ id, method: 'echo' });
  }
  h.input.write('null\n[]\n\n');
  h.input.end();
  await h.server.closed;
  assert.equal(calls, 0);
  assert.equal(h.lines.length, 6);
  assert.ok(h.lines.every((line) => line.event === 'log'));
  assert.ok(!JSON.stringify(h.lines).includes('fake-id'));
});

test('handlers emit events and preserve retryable BridgeErrors', async () => {
  const h = harness({ fail: async (_, { emit }) => {
    emit('ready', { count: 1 });
    throw new BridgeError('network', 'SAPISID=fake-error', true);
  } });
  h.send({ id: 30, method: 'fail' });
  const response = await h.next((line) => line.id === 30);
  assert.deepEqual(h.lines[0], { event: 'ready', data: { count: 1 } });
  assert.deepEqual(response.error, { kind: 'network', message: 'SAPISID=[redacted]', retryable: true });
  h.input.end();
});

test('T6-R1 console.dir sanitizes function properties including nested functions', async () => {
  const stderr = new PassThrough();
  let text = '';
  stderr.on('data', (chunk) => { text += chunk; });
  const value = Object.assign(function demo() {}, { sapisid: 'fake-function-secret' });
  const restore = captureConsole(stderr);
  try {
    console.dir(value);
    console.dir({ nested: value });
    await new Promise((resolve) => setImmediate(resolve));
    assert.ok(text.includes('[REDACTED]'));
    assert.ok(!text.includes('fake-function-secret'));
  } finally { restore(); }
});

test('T6-R1 console.log never invokes custom inspectors on functions or objects', async () => {
  const stderr = new PassThrough();
  let text = '';
  let inspections = 0;
  stderr.on('data', (chunk) => { text += chunk; });
  const hook = () => { inspections++; return { name: 'SID', value: 'fake-inspector-secret' }; };
  const fn = Object.assign(function demo() {}, { [inspect.custom]: hook });
  const restore = captureConsole(stderr);
  try {
    console.log(fn);
    console.log({ nested: fn, [inspect.custom]: hook });
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(inspections, 0);
    assert.ok(!text.includes('fake-inspector-secret'));
  } finally { restore(); }
});

test('T6-R2 log events sanitize text and structured data before serialization', () => {
  const h = harness({});
  try {
    h.server.emit('log', { message: 'SAPISID=fake-event-cookie', poToken: 'fake-event-token',
      nested: { name: 'SID', value: 'fake-event-jar' } });
    assert.deepEqual(h.lines[0], { event: 'log', data: {
      message: 'SAPISID=[redacted]', poToken: '[REDACTED]', nested: { name: 'SID', value: '[REDACTED]' },
    } });
  } finally { h.input.end(); }
});

test('T6-R2 cookies.updated events and ordinary responses preserve their data', async () => {
  const data = { cookies: [{ name: 'SID', value: 'fake-wire-cookie' }], poToken: 'fake-wire-token' };
  const h = harness({ echo: (params, { emit }) => { emit('cookies.updated', params); return params; } });
  try {
    h.send({ id: 40, method: 'echo', params: data });
    assert.deepEqual(await h.next((line) => line.id === 40), { id: 40, ok: true, result: data });
    assert.deepEqual(h.lines[0], { event: 'cookies.updated', data });
  } finally { h.input.end(); }
});

test('T6-R3 error normalization guards getters and string conversion', () => {
  const revoked = Proxy.revocable({}, {});
  revoked.revoke();
  for (const value of [Object.create(null), revoked.proxy,
    { get message() { throw new Error('fake-getter'); } },
    { toString() { throw new Error('fake-conversion'); } }]) {
    assert.deepEqual(toWireError(value), { kind: 'internal', message: 'internal error', retryable: false });
  }
});

test('T6-R3 unstringifiable thrown values respond and allow the next request', async () => {
  const h = harness({ fail: () => { throw Object.create(null); }, echo: (params) => params });
  try {
    h.send({ id: 41, method: 'fail' });
    assert.deepEqual(await h.next((line) => line.id === 41), {
      id: 41, ok: false, error: { kind: 'internal', message: 'internal error', retryable: false },
    });
    h.send({ id: 42, method: 'echo', params: { next: true } });
    assert.deepEqual(await h.next((line) => line.id === 42), { id: 42, ok: true, result: { next: true } });
  } finally { h.input.end(); }
});


test('cancel aborts all handler fetches and acknowledges only after handler completion', async () => {
  const { cookieFetch } = await import('../src/session.mjs');
  const { CookieJar } = await import('../src/cookies.mjs');
  let release, entered, aborted;
  const started = new Promise(r => { entered = r; });
  const abortSeen = new Promise(r => { aborted = r; });
  const held = new Promise(r => { release = r; });
  let calls = 0;
  const fakeFetch = cookieFetch(new CookieJar([]), { baseFetch: async request => {
    calls++;
    request.signal.addEventListener('abort', aborted, { once: true });
    entered();
    await held;
    request.signal.throwIfAborted();
    return new Response('{}');
  } });
  const h = harness({ slow: async () => {
    try { await fakeFetch('https://fake.invalid/'); } catch { /* attempt chained fetch */ }
    await assert.rejects(fakeFetch('https://fake.invalid/'));
    return null;
  } });
  h.send({ id: 50, method: 'slow' });
  await started;
  h.send({ id: 51, method: 'cancel', params: { id: 50 } });
  await abortSeen;
  assert.equal(h.lines.some(l => l.id === 51), false);
  release();
  assert.deepEqual((await h.next(l => l.id === 51)).result, { completed: true });
  assert.equal(calls, 1);
  assert.ok(h.lines.findIndex(l => l.id === 50) < h.lines.findIndex(l => l.id === 51));
  h.input.end();
});
