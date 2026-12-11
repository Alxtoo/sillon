import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Parser } from 'youtubei.js';
import { mapEntry } from '../src/browse-map.mjs';
import { handlersWithSession } from './helpers.mjs';

function fakeYt() {
  const log = [];
  return { log, music: {},
    interact: { like: async id => log.push(['like', id]), removeRating: async id => log.push(['unlike', id]) },
    playlist: { create: async (title, ids) => { log.push(['create', title, ids]); return { playlist_id: 'PLnew' }; } },
    actions: { execute: async (...args) => { log.push(args); return { data: {} }; } },
  };
}

test('like and unlike', async () => {
  const yt = fakeYt();
  const h = await handlersWithSession(yt);
  assert.deepEqual(await h.like({ video_id: 'aaaaaaaaaaa' }), { ok: true });
  assert.deepEqual(await h.unlike({ video_id: 'aaaaaaaaaaa' }), { ok: true });
  assert.deepEqual(yt.log, [
    ['like/like', { target: { videoId: 'aaaaaaaaaaa' }, client: 'YTMUSIC' }],
    ['like/removelike', { target: { videoId: 'aaaaaaaaaaa' }, client: 'YTMUSIC' }],
  ]);
});

test('playlist add opts into duplicates only when requested', async () => {
  const yt = fakeYt();
  const h = await handlersWithSession(yt);
  for (const allow_duplicates of [undefined, false, true]) {
    await h['playlist.add']({ playlist_id: 'VLPLnew', video_ids: ['aaaaaaaaaaa', 'aaaaaaaaaaa'],
      ...(allow_duplicates === undefined ? {} : { allow_duplicates }) });
    assert.deepEqual(yt.log.pop(), ['/browse/edit_playlist', {
      playlistId: 'PLnew', client: 'YTMUSIC', actions: Array.from({ length: 2 }, () => ({
        action: 'ACTION_ADD_VIDEO', addedVideoId: 'aaaaaaaaaaa',
        ...(allow_duplicates ? { dedupeOption: 'DEDUPE_OPTION_SKIP' } : {}),
      })),
    }]);
  }
  for (const allow_duplicates of [null, 'true', 1, [], {}]) {
    await assert.rejects(h['playlist.add']({ playlist_id: 'PLnew', video_ids: ['aaaaaaaaaaa'], allow_duplicates }), { kind: 'bad_request' });
  }
  assert.deepEqual(yt.log, []);
});

test('create and add use the given ids and normalize playlist ids', async () => {
  const yt = fakeYt();
  const h = await handlersWithSession(yt);
  assert.deepEqual(await h['playlist.create']({ title: '  Road trip ', video_ids: ['aaaaaaaaaaa'] }), { playlist_id: 'PLnew' });
  assert.deepEqual(await h['playlist.add']({ playlist_id: 'VLPLnew', video_ids: ['bbbbbbbbbbb', 'aaaaaaaaaaa'] }), { ok: true });
  assert.deepEqual(yt.log, [ ['create', 'Road trip', ['aaaaaaaaaaa']], ['/browse/edit_playlist', {
    playlistId: 'PLnew', client: 'YTMUSIC', actions: [
      { action: 'ACTION_ADD_VIDEO', addedVideoId: 'bbbbbbbbbbb' },
      { action: 'ACTION_ADD_VIDEO', addedVideoId: 'aaaaaaaaaaa' },
    ],
  }] ]);
  await h['playlist.create']({ title: 'x'.repeat(150), video_ids: Array(100).fill('aaaaaaaaaaa') });
  await h['playlist.add']({ playlist_id: 'LM', video_ids: Array(100).fill('aaaaaaaaaaa') });
});

