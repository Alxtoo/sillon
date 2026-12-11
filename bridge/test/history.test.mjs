import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createHandlers } from '../src/handlers.mjs';
import { fakeCookies, handlersWithSession } from './helpers.mjs';

function fakeYt() {
  const log = [];
  const info = id => ({
    id,
    playability_status: { status: 'OK' },
    streaming_data: { adaptive_formats: [] },
    addToWatchHistory: async () => { log.push(['playback', id]); },
    updateWatchTime: async t => { log.push(['watchtime', id, t]); },
  });
  const infos = [];
  return {
    log, infos,
    music: { getInfo: async id => { const i = info(id); infos.push(i); log.push(['getInfo', id]); return i; } },
    session: { player: {} },
  };
}

test('playback then watchtime reuse one TrackInfo', async () => {
  const yt = fakeYt();
  const h = await handlersWithSession(yt);
  assert.deepEqual(await h['history.report']({ video_id: 'aaaaaaaaaaa', kind: 'playback' }), { reported: true });
  await h['history.report']({ video_id: 'aaaaaaaaaaa', kind: 'watchtime', position_s: 61.5 });
  assert.deepEqual(yt.log, [['getInfo', 'aaaaaaaaaaa'], ['playback', 'aaaaaaaaaaa'], ['watchtime', 'aaaaaaaaaaa', 61.5]]);
});

test('stream.resolve primes the info cache used by history.report', async () => {
  const yt = fakeYt();
  const h = await handlersWithSession(yt);
  await h['stream.resolve']({ video_id: 'aaaaaaaaaaa' }).catch(() => {}); // no formats -> upstream error, info still cached
  await h['history.report']({ video_id: 'aaaaaaaaaaa', kind: 'playback' });
  assert.equal(yt.log.filter(e => e[0] === 'getInfo').length, 1);
});

test('the cache keeps at most 16 infos', async () => {
  const yt = fakeYt();
  const h = await handlersWithSession(yt);
  const ids = Array.from({ length: 17 }, (_, i) => `id${String(i).padStart(9, '0')}`);
  for (const id of ids) await h['history.report']({ video_id: id, kind: 'playback' });
  await h['history.report']({ video_id: ids[0], kind: 'playback' });
  assert.equal(yt.log.filter(e => e[0] === 'getInfo' && e[1] === ids[0]).length, 2);
});

test('rejects bad params', async () => {
  const h = await handlersWithSession(fakeYt());
  await assert.rejects(h['history.report']({ video_id: 'aaaaaaaaaaa', kind: 'like' }), { kind: 'bad_request' });
  await assert.rejects(h['history.report']({ video_id: 'aaaaaaaaaaa', kind: 'watchtime', position_s: -1 }), { kind: 'bad_request' });
  await assert.rejects(h['history.report']({ video_id: 'nope', kind: 'playback' }), { kind: 'bad_request' });
});

const ctx = { emit() {} };
const publish = h => h['session.set']({ cookies: fakeCookies }, ctx);
const playback = h => h['history.report']({ video_id: 'aaaaaaaaaaa', kind: 'playback' });
const watchtime = h => h['history.report']({ video_id: 'aaaaaaaaaaa', kind: 'watchtime', position_s: 61.5 });

test('successful session replacement clears cached infos', async () => {
  const yt = fakeYt();
  const h = await handlersWithSession(yt);
  await h['stream.resolve']({ video_id: 'aaaaaaaaaaa' }).catch(() => {});
  await publish(h);
  await playback(h);
  assert.equal(yt.infos.length, 2);
});

test('concurrent resolve and playback misses share one acquisition', async () => {
  const yt = fakeYt();
  const getInfo = yt.music.getInfo;
  const entered = Promise.withResolvers(), release = Promise.withResolvers();
  yt.music.getInfo = async id => { entered.resolve(); await release.promise; return getInfo(id); };
  const h = await handlersWithSession(yt);
  const resolving = h['stream.resolve']({ video_id: 'aaaaaaaaaaa' }).catch(e => e);
  await entered.promise;
  const reporting = playback(h);
  release.resolve();
  await Promise.all([resolving, reporting]);
  assert.equal(yt.infos.length, 1);
});

test('late old-session acquisition cannot populate the new session cache', async () => {
  const old = fakeYt(), fresh = fakeYt();
  const entered = Promise.withResolvers(), release = Promise.withResolvers();
  const getInfo = old.music.getInfo;
  old.music.getInfo = async id => { entered.resolve(); await release.promise; return getInfo(id); };
  let current = old;
  const h = createHandlers({ createSession: async () => current, generatePoToken: async () => true });
  await publish(h);
  const pending = playback(h);
  await entered.promise;
  current = fresh;
  await publish(h);
  release.resolve();
  await pending;
  await playback(h);
  await watchtime(h);
  assert.equal(fresh.infos.length, 1);
  assert.deepEqual(fresh.log.map(e => e[0]), ['getInfo', 'playback', 'watchtime']);
  assert.deepEqual(old.log.map(e => e[0]), ['getInfo', 'playback']);
});

test('each repeat playback gets fresh info and watchtime uses its active info', async () => {
  const yt = fakeYt();
  const h = await handlersWithSession(yt);
  await playback(h);
  await watchtime(h);
  await playback(h);
  assert.equal(yt.infos.length, 2);
  let finalPosition;
  yt.infos[1].updateWatchTime = async t => { finalPosition = t; };
  await watchtime(h);
  assert.equal(finalPosition, 61.5);
  await playback(h);
  await playback(h);
  assert.equal(yt.infos.length, 4);
});

