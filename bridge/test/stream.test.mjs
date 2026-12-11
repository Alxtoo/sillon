import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createHandlers } from '../src/handlers.mjs';

const fixture = JSON.parse(await readFile(new URL('../fixtures/stream.resolve.json', import.meta.url), 'utf8'));
const cookies = [{ name: 'SAPISID', value: 'fake-sapisid', domain: '.youtube.com', include_subdomains: true, path: '/', expires: null, secure: true, http_only: false }];

function fakeYt(info) {
  return { session: { player: {} }, music: { getInfo: async () => info } };
}

async function signedInHandlers(info) {
  const h = createHandlers({ createSession: async () => fakeYt(info), generatePoToken: async () => true });
  await h['session.set']({ cookies }, { emit: () => {} });
  return h;
}

test('stream.resolve returns the wire shape in the shared fixture', async () => {
  const info = {
    playability_status: { status: 'OK' },
    basic_info: { duration: 248 },
    player_config: { audio_config: { loudness_db: 1.0 } },
    streaming_data: {
      adaptive_formats: [
        { itag: 251, bitrate: 300000, has_audio: true, has_video: false, mime_type: 'audio/webm; codecs="opus"', decipher: async () => 'https://wrong' },
        { itag: 774, average_bitrate: 268000, bitrate: 290000, loudness_db: 4.5, has_audio: true, has_video: false, mime_type: 'audio/webm; codecs="opus"', decipher: async () => fixture.url },
      ],
    },
  };
  const h = await signedInHandlers(info);
  assert.deepEqual(await h['stream.resolve']({ video_id: '4D7u5KF7SP8' }), fixture);
});

test('stream.resolve validates the id and requires a session', async () => {
  const anon = createHandlers({ createSession: async () => ({}), generatePoToken: async () => true });
  await assert.rejects(anon['stream.resolve']({ video_id: '4D7u5KF7SP8' }), (e) => e.kind === 'auth_expired');
  const h = await signedInHandlers({});
  await assert.rejects(h['stream.resolve']({ video_id: 'bad id' }), (e) => e.kind === 'bad_request');
});

test('stream.resolve maps playability and SABR-only responses', async () => {
  const blocked = await signedInHandlers({ playability_status: { status: 'UNPLAYABLE', reason: 'region' } });
  await assert.rejects(blocked['stream.resolve']({ video_id: '4D7u5KF7SP8' }), (e) => e.kind === 'unplayable');
  const sabr = await signedInHandlers({ playability_status: { status: 'OK' }, streaming_data: { adaptive_formats: [] } });
  await assert.rejects(sabr['stream.resolve']({ video_id: '4D7u5KF7SP8' }), (e) => e.kind === 'upstream' && e.retryable);
});

test('stream.resolve uses published sessions, passes player and preserves nullable fallbacks', async () => {
  const player = {};
  let publish;
  let calls = 0;
  const info = { basic_info: {}, player_config: { audio_config: { loudness_db: 2 } },
    streaming_data: { formats: [{ itag: 140, has_audio: true, has_video: false, mime_type: 'audio/mp4',
      decipher: async actual => { assert.equal(actual, player); return 'https://fixture.invalid/audio'; } }] } };
  const old = { session: { player }, music: { getInfo: async id => { assert.equal(id, '4D7u5KF7SP8'); calls++; return info; } } };
  let first = true;
  const h = createHandlers({ createSession: async () => {
    if (first) { first = false; return old; }
    return new Promise(resolve => { publish = resolve; });
  }, generatePoToken: async () => true });
  const ctx = { emit() {} };
  await h['session.set']({ cookies }, ctx);
  const pending = h['session.set']({ cookies }, ctx);
  while (!publish) await new Promise(resolve => setImmediate(resolve));
  const result = await h['stream.resolve']({ video_id: '4D7u5KF7SP8' });
  assert.equal(calls, 1);
  assert.equal(result.bitrate, null);
  assert.equal(result.codec, null);
  assert.equal(result.expires_at, null);
  assert.equal(result.duration_s, null);
  assert.equal(result.loudness_db, 2);
  publish(fakeYt({ playability_status: { status: 'LOGIN_REQUIRED' } }));
  await pending;
  await assert.rejects(h['stream.resolve']({ video_id: '4D7u5KF7SP8' }), e => e.kind === 'auth_expired');
  assert.equal(calls, 1);
});

test('SABR URLs and resolver network failures are classified', async () => {
  const h = await signedInHandlers({ streaming_data: { adaptive_formats: [{ itag: 251, has_audio: true,
    has_video: false, decipher: async () => 'https://fixture.invalid/audio?sabr=1' }] } });
  await assert.rejects(h['stream.resolve']({ video_id: '4D7u5KF7SP8' }), e => e.kind === 'upstream' && e.retryable);
  for (const [error, kind] of [[new TypeError('fetch failed'), 'network'], [Object.assign(new Error('fake timeout'), { name: 'AbortError' }), 'timeout']]) {
    const h = createHandlers({ createSession: async () => ({ music: { getInfo: async () => { throw error; } } }), generatePoToken: async () => true });
    await h['session.set']({ cookies }, { emit() {} });
    await assert.rejects(h['stream.resolve']({ video_id: '4D7u5KF7SP8' }), e => e.kind === kind && e.retryable);
  }
});

test('session setup and refresh classify factory failures and retain published session', async () => {
  let failure;
  const h = createHandlers({ createSession: async () => {
    if (failure) throw failure;
    return fakeYt({ playability_status: { status: 'UNPLAYABLE' } });
  }, generatePoToken: async () => true });
  const ctx = { emit() {} };
  await h['session.set']({ cookies }, ctx);
  for (const [error, kind, retryable] of [[new TypeError('fetch failed'), 'network', true],
    [Object.assign(new Error('fake timeout'), { name: 'TimeoutError' }), 'timeout', true],
    [new Error('status 401'), 'auth_expired', false]]) {
    failure = error;
    for (const method of ['session.set', 'session.refresh']) await assert.rejects(h[method]({ cookies }, ctx), e => e.kind === kind && e.retryable === retryable);
    await assert.rejects(h['stream.resolve']({ video_id: '4D7u5KF7SP8' }), e => e.kind === 'unplayable');
  }
});
