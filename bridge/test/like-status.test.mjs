import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Parser, YTNodes } from 'youtubei.js';
import { likeStatusOf } from '../src/like-status.mjs';
import { handlersWithSession } from './helpers.mjs';

const overlay = status => Parser.parseResponse({
  playerOverlays: { playerOverlayRenderer: { actions: [
    { likeButtonRenderer: { target: { videoId: 'aaaaaaaaaaa' }, likeStatus: status, likesAllowed: true } },
  ] } },
}).player_overlays?.item().as(YTNodes.PlayerOverlay);

test('like status comes from the real-parser player overlay', () => {
  assert.equal(likeStatusOf({ player_overlays: overlay('LIKE') }), 'LIKE');
  assert.equal(likeStatusOf({ player_overlays: overlay('INDIFFERENT') }), 'INDIFFERENT');
  assert.equal(likeStatusOf({ player_overlays: overlay('DISLIKE') }), 'DISLIKE');
});

test('missing, malformed or unknown like data gives null, never a throw', () => {
  for (const info of [undefined, null, {}, { player_overlays: null }, { player_overlays: { actions: null } },
    { player_overlays: { actions: [null, 5, { type: 'LikeButton', like_status: 7 }] } },
    { player_overlays: { actions: [{ type: 'LikeButton', like_status: 'SUPER_LIKE' }] } },
    { player_overlays: { actions: [{ type: 'Button', like_status: 'LIKE' }] } }]) {
    assert.equal(likeStatusOf(info), null);
  }
});

const nextResponse = status => Parser.parseResponse({
  playerOverlays: { playerOverlayRenderer: { actions: [
    { likeButtonRenderer: { target: { videoId: 'aaaaaaaaaaa' }, likeStatus: status, likesAllowed: true } },
  ] } },
});
const nextPayload = { videoId: 'aaaaaaaaaaa', racyCheckOk: false, contentCheckOk: false, client: 'YTMUSIC', parse: true };

test('track.like_status validates, uses the session and classifies errors', async () => {
  const seen = [];
  const h = await handlersWithSession({ actions: { execute: async (path, payload) => {
    seen.push({ path, payload });
    return nextResponse('LIKE');
  } } });
  assert.deepEqual(await h['track.like_status']({ video_id: 'aaaaaaaaaaa' }), { status: 'LIKE' });
  assert.deepEqual(seen, [{ path: '/next', payload: nextPayload }]);
  for (const video_id of ['bad', null, undefined, ['aaaaaaaaaaa'], 'aaaaaaaaaa!']) {
    await assert.rejects(h['track.like_status']({ video_id }), e => e.kind === 'bad_request');
  }
  assert.equal(seen.length, 1);
  const none = await handlersWithSession(null);
  await assert.rejects(none['track.like_status']({ video_id: 'aaaaaaaaaaa' }), e => e.kind === 'auth_expired');
  const failing = await handlersWithSession({ actions: { execute: async () => { throw new TypeError('fetch failed'); } } });
  await assert.rejects(failing['track.like_status']({ video_id: 'aaaaaaaaaaa' }), e => e.kind === 'network');
});

test('a like mutation is reflected by a fresh next request without changing playback state', async () => {
  let status = 'INDIFFERENT';
  const seen = [];
  const h = await handlersWithSession({ actions: { execute: async (path, payload) => {
    seen.push({ path, payload });
    if (path === '/next') return nextResponse(status);
    assert.equal(path, 'like/like');
    assert.deepEqual(payload, { target: { videoId: 'aaaaaaaaaaa' }, client: 'YTMUSIC' });
    status = 'LIKE';
    return { success: true };
  } } });
  const session = h.__debugState();
  const staleInfo = { player_overlays: overlay('DISLIKE') };
  const pending = Promise.resolve(staleInfo);
  session.infos.set('aaaaaaaaaaa', staleInfo);
  session.pending.set('aaaaaaaaaaa', pending);
  session.active.set('aaaaaaaaaaa', staleInfo);
  assert.deepEqual(await h['track.like_status']({ video_id: 'aaaaaaaaaaa' }), { status: 'INDIFFERENT' });
  assert.deepEqual(await h.like({ video_id: 'aaaaaaaaaaa' }), { ok: true });
  assert.deepEqual(await h['track.like_status']({ video_id: 'aaaaaaaaaaa' }), { status: 'LIKE' });
  assert.deepEqual(seen.filter(call => call.path === '/next'), [
    { path: '/next', payload: nextPayload }, { path: '/next', payload: nextPayload },
  ]);
  assert.deepEqual([...session.infos], [['aaaaaaaaaaa', staleInfo]]);
  assert.deepEqual([...session.pending], [['aaaaaaaaaaa', pending]]);
  assert.deepEqual([...session.active], [['aaaaaaaaaaa', staleInfo]]);
  assert.equal(session.played.has(staleInfo), false);
});

test('track.like_status returns null when the parsed next response has no like button', async () => {
  const h = await handlersWithSession({ actions: { execute: async () => Parser.parseResponse({}) } });
  assert.deepEqual(await h['track.like_status']({ video_id: 'aaaaaaaaaaa' }), { status: null });
});