test('unused info cache evicts the oldest after 16 entries', async () => {
  const yt = fakeYt();
  const h = await handlersWithSession(yt);
  const ids = Array.from({ length: 17 }, (_, i) => `id${String(i).padStart(9, '0')}`);
  for (const id of ids) await h['stream.resolve']({ video_id: id }).catch(() => {});
  await h['history.report']({ video_id: ids[1], kind: 'playback' });
  assert.equal(yt.infos.length, 17);
  await h['history.report']({ video_id: ids[0], kind: 'playback' });
  assert.equal(yt.infos.length, 18);
});

test('concurrent acquisitions stay single-flight even with more than 16 pending videos', async () => {
  const yt = fakeYt();
  const getInfo = yt.music.getInfo;
  const release = Promise.withResolvers();
  let calls = 0;
  yt.music.getInfo = async id => { calls++; await release.promise; return getInfo(id); };
  const h = await handlersWithSession(yt);
  const ids = Array.from({ length: 17 }, (_, i) => `id${String(i).padStart(9, '0')}`);
  const pending = [...ids, ids[0]].map(video_id => h['stream.resolve']({ video_id }).catch(() => {}));
  release.resolve();
  await Promise.all(pending);
  assert.equal(calls, 17);
});

test('simultaneous playback reports claim distinct TrackInfos', async () => {
  const yt = fakeYt();
  const h = await handlersWithSession(yt);
  await Promise.all([playback(h), playback(h), playback(h)]);
  assert.equal(yt.infos.length, 3);
});

test('invalid positions, missing session and upstream failures are classified', async () => {
  const anon = await handlersWithSession(null);
  await assert.rejects(playback(anon), { kind: 'auth_expired' });
  const yt = fakeYt();
  const h = await handlersWithSession(yt);
  for (const position_s of [undefined, null, '1', NaN, Infinity, -Infinity, -1]) {
    await assert.rejects(h['history.report']({ video_id: 'aaaaaaaaaaa', kind: 'watchtime', position_s }), { kind: 'bad_request' });
  }
  const getInfo = yt.music.getInfo;
  yt.music.getInfo = async () => { throw new TypeError('fake-network-failure'); };
  await assert.rejects(playback(h), { kind: 'network' });
  yt.music.getInfo = getInfo;
  await playback(h);
  yt.infos[0].updateWatchTime = async () => { throw new Error('fake-upstream-failure'); };
  await assert.rejects(watchtime(h), { kind: 'upstream' });
  assert.equal(yt.infos.length, 1);
});

test('stream resolution cannot replace active history info and watchtime clears the active slot', async () => {
  const yt = fakeYt();
  const h = await handlersWithSession(yt);
  await playback(h);
  const positions = [];
  yt.infos[0].updateWatchTime = async t => { positions.push(['active', t]); };
  await h['stream.resolve']({ video_id: 'aaaaaaaaaaa' }).catch(() => {});
  yt.infos[1].updateWatchTime = async t => { positions.push(['cached', t]); };
  await watchtime(h);
  await watchtime(h);
  assert.deepEqual(positions, [['active', 61.5], ['cached', 61.5]]);
});

test('sequential stream resolves refresh info rather than reusing expiring stream data', async () => {
  const yt = fakeYt();
  const h = await handlersWithSession(yt);
  for (let i = 0; i < 2; i++) await h['stream.resolve']({ video_id: 'aaaaaaaaaaa' }).catch(() => {});
  assert.equal(yt.infos.length, 2);
});

for (const replace of [false, true]) {
  test(`active history identity ${replace ? 'clears on replacement' : 'survives refresh'}`, async () => {
    const yt = fakeYt();
    const h = await handlersWithSession(yt);
    await playback(h);
    const positions = [];
    yt.infos[0].updateWatchTime = async t => positions.push(t);
    if (replace) await publish(h);
    else await h['session.refresh']({}, ctx);
    await watchtime(h);
    assert.deepEqual(positions, replace ? [] : [61.5]);
    assert.equal(yt.infos.length, replace ? 2 : 1);
  });
}

test('watchtime completing across refresh forgets the completed play', async () => {
  const yt = fakeYt();
  const h = await handlersWithSession(yt);
  await playback(h);
  const entered = Promise.withResolvers(), release = Promise.withResolvers();
  const positions = [];
  yt.infos[0].updateWatchTime = async t => {
    positions.push(t);
    entered.resolve();
    await release.promise;
  };
  const pending = watchtime(h);
  await entered.promise;
  await h['session.refresh']({}, ctx);
  release.resolve();
  await pending;
  await h['history.report']({ video_id: 'aaaaaaaaaaa', kind: 'watchtime', position_s: 62 });
  assert.equal(yt.infos.length, 2);
  assert.notEqual(yt.infos[0], yt.infos[1]);
  assert.deepEqual(positions, [61.5]);
  assert.deepEqual(yt.log.at(-1), ['watchtime', 'aaaaaaaaaaa', 62]);
});

test('refresh isolates unused and in-flight acquisitions', async () => {
  const old = fakeYt(), fresh = fakeYt();
  let current = old;
  const h = createHandlers({ createSession: async () => current, generatePoToken: async () => true });
  await publish(h);
  await h['stream.resolve']({ video_id: 'bbbbbbbbbbb' }).catch(() => {});
  const entered = Promise.withResolvers(), release = Promise.withResolvers();
  const getInfo = old.music.getInfo;
  old.music.getInfo = async id => { entered.resolve(); await release.promise; return getInfo(id); };
  const pending = h['stream.resolve']({ video_id: 'aaaaaaaaaaa' }).catch(() => {});
  await entered.promise;
  current = fresh;
  await h['session.refresh']({}, ctx);
  release.resolve();
  await pending;
  await playback(h);
  await h['history.report']({ video_id: 'bbbbbbbbbbb', kind: 'playback' });
  assert.equal(fresh.infos.length, 2);
});
