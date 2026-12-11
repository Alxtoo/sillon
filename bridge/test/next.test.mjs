import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { handlersWithSession } from './helpers.mjs';

test('next maps getUpNext through tracksFromPanel', async () => {
  const calls = [];
  const yt = { music: { getUpNext: async (id, automix) => {
    calls.push([id, automix]);
    return { playlist_id: 'RDAMVMaaaaaaaaaaa', contents: [
      { video_id: 'aaaaaaaaaaa', title: { toString: () => 'Seed Track' },
        artists: [{ name: 'Artist A', channel_id: 'UCaaaaaaaaaaaaaaaaaaaaaa' }],
        album: { id: 'MPREb_fakealbum', name: 'Album' }, duration: { seconds: 185 },
        thumbnail: [{ url: 'https://lh3.googleusercontent.com/fake=w544-h544', width: 544 }] },
      { video_id: 'bbbbbbbbbbb', title: { toString: () => 'Radio Pick' }, author: 'Artist B', duration: {} },
    ] };
  } } };
  const handlers = await handlersWithSession(yt);
  const result = await handlers.next({ video_id: 'aaaaaaaaaaa' });
  assert.deepEqual(calls, [['aaaaaaaaaaa', true]]);
  const fixture = JSON.parse(await readFile(new URL('../fixtures/next.json', import.meta.url), 'utf8'));
  assert.deepEqual(result, fixture);
});

test('next rejects malformed ids and needs a session', async () => {
  const handlers = await handlersWithSession(null);
  await assert.rejects(handlers.next({ video_id: 'bad' }), { kind: 'bad_request' });
  await assert.rejects(handlers.next({ video_id: 'aaaaaaaaaaa' }), { kind: 'auth_expired' });
});

test('next classifies getUpNext failures', async () => {
  const handlers = await handlersWithSession({ music: { getUpNext: async () => {
    throw new TypeError('synthetic network failure');
  } } });
  await assert.rejects(handlers.next({ video_id: 'aaaaaaaaaaa' }), { kind: 'network', retryable: true });
});
