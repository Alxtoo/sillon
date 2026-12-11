import { test, mock } from 'node:test';
import assert from 'node:assert/strict';
import { BG } from 'bgutils-js';
import { generatePoToken } from '../src/po-token.mjs';
const yt = () => ({ session: { context: { client: { visitorData: 'fake-visitor' } }, player: {} } });
const deferred = () => { let resolve; const promise = new Promise(a => { resolve = a; }); return { promise, resolve }; };
const challenge = [['fake-message', ['void 0;'], [], 'fake-hash', 'fake-program', 'fake-global']];

test('PO token shares work, retains globals after timeout, queues other visitors and cleans up', async () => {
  const savedWindow = Object.getOwnPropertyDescriptor(globalThis, 'window');
  const savedDocument = Object.getOwnPropertyDescriptor(globalThis, 'document');
  const entered = deferred(), release = deferred();
  let calls = 0, closed = 0;
  const fakeFetch = async (url, init) => {
    assert.equal(JSON.parse(init.body)[0], 'O43z0dpjhgX20SCx4KAo');
    if (url.endsWith('/GenerateIT')) return Response.json([btoa('fake-integrity'), 100, 10, 'fake-fallback']);
    assert.ok(url.endsWith('/Create'));
    calls++;
    const window = globalThis.window;
    const close = window.happyDOM.close.bind(window.happyDOM);
    window.happyDOM.close = async () => { closed++; await close(); };
    if (calls === 1) { entered.resolve(window); await release.promise; }
    return Response.json(challenge);
  };
  const client = mock.method(BG.BotGuardClient, 'create', async () => ({ snapshot: async ({ webPoSignalOutput }) => {
    webPoSignalOutput.push(() => () => new TextEncoder().encode('fake-po-token'));
    return 'fake-snapshot';
  } }));
  try {
    const first = yt(), second = yt();
    const short = generatePoToken(first, { fetchImpl: fakeFetch, timeoutMs: 20 });
    const rejected = assert.rejects(short, /BotGuard timed out/);
    const shared = generatePoToken(first, { fetchImpl: fakeFetch, timeoutMs: 2000 });
    const activeWindow = await entered.promise;
    const queued = generatePoToken(second, { fetchImpl: fakeFetch, timeoutMs: 2000 });
    await rejected;
    assert.equal(globalThis.window, activeWindow);
    assert.equal(closed, 0); assert.equal(calls, 1);
    release.resolve();
    assert.deepEqual(await Promise.all([shared, queued]), [true, true]);
    assert.equal(calls, 2); assert.equal(closed, 2);
    assert.ok(first.session.po_token === btoa('fake-po-token'));
    assert.equal(first.session.player.po_token, first.session.po_token);
    assert.equal(second.session.po_token, first.session.po_token);
    assert.deepEqual(Object.getOwnPropertyDescriptor(globalThis, 'window'), savedWindow);
    assert.deepEqual(Object.getOwnPropertyDescriptor(globalThis, 'document'), savedDocument);
  } finally { release.resolve(); client.mock.restore(); }
});
test('PO failure restores globals, closes DOM and permits retry', async () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'window');
  let closed = 0;
  const fetchImpl = async () => {
    const window = globalThis.window, close = window.happyDOM.close.bind(window.happyDOM);
    window.happyDOM.close = async () => { closed++; await close(); };
    return Response.json([]);
  };
  const session = yt();
  await assert.rejects(generatePoToken(session, { fetchImpl }), /no interpreter/);
  await assert.rejects(generatePoToken(session, { fetchImpl }), /no interpreter/);
  assert.equal(closed, 2);
  assert.deepEqual(Object.getOwnPropertyDescriptor(globalThis, 'window'), original);
});
