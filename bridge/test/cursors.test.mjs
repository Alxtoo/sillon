import { test } from 'node:test';
import assert from 'node:assert/strict';
import { CursorStore, nextPage } from '../src/cursors.mjs';
import { handlersWithSession, fakeCookies } from './helpers.mjs';

const song = { type: 'MusicResponsiveListItem', item_type: 'song', id: 'aaaaaaaaaaa', title: 'Track', playlist_set_video_id: 'entry-a' };
const ctx = { emit() {} };
const sourceOf = next => ({ getContinuation: async () => next });

test('ids are unique, random-looking and evict the oldest past the limit', () => {
  const store = new CursorStore(2);
  const source = {};
  const a = store.put('entries', source), b = store.put('entries', source), c = store.put('entries', source);
  for (const id of [a, b, c]) assert.match(id, /^[0-9a-f]{16}$/);
  assert.equal(new Set([a, b, c]).size, 3);
  assert.equal(store.take(a), undefined);
  assert.deepEqual(store.take(b), { kind: 'entries', source });
  assert.ok(store.take(c));
  assert.ok(store.take(b), 'lookup does not consume a cursor');
});

for (const [kind, shapes] of [
  ['shelves', [{ sections: [{ title: 'Shelf', contents: [song] }] }, { contents: [{ title: 'Shelf', contents: [song] }] }]],
  ['items', [{ contents: { contents: [song] } }, { items: [song] }, { contents: [song] }]],
  ['entries', [{ items: [song] }, { contents: [song] }]],
]) {
  test(`nextPage maps ${kind} shapes and stores only continuing pages`, async () => {
    for (const shape of shapes) {
      const store = new CursorStore();
      const last = { ...shape, has_continuation: false };
      const first = { ...shape, has_continuation: true, ...sourceOf(last) };
      const result = await nextPage(kind, sourceOf(first), store);
      assert.match(result.cursor, /^[0-9a-f]{16}$/);
      assert.equal(result[kind].length, 1);
      if (kind === 'entries') {
        assert.equal(result.entries[0].track.video_id, song.id);
        assert.equal(result.entries[0].set_video_id, 'entry-a');
      } else if (kind === 'items') assert.equal(result.items[0].video_id, song.id);
      else assert.equal(result.shelves[0].items[0].video_id, song.id);
      for (const other of ['items', 'entries', 'shelves'].filter(k => k !== kind)) assert.deepEqual(result[other], []);
      const entry = store.take(result.cursor);
      assert.equal(entry.source, first);
      const final = await nextPage(entry.kind, entry.source, store);
      assert.deepEqual(final, { ...result, cursor: null });
    }
  });
}

test('expired_and_foreign_cursors_are_rejected', async () => {
  const h = await handlersWithSession({ music: {} });
  const expired = { kind: 'cursor_expired', message: 'cursor expired', retryable: false };
  await assert.rejects(h.more({ cursor: '0123456789abcdef' }), expired);
  const store = h.__debugState().cursors;
  const evicted = store.put('entries', {});
  for (let i = 0; i < 64; i++) store.put('entries', {});
  await assert.rejects(h.more({ cursor: evicted }), expired);
  const foreign = await handlersWithSession({ music: {} });
  const id = store.put('entries', {});
  await assert.rejects(foreign.more({ cursor: id }), expired);
  await h['session.set']({ cookies: fakeCookies }, ctx);
  await assert.rejects(h.more({ cursor: id }), expired);
});

test('more validates cursor types and requires a session', async () => {
  const h = await handlersWithSession(null);
  for (const cursor of [undefined, null, '', 'not a cursor', 'ABCDEF0123456789', 1234567890123456, ['0123456789abcdef']]) {
    await assert.rejects(h.more({ cursor }), { kind: 'bad_request' });
  }
  await assert.rejects(h.more({ cursor: '0123456789abcdef' }), { kind: 'auth_expired', message: 'no session' });
});

test('refresh retains the cursor store and more maps pages and classifies failures', async () => {
  const h = await handlersWithSession({ music: {} });
  const store = h.__debugState().cursors;
  const id = store.put('entries', sourceOf({ items: [song], has_continuation: false }));
  await h['session.refresh']({}, ctx);
  assert.equal(h.__debugState().cursors, store);
  assert.equal((await h.more({ cursor: id })).entries[0].set_video_id, 'entry-a');
  const broken = store.put('items', { getContinuation: async () => { throw new TypeError('offline'); } });
  await assert.rejects(h.more({ cursor: broken }), { kind: 'network', retryable: true });
});

test('in-flight more stores its result in the captured session only', async () => {
  const h = await handlersWithSession({ music: {} });
  const oldStore = h.__debugState().cursors;
  let finish;
  const pending = new Promise(resolve => { finish = resolve; });
  const id = oldStore.put('entries', { getContinuation: () => pending });
  const request = h.more({ cursor: id });
  await h['session.set']({ cookies: fakeCookies }, ctx);
  finish({ items: [song], has_continuation: true });
  const result = await request;
  assert.ok(oldStore.take(result.cursor));
  assert.equal(h.__debugState().cursors.take(result.cursor), undefined);
  await assert.rejects(h.more({ cursor: result.cursor }), { kind: 'cursor_expired' });
});