test('remove_targets_the_selected_duplicate', async () => {
  const entries = ['S1', 'S2'].map(setVideoId => mapEntry(Parser.parseItem({ musicResponsiveListItemRenderer: {
    navigationEndpoint: { watchEndpoint: { videoId: 'aaaaaaaaaaa', watchEndpointMusicSupportedConfigs: { watchEndpointMusicConfig: { musicVideoType: 'MUSIC_VIDEO_TYPE_ATV' } } } },
    playlistItemData: { videoId: 'aaaaaaaaaaa' },
    flexColumns: [
      { musicResponsiveListItemFlexColumnRenderer: { text: { runs: [{ text: 'Song', navigationEndpoint: { watchEndpoint: { videoId: 'aaaaaaaaaaa', watchEndpointMusicSupportedConfigs: { watchEndpointMusicConfig: { musicVideoType: 'MUSIC_VIDEO_TYPE_ATV' } } } } }] } } },
      { musicResponsiveListItemFlexColumnRenderer: { text: { runs: [{ text: '3:05' }] } } },
    ],
    menu: { menuRenderer: { items: [{ menuServiceItemRenderer: { text: { simpleText: 'Remove' }, serviceEndpoint: { playlistEditEndpoint: { playlistId: 'PLnew', actions: [{ action: 'ACTION_REMOVE_VIDEO', setVideoId }] } } } }] } },
  } })));
  assert.deepEqual(entries.map(e => e.set_video_id), ['S1', 'S2']);
  const yt = fakeYt();
  const h = await handlersWithSession(yt);
  const selected = entries[1];
  assert.deepEqual(await h['playlist.remove']({ playlist_id: 'VLPLnew', entries: [{ video_id: selected.track.video_id, set_video_id: selected.set_video_id }] }), { ok: true });
  assert.deepEqual(yt.log, [['/browse/edit_playlist', { playlistId: 'PLnew', client: 'YTMUSIC', actions: [{ action: 'ACTION_REMOVE_VIDEO', setVideoId: 'S2', removedVideoId: 'aaaaaaaaaaa' }] }]]);
});

test('mutation validation rejects malformed types and bounds with zero upstream calls', async () => {
  const yt = fakeYt();
  const h = await handlersWithSession(yt);
  const bad = async (method, params) => assert.rejects(h[method](params), { kind: 'bad_request' });
  for (const id of [undefined, null, 12345678901, ['aaaaaaaaaaa'], [['aaaaaaaaaaa']], {}, 'nope']) {
    for (const method of ['like', 'unlike']) await bad(method, { video_id: id });
    for (const method of ['playlist.create', 'playlist.add']) await bad(method, { title: 'Title', playlist_id: 'PLnew', video_ids: [id] });
    await bad('playlist.remove', { playlist_id: 'PLnew', entries: [{ video_id: id, set_video_id: 'S2' }] });
  }
  for (const id of [undefined, null, 12, ['S2'], [['S2']], {}, '', 'x'.repeat(65), 'bad id']) {
    await bad('playlist.remove', { playlist_id: 'PLnew', entries: [{ video_id: 'aaaaaaaaaaa', set_video_id: id }] });
  }
  for (const ids of [undefined, null, 'aaaaaaaaaaa', [], Array(101).fill('aaaaaaaaaaa')]) {
    for (const method of ['playlist.create', 'playlist.add']) await bad(method, { title: 'Title', playlist_id: 'PLnew', video_ids: ids });
  }
  for (const title of [undefined, null, 42, [], '', '  ', 'x'.repeat(151)]) await bad('playlist.create', { title, video_ids: ['aaaaaaaaaaa'] });
  for (const pid of [undefined, null, 42, ['PLnew'], 'VL', 'VLx', 'bad id', 'x'.repeat(81)]) {
    await bad('playlist.add', { playlist_id: pid, video_ids: ['aaaaaaaaaaa'] });
    await bad('playlist.remove', { playlist_id: pid, entries: [{ video_id: 'aaaaaaaaaaa', set_video_id: 'S2' }] });
  }
  for (const entries of [undefined, null, {}, [], [null], Array(101).fill({ video_id: 'aaaaaaaaaaa', set_video_id: 'S2' })]) await bad('playlist.remove', { playlist_id: 'PLnew', entries });
  assert.deepEqual(yt.log, []);
});

test('mutations require a session and classify failures', async () => {
  const absent = await handlersWithSession(null);
  const fail = async () => { throw new TypeError('offline'); };
  const broken = await handlersWithSession({ interact: { like: fail, removeRating: fail }, playlist: { create: fail }, actions: { execute: fail } });
  for (const [method, params] of [
    ['like', { video_id: 'aaaaaaaaaaa' }], ['unlike', { video_id: 'aaaaaaaaaaa' }],
    ['playlist.create', { title: 'Title', video_ids: ['aaaaaaaaaaa'] }],
    ['playlist.add', { playlist_id: 'PLnew', video_ids: ['aaaaaaaaaaa'] }],
    ['playlist.remove', { playlist_id: 'PLnew', entries: [{ video_id: 'aaaaaaaaaaa', set_video_id: 'S2' }] }],
  ]) {
    await assert.rejects(absent[method](params), { kind: 'auth_expired' });
    await assert.rejects(broken[method](params), { kind: 'network', retryable: true });
  }
});
