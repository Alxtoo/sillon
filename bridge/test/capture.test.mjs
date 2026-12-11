import { test } from 'node:test';
import assert from 'node:assert/strict';
import { YTNodes } from 'youtubei.js';
import { createCaptureHandler } from '../src/capture.mjs';
import { createHandlers } from '../src/handlers.mjs';
import { handlersWithSession } from './helpers.mjs';
import { LIBRARY } from '../src/browse.mjs';

const cases = [
  [{ name: 'home' }, '/browse', { browseId: 'FEmusic_home' }],
  [{ name: 'search', query: ' daft punk ' }, '/search', { query: 'daft punk' }],
  [{ name: 'suggestions', query: ' daft ' }, '/music/get_search_suggestions', { input: 'daft' }],
  [{ name: 'playlist', id: 'PLabc' }, '/browse', { browseId: 'VLPLabc' }],
  [{ name: 'playlist', id: 'VLPLabc' }, '/browse', { browseId: 'VLPLabc' }],
  [{ name: 'playlist', id: 'LM' }, '/browse', { browseId: 'VLLM' }],
  [{ name: 'album', id: 'MPREabcd' }, '/browse', { browseId: 'MPREabcd' }],
  [{ name: 'artist', id: 'UC' + 'a'.repeat(22) }, '/browse', { browseId: 'UC' + 'a'.repeat(22) }],
  ...Object.entries(LIBRARY).map(([section, browseId]) => [{ name: 'library', section }, '/browse', { browseId }]),
  [{ name: 'history' }, '/browse', { browseId: 'FEmusic_history' }],
  [{ name: 'next', video_id: 'aaaaaaaaaaa' }, '/next', { videoId: 'aaaaaaaaaaa', racyCheckOk: false, contentCheckOk: false }],
];

test('capture requires explicit mode and returns only sanitized data', async () => {
  assert.equal(Object.hasOwn(createHandlers(), 'fixture.capture'), false);
  assert.equal(Object.hasOwn(createHandlers({ fixtureCapture: 'true' }), 'fixture.capture'), false);
  const calls = [];
  const h = await handlersWithSession({ actions: { execute: async (...args) => {
    calls.push(args); return { data: { responseContext: { visitorData: 'private' }, name: 'Private owner' } };
  } } }, { fixtureCapture: true });
  for (const [params, path, args] of cases) {
    const result = await h['fixture.capture'](params);
    assert.deepEqual(calls.at(-1), [path, { ...args, client: 'YTMUSIC' }]);
    assert.deepEqual(result, { raw: { name: 'x-1' }, unknown_enums: [] });
  }
});

test('capture request payloads match installed endpoint builders', () => {
  for (const [, path, args] of cases) {
    if (path === '/music/get_search_suggestions') continue; // Music.getSearchSuggestions calls actions directly.
    const key = path === '/browse' ? 'browseEndpoint' : path === '/search' ? 'searchEndpoint' : 'watchNextEndpoint';
    const endpoint = new YTNodes.NavigationEndpoint({ [key]: args });
    const calls = [];
    endpoint.call({ execute: (...args) => calls.push(args) }, { client: 'YTMUSIC' });
    assert.equal('/' + calls[0][0].replace(/^\//, ''), path);
    assert.deepEqual(calls[0][1], { ...args, client: 'YTMUSIC' });
  }
});

test('invalid capture params make zero upstream calls for every parameterized name', async () => {
  let calls = 0;
  const capture = createCaptureHandler({ requireSession: () => { calls++; return {}; } });
  for (const name of [undefined, null, 42, {}, [], '', 'toString', 'constructor', '__proto__', 'unknown']) {
    await assert.rejects(capture({ name }), { kind: 'bad_request' });
  }
  await assert.rejects(capture(null), { kind: 'bad_request' });
  for (const name of ['search', 'suggestions']) {
    for (const query of [undefined, null, 42, {}, [], '', ' ', 'x'.repeat(201)]) {
      await assert.rejects(capture({ name, query }), { kind: 'bad_request' });
    }
  }
  for (const name of ['playlist', 'album', 'artist']) {
    for (const id of [undefined, null, 42, {}, [], '', 'bad/id', 'x'.repeat(90), 'VL']) {
      await assert.rejects(capture({ name, id }), { kind: 'bad_request' });
    }
  }
  for (const section of [undefined, null, 42, {}, [], '', 'toString', 'constructor', '__proto__', 'unknown']) {
    await assert.rejects(capture({ name: 'library', section }), { kind: 'bad_request' });
  }
  for (const video_id of [undefined, null, 42, {}, [], '', 'short', 'a'.repeat(12), 'aaaaaaaaaa/']) {
    await assert.rejects(capture({ name: 'next', video_id }), { kind: 'bad_request' });
  }
  assert.equal(calls, 0);
});

test('capture requires a session and classifies upstream errors', async () => {
  const h = createHandlers({ fixtureCapture: true });
  await assert.rejects(h['fixture.capture']({ name: 'home' }), { kind: 'auth_expired' });
  const capture = createCaptureHandler({ requireSession: () => ({ actions: { execute: async () => { throw new Error('private error'); } } }) });
  await assert.rejects(capture({ name: 'home' }), e => e.kind === 'upstream' && !e.message.includes('private error'));
});

test('capture mode is enforced by the bridge entry point without a session', async () => {
  const { spawnSync } = await import('node:child_process');
  for (const args of [[], ['--fixture-capture']]) {
    const child = spawnSync(process.execPath, ['src/main.mjs', ...args], {
      cwd: new URL('../', import.meta.url), encoding: 'utf8', timeout: 5000,
      input: JSON.stringify({ id: 1, method: 'fixture.capture', params: { name: 'home' } }) + '\n',
    });
    assert.ifError(child.error);
    assert.equal(child.status, 0);
    assert.equal(child.stderr, '');
    const reply = JSON.parse(child.stdout);
    assert.equal(reply.ok, false);
    assert.equal(reply.error.kind, args.length ? 'auth_expired' : 'bad_request');
  }
});

test('capture reports unknown enums separately and deduplicates them', async () => {
  const capture = createCaptureHandler({ requireSession: () => ({ actions: { execute: async () => ({
    data: { owner: { type: 'PRIVATE_OWNER' }, duplicate: { type: 'PRIVATE_OWNER' }, style: 'PRIVATE_STYLE' }
  }) } }) });
  const result = await capture({ name: 'home' });
  assert.deepEqual(result.unknown_enums, [{ key: 'type', value: 'PRIVATE_OWNER' }, { key: 'style', value: 'PRIVATE_STYLE' }]);
  assert.ok(!JSON.stringify(result.raw).includes('PRIVATE_'));
});
