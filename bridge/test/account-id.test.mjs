import { test } from 'node:test';
import assert from 'node:assert/strict';
import { handlersWithSession, fakeCookies } from './helpers.mjs';
import { createHandlers } from '../src/handlers.mjs';
import { IDENTITY_PAGE_LIMIT } from '../src/account-id.mjs';
import { cookieFetch } from '../src/session.mjs';
import { CookieJar } from '../src/cookies.mjs';
import { sanitize as captureSanitize } from '../src/sanitize.mjs';
import { sanitize, redact } from '../src/redact.mjs';
const id = 'abc123XYZ||';
const field = value => JSON.stringify({ DATASYNC_ID: value });
const handlers = fetch_function => handlersWithSession({ session: { http: { fetch_function } } });
const page = body => handlers(async url => {
  assert.equal(url, 'https://music.youtube.com/');
  return new Response(body);
});

test('canonical datasync uses existing cookie-aware session fetch, including full brand identity', async () => {
  for (const value of [id, id + 'fakePage', 'a'.repeat(64) + '||' + 'b'.repeat(64)]) {
    const fetch_function = cookieFetch(new CookieJar(fakeCookies), { baseFetch: async request => {
      assert.equal(request.url, 'https://music.youtube.com/');
      assert.equal(request.headers.get('cookie'), 'SAPISID=fake-sapisid');
      return new Response(field(value) + JSON.stringify({ datasyncId: value }));
    } });
    const h = await handlers(fetch_function);
    assert.deepEqual(await h['account.id'](), { outcome: 'resolved', account_id: value, source: 'datasync' });
  }
});
test('missing and malformed datasync identities fail closed', async () => {
  await assert.rejects(createHandlers()['account.id'](), e => e.kind === 'auth_expired');
  for (const body of ['{}', ...['||only', 'short||', 'a'.repeat(65) + '||', id + 'b'.repeat(65), id + 'short', 'abc!23||', id + 'odd!', id + 'another||'].map(field)]) {
    const h = await page(body);
    assert.deepEqual(await h['account.id'](), { outcome: 'no_identity', source: 'datasync' });
  }
});
test('two distinct identities are ambiguous, including two pages of the same user', async () => {
  for (const other of ['anotherUser||', id + 'fakePage']) {
    const h = await page(field(id) + field(other));
    assert.deepEqual(await h['account.id'](), { outcome: 'ambiguous', count: 2, source: 'datasync' });
  }
});
test('reads at most 2 MiB, cancels the tail, and never accepts a value cut at the cap', async () => {
  for (const prefix of [field(id), '', ' '.repeat(IDENTITY_PAGE_LIMIT - 10)]) {
    let cancelled = false;
    const body = (prefix + field('anotherUser||')).padEnd(IDENTITY_PAGE_LIMIT, ' ') + field('tailUser||');
    // Put the second ID beyond the cap for the first two cases.
    const bytes = new TextEncoder().encode(prefix.length < 100 ? prefix.padEnd(IDENTITY_PAGE_LIMIT, ' ') + field('tailUser||') : body);
    const h = await handlers(async () => new Response(new ReadableStream({
      start(controller) { controller.enqueue(bytes); },
      cancel() { cancelled = true; },
    })));
    const result = await h['account.id']();
    assert.deepEqual(result, prefix === field(id)
      ? { outcome: 'resolved', account_id: id, source: 'datasync' }
      : { outcome: 'no_identity', source: 'datasync' });
    assert.equal(cancelled, true);
  }
});
test('HTTP and stream errors expose no body or exception text in results or logs', async t => {
  const logs = [];
  for (const name of ['log', 'info', 'warn', 'error', 'debug']) t.mock.method(console, name, (...args) => logs.push(args));
  for (const fetch of [
    async () => new Response(field(id), { status: 500 }),
    async () => { throw new Error(field(id)); },
    async () => new Response(new ReadableStream({ start(controller) { controller.error(new Error(field(id))); } })),
  ]) {
    const h = await handlers(fetch);
    assert.deepEqual(await h['account.id'](), { outcome: 'request_failed', source: 'datasync' });
  }
  assert.equal(JSON.stringify(logs), '[]');
});
test('session replacement during fetch or body read rejects the old identity', async () => {
  for (const duringBody of [false, true]) {
    let release, started;
    const waiting = new Promise(r => { started = r; });
    const h = await handlers(async () => {
      if (!duringBody) return new Promise(r => { release = () => r(new Response(field(id))); started(); });
      return new Response(new ReadableStream({ pull(controller) {
        started();
        return new Promise(resolve => {
          release = () => { controller.enqueue(new TextEncoder().encode(field(id))); controller.close(); resolve(); };
        });
      } }, { highWaterMark: 0 }));
    });
    const pending = h['account.id']();
    await waiting;
    await h['session.clear']({}, { emit() {} });
    release();
    assert.deepEqual(await pending, { outcome: 'session_changed', source: 'datasync' });
  }
});
test('capture and logging sanitizers remove all datasync spellings and numeric values', () => {
  for (const key of ['account_id', 'DATASYNC_ID', 'datasyncId', 'data_sync_id']) {
    for (const value of [id + 'fakePage', 123456789]) {
      const raw = { [key]: value };
      for (const clean of [captureSanitize(raw), sanitize(raw), redact(JSON.stringify(raw)), redact(`${key}=${value}`)]) {
        assert.ok(!JSON.stringify(clean).includes(String(value)));
      }
    }
  }
});
