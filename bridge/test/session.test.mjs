import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { CookieJar } from '../src/cookies.mjs';
import { cookieFetch } from '../src/session.mjs';
import { createHandlers } from '../src/handlers.mjs';
const signedIn = [{ name: 'SAPISID', value: 'fake-sapisid', domain: 'youtube.com', include_subdomains: true, path: '/', expires: null, secure: true, http_only: false }];

test('cookie events retain their session generation through replacement, failure and refresh', async () => {
  const events = [], callbacks = [];
  let release, entered;
  const started = new Promise(resolve => { entered = resolve; });
  const held = new Promise(resolve => { release = resolve; });
  let builds = 0;
  const h = createHandlers({ createSession: async (jar, { onCookiesChanged }) => {
    callbacks.push(onCookiesChanged);
    if (++builds === 2) { entered(); await held; }
    if (builds === 3) throw new TypeError('fake failed build');
    onCookiesChanged(jar.list());
    return {};
  }, generatePoToken: async () => true });
  const ctx = { emit: (event, data) => events.push({ event, data }) };
  const first = await h['session.set']({ cookies: signedIn, session_generation: 10 }, ctx);
  assert.equal(first.session_generation, 10);
  const pending = h['session.set']({ cookies: signedIn, session_generation: 20 }, ctx);
  await started;
  callbacks[0](signedIn);
  assert.equal(events.at(-1).data.session_generation, 10);
  release();
  assert.equal((await pending).session_generation, 20);
  assert.equal(events.at(-1).data.session_generation, 20);
  const count = events.length;
  callbacks[0](signedIn);
  assert.equal(events.length, count);
  await assert.rejects(h['session.set']({ cookies: signedIn, session_generation: 30 }, ctx));
  callbacks[1](signedIn);
  assert.equal(events.at(-1).data.session_generation, 20);
  await h['session.refresh']({}, ctx);
  assert.equal(events.at(-1).data.session_generation, 20);
});

test('fetch replaces stale cookies, preserves POST bodies, strips foreign credentials', async () => {
  const seen = [];
  const f = cookieFetch(new CookieJar(signedIn), { baseFetch: async req => {
    seen.push({ cookie: req.headers.get('cookie'), auth: req.headers.get('authorization'), body: await req.text(), ct: req.headers.get('content-type') });
    return new Response('{}');
  } });
  await f('https://music.youtube.com/youtubei/v1/player', { method: 'POST', body: '{"x":1}', headers: { 'content-type': 'application/json', cookie: 'SID=fake-stale' } });
  await f(new Request('https://rr1---sn-fake.googlevideo.com/videoplayback', { headers: { cookie: 'SID=fake-stale', authorization: 'SAPISIDHASH fake-stale' } }));
  assert.deepEqual(seen[0], { cookie: 'SAPISID=fake-sapisid', auth: null, body: '{"x":1}', ct: 'application/json' });
  assert.equal(seen[1].cookie, null);
  assert.equal(seen[1].auth, null);
});
test('rotation reports whole jar and signs the next request with current SAPISID', async () => {
  const reported = [], seen = [];
  const f = cookieFetch(new CookieJar(signedIn), { onCookiesChanged: list => reported.push(list), baseFetch: async req => {
    seen.push(req.headers.get('authorization'));
    return new Response('{}', { headers: { 'set-cookie': 'SAPISID=fake-rotated; Domain=youtube.com; Secure' } });
  } });
  for (let i = 0; i < 2; i++) await f('https://music.youtube.com/youtubei/v1/next', { headers: { authorization: 'SAPISIDHASH fake-stale' } });
  for (const [i, value] of ['fake-sapisid', 'fake-rotated'].entries()) {
    const ts = seen[i].split(' ')[1].split('_')[0];
    assert.ok(seen[i] === `SAPISIDHASH ${ts}_${createHash('sha1').update(`${ts} ${value} https://www.youtube.com`).digest('hex')}`);
  }
  assert.equal(reported.length, 1);
  assert.deepEqual(reported[0], [{ ...signedIn[0], value: 'fake-rotated' }]);
});
test('fetch emits flag changes and ignores forged foreign Set-Cookie', async () => {
  const events = [];
  const jar = new CookieJar(signedIn);
  const f = cookieFetch(jar, { onCookiesChanged: list => events.push(list), baseFetch: async () => new Response('{}', { headers: { 'set-cookie': 'SAPISID=fake-sapisid; Domain=youtube.com; Secure; HttpOnly' } }) });
  await f('https://evil.example/');
  assert.equal(events.length, 0);
  await f('https://music.youtube.com/');
  assert.equal(events.length, 1);
  assert.equal(events[0][0].http_only, true);
});
test('session.set builds session, forwards rotations and refreshes', async () => {
  const events = []; let builds = 0, tokens = 0;
  const h = createHandlers({ createSession: async (jar, { onCookiesChanged }) => {
    builds++; assert.equal(jar.header('music.youtube.com'), 'SAPISID=fake-sapisid');
    onCookiesChanged(jar.list()); return {};
  }, generatePoToken: async () => { tokens++; return true; } });
  const ctx = { emit: (event, data) => events.push({ event, data }) };
  assert.deepEqual(await h['session.set']({ cookies: signedIn }, ctx), { signed_in: true });
  assert.deepEqual(await h['session.refresh']({}, ctx), { po_token: true });
  assert.equal(builds, 2); assert.equal(tokens, 2);
  assert.deepEqual(events[0], { event: 'cookies.updated', data: { cookies: signedIn } });
  assert.deepEqual(Object.keys(h).sort(), [
    '__debugState', 'account.id', 'album', 'artist', 'hello', 'history.report', 'home',
    'library', 'library.albums', 'library.artists', 'library.history', 'library.liked', 'library.playlists', 'like',
    'more', 'next', 'playlist', 'playlist.add', 'playlist.create', 'playlist.remove',
    'search', 'search.suggestions', 'session.clear', 'session.refresh', 'session.set', 'shelf', 'stream.resolve', 'track.like_status', 'unlike',
  ]);
});
test('session rejects anonymous, alternate-only, expired, malformed and unset sessions', async () => {
  const h = createHandlers({ createSession: async () => ({}), generatePoToken: async () => true });
  const ctx = { emit() {} };
  await assert.rejects(h['session.refresh']({}, ctx), e => e.kind === 'auth_expired');
  for (const c of [{ ...signedIn[0], name: 'YSC' }, { ...signedIn[0], name: '__Secure-3PAPISID' }, { ...signedIn[0], expires: 1 }]) {
    await assert.rejects(h['session.set']({ cookies: [c] }, ctx), e => e.kind === 'auth_expired');
  }
  await assert.rejects(h['session.set']({ cookies: null }, ctx), e => e.kind === 'bad_request');
});

test('fetch removes expired signing credentials, rejects redirects and forwards cancellation', async () => {
  const jar = new CookieJar([{ ...signedIn[0], expires: 1 }]);
  const controller = new AbortController();
  let calls = 0;
  const f = cookieFetch(jar, { baseFetch: async req => {
    calls++;
    assert.equal(req.headers.get('cookie'), null);
    assert.equal(req.headers.get('authorization'), null);
    assert.equal(req.redirect, 'error');
    assert.equal(req.signal.aborted, false);
    controller.abort();
    assert.ok(req.signal.aborted);
    return new Response('{}');
  } });
  await f('https://music.youtube.com/', { signal: controller.signal, headers: { authorization: 'SAPISIDHASH fake-stale' } });
  await assert.rejects(f('https://music.youtube.com/', { signal: controller.signal }), { name: 'AbortError' });
  assert.equal(calls, 1);
});
test('pinned player evaluator returns the generated processor result', async () => {
  const { Platform, Utils } = await import('youtubei.js');
  const output = `class FakeURL { get(key) { return key === 'n' ? 'fake-n-result' : 'fake-sig-result'; } } const exportedVars = { nsigFunction: () => new FakeURL() };\n${Utils.getNsigProcessorFn('fake-n', 'sig', 'fake-sig')}`;
  const result = await Platform.shim.eval({ output }, { n: 'fake-n', sig: 'fake-sig', sp: 'sig' });
  assert.equal(result.n, 'fake-n-result');
  assert.equal(result.sig, 'fake-sig-result');
});

test('cookie signing uses exact SAPISID and never a similarly named cookie', async () => {
  const jar = new CookieJar([{ ...signedIn[0], name: '__Secure-SAPISID', value: 'fake-other' }]);
  const f = cookieFetch(jar, { baseFetch: async req => {
    assert.equal(req.headers.get('authorization'), null);
    return new Response('{}');
  } });
  await f('https://music.youtube.com/', { headers: { authorization: 'SAPISIDHASH fake-stale' } });
});
test('session factory passes pinned configuration and the jar-backed fetch', async () => {
  const { mock } = await import('node:test');
  const { Innertube } = await import('youtubei.js');
  const { createSession, USER_AGENT } = await import('../src/session.mjs');
  const fake = {};
  const factory = mock.method(Innertube, 'create', async options => {
    assert.equal(options.generate_session_locally, true);
    assert.equal(options.retrieve_player, true);
    assert.equal(options.user_agent, USER_AGENT);
    assert.equal(options.cookie, 'SAPISID=fake-sapisid');
    await options.fetch('https://music.youtube.com/');
    return fake;
  });
  let calls = 0;
  try {
    assert.equal(await createSession(new CookieJar(signedIn), { baseFetch: async req => {
      calls++; assert.equal(req.headers.get('cookie'), 'SAPISID=fake-sapisid'); return new Response('{}');
    } }), fake);
    assert.equal(calls, 1);
  } finally { factory.mock.restore(); }
});
test('PO failure is nonfatal and reports no arbitrary error payload', async () => {
  const { mock } = await import('node:test');
  const messages = [];
  const warning = mock.method(console, 'warn', message => messages.push(message));
  const h = createHandlers({ createSession: async () => ({}), generatePoToken: async () => { throw new Error('fake-sensitive-payload'); } });
  try {
    assert.deepEqual(await h['session.set']({ cookies: signedIn }, { emit() {} }), { signed_in: true });
    assert.deepEqual(await h['session.refresh']({}, { emit() {} }), { po_token: false });
    assert.deepEqual(messages, ['PO token generation failed', 'PO token generation failed']);
  } finally { warning.mock.restore(); }
});

test('T7-I1 late refresh cannot publish or emit after a newer session.set', async () => {
  const entered = Promise.withResolvers(), release = Promise.withResolvers();
  const events = [], builds = [], tokenSessions = [];
  let oldCallback;
  const h = createHandlers({
    createSession: async (jar, { onCookiesChanged }) => {
      const session = { number: builds.length + 1 };
      builds.push(jar.list());
      if (session.number === 1) oldCallback = () => onCookiesChanged(jar.list());
      if (session.number === 2) {
        entered.resolve();
        await release.promise;
      }
      onCookiesChanged(jar.list());
      return session;
    },
    generatePoToken: async session => { tokenSessions.push(session.number); return true; },
  });
  const ctx = { emit: (event, data) => events.push({ event, data }) };
  const cookiesB = [{ ...signedIn[0], value: 'fake-session-b' }];
  await h['session.set']({ cookies: signedIn }, ctx);
  const refreshA = h['session.refresh']({}, ctx);
  await entered.promise;
  await h['session.set']({ cookies: cookiesB }, ctx);
  const eventCount = events.length;
  release.resolve();
  await refreshA;
  oldCallback();
  assert.equal(events.length, eventCount, 'superseded sessions must emit no cookie events');
  assert.ok(!tokenSessions.includes(2), 'discarded refresh must not start PO generation');
  assert.deepEqual(await h['session.refresh']({}, ctx), { po_token: true });
  assert.deepEqual(builds.at(-1), cookiesB, 'next refresh must retain session B');
  assert.deepEqual(events.at(-1), { event: 'cookies.updated', data: { cookies: cookiesB } });
});

test('T7-I1 a superseded session.set cannot replace a newer session', async () => {
  const entered = Promise.withResolvers(), release = Promise.withResolvers();
  const events = [], builds = [];
  const cookiesB = [{ ...signedIn[0], value: 'fake-session-b' }];
  const h = createHandlers({ createSession: async (jar, { onCookiesChanged }) => {
    const first = builds.length === 0;
    builds.push(jar.list());
    if (first) { entered.resolve(); await release.promise; }
    onCookiesChanged(jar.list());
    return {};
  }, generatePoToken: async () => true });
  const ctx = { emit: (event, data) => events.push({ event, data }) };
  const setA = h['session.set']({ cookies: signedIn }, ctx);
  const superseded = assert.rejects(setA, e => e.kind === 'auth_expired' && e.message === 'session superseded');
  await entered.promise;
  await h['session.set']({ cookies: cookiesB }, ctx);
  release.resolve();
  await superseded;
  assert.deepEqual(events, [{ event: 'cookies.updated', data: { cookies: cookiesB } }]);
  await h['session.refresh']({}, ctx);
  assert.deepEqual(builds.at(-1), cookiesB);
});

test('T7-I1 refresh during a pending replacement cannot revive the old generation', async () => {
  const entered = Promise.withResolvers(), release = Promise.withResolvers();
  let builds = 0;
  const cookiesB = [{ ...signedIn[0], value: 'fake-session-b' }];
  const h = createHandlers({ createSession: async jar => {
    builds++;
    if (builds === 2) { entered.resolve(); await release.promise; }
    if (builds >= 2) assert.deepEqual(jar.list(), cookiesB);
    return {};
  }, generatePoToken: async () => true });
  const ctx = { emit() {} };
  await h['session.set']({ cookies: signedIn }, ctx);
  const setB = h['session.set']({ cookies: cookiesB }, ctx);
  await entered.promise;
  assert.deepEqual(await h['session.refresh']({}, ctx), { po_token: false });
  assert.equal(builds, 2);
  release.resolve();
  await setB;
  assert.deepEqual(await h['session.refresh']({}, ctx), { po_token: true });
  assert.equal(builds, 3);
});

test('T7-I2 rejected replacement preserves retained cookie events and refresh', async () => {
  const events = [], builds = [], callbacks = [];
  const cookiesB = [{ ...signedIn[0], value: 'fake-rejected-b' }];
  const h = createHandlers({ createSession: async (jar, { onCookiesChanged }) => {
    builds.push(jar.list());
    callbacks.push(() => onCookiesChanged(jar.list()));
    onCookiesChanged(jar.list());
    if (builds.length === 2) throw new Error('fake-factory-failure');
    return {};
  }, generatePoToken: async () => true });
  const ctx = { emit: (event, data) => events.push({ event, data }) };
  await h['session.set']({ cookies: signedIn }, ctx);
  events.length = 0;
  await assert.rejects(h['session.set']({ cookies: cookiesB }, ctx), /fake-factory-failure/);
  callbacks[0]();
  callbacks[1]();
  assert.deepEqual(events, [{ event: 'cookies.updated', data: { cookies: signedIn } }]);
  assert.deepEqual(await h['session.refresh']({}, ctx), { po_token: true });
  assert.equal(builds.length, 3);
  assert.deepEqual(builds[2], signedIn);
  await h['session.set']({ cookies: cookiesB }, ctx);
  const count = events.length;
  callbacks[0]();
  callbacks[1]();
  assert.equal(events.length, count, 'failed generation must not be reused or emit later');
});

test('T7-I2 superseded attempts cannot roll back newer success or revive after newer failure', async () => {
  for (const olderFails of [false, true]) {
    for (const newerFails of [false, true]) {
      const entered = Promise.withResolvers(), release = Promise.withResolvers();
      const events = [], builds = [];
      const cookiesB = [{ ...signedIn[0], value: 'fake-session-b' }];
      const cookiesC = [{ ...signedIn[0], value: 'fake-session-c' }];
      const h = createHandlers({ createSession: async (jar, { onCookiesChanged }) => {
        const number = builds.push(jar.list());
        if (number === 2) {
          entered.resolve(); await release.promise;
          if (olderFails) throw new Error('fake-older-failure');
        }
        onCookiesChanged(jar.list());
        if (number === 3 && newerFails) throw new Error('fake-newer-failure');
        return {};
      }, generatePoToken: async () => true });
      const ctx = { emit: (event, data) => events.push({ event, data }) };
      await h['session.set']({ cookies: signedIn }, ctx);
      const older = h['session.set']({ cookies: cookiesB }, ctx);
      const rejected = assert.rejects(older, olderFails ? /fake-older-failure/ : /session superseded/);
      await entered.promise;
      const newer = h['session.set']({ cookies: cookiesC }, ctx);
      if (newerFails) await assert.rejects(newer, /fake-newer-failure/);
      else await newer;
      const count = events.length;
      release.resolve();
      await rejected;
      assert.equal(events.length, count);
      assert.deepEqual(await h['session.refresh']({}, ctx), { po_token: true });
      const retained = newerFails ? signedIn : cookiesC;
      assert.deepEqual(builds.at(-1), retained);
      assert.deepEqual(events.at(-1), { event: 'cookies.updated', data: { cookies: retained } });
    }
  }
});

test('session.clear signs out, supersedes an in-flight build and echoes the generation', async () => {
  let release, entered;
  const started = new Promise(resolve => { entered = resolve; });
  const held = new Promise(resolve => { release = resolve; });
  let builds = 0;
  const h = createHandlers({ createSession: async () => {
    if (++builds === 2) { entered(); await held; }
    return {};
  }, generatePoToken: async () => true });
  const ctx = { emit() {} };
  await h['session.set']({ cookies: signedIn, session_generation: 1 }, ctx);
  const slow = h['session.set']({ cookies: signedIn, session_generation: 2 }, ctx);
  await started;
  assert.deepEqual(await h['session.clear']({ session_generation: 3 }, ctx), { signed_in: false, session_generation: 3 });
  release();
  await assert.rejects(slow, e => e.kind === 'auth_expired');
  await assert.rejects(h.next({ video_id: 'aaaaaaaaaaa' }, ctx), e => e.kind === 'auth_expired');
  assert.equal(h.__debugState().jar, null);
  assert.deepEqual(await h['session.clear']({}, ctx), { signed_in: false });
  for (const bad of [-1, 1.5, 'x', 2 ** 53]) {
    await assert.rejects(h['session.clear']({ session_generation: bad }, ctx), e => e.kind === 'bad_request');
  }
});
