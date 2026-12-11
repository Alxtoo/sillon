import { test } from 'node:test';
import assert from 'node:assert/strict';
import { CookieJar, parseSetCookie } from '../src/cookies.mjs';
const NOW = 1_790_000_000;
const base = { domain: 'youtube.com', include_subdomains: true, path: '/', expires: null, secure: true, http_only: true };

test('header includes matching live cookies and respects host-only scope', () => {
  const jar = new CookieJar([
    { ...base, name: 'SAPISID', value: 'fake-sapisid' },
    { ...base, name: 'OLD', value: 'fake-old', expires: 1 },
    { ...base, name: 'HOST', value: 'fake-host', domain: 'music.youtube.com', include_subdomains: false },
  ]);
  assert.equal(jar.header('music.youtube.com', NOW), 'SAPISID=fake-sapisid; HOST=fake-host');
  assert.equal(jar.header('www.youtube.com', NOW), 'SAPISID=fake-sapisid');
  assert.equal(jar.header('sub.music.youtube.com', NOW), 'SAPISID=fake-sapisid');
  assert.equal(jar.header('notyoutube.com', NOW), '');
  assert.ok(jar.isSignedIn(NOW));
});
test('parser preserves wire shape, Max-Age precedence and host-only scope', () => {
  assert.deepEqual(parseSetCookie('__Secure-3PSIDTS=fake-sidts==; Domain=.YouTube.com; Path=/; Expires=Thu, 01 Jan 1970 00:00:00 GMT; Max-Age=3600; Secure; HttpOnly', 'music.youtube.com', NOW),
    { ...base, name: '__Secure-3PSIDTS', value: 'fake-sidts==', expires: NOW + 3600 });
  assert.equal(parseSetCookie('SID=fake-sid', 'music.youtube.com', NOW).include_subdomains, false);
});
test('parser rejects foreign origins, sibling domains and malformed cookies', () => {
  for (const [header, host] of [
    ['SID=fake-sid; Domain=.google.com', 'accounts.google.com'],
    ['SID=fake-sid; Domain=youtube.com', 'evil.example'],
    ['SID=fake-sid; Domain=www.youtube.com', 'music.youtube.com'],
    ['SID=fake-sid; Domain=notyoutube.com', 'notyoutube.com'],
    ['broken', 'youtube.com'], ['SID=fake\r\nvalue', 'youtube.com'],
  ]) assert.equal(parseSetCookie(header, host, NOW), null);
});
test('apply updates, deletes and reports every persisted flag change', () => {
  const jar = new CookieJar([{ ...base, name: 'A', value: 'fake-a' }, { ...base, name: 'B', value: 'fake-b' }]);
  assert.equal(jar.applySetCookie(['A=fake-a; Domain=youtube.com; Path=/; Secure; HttpOnly'], 'music.youtube.com', NOW), false);
  assert.equal(jar.applySetCookie(['A=fake-a; Domain=youtube.com; Path=/; HttpOnly'], 'music.youtube.com', NOW), true);
  assert.equal(jar.list()[0].secure, false);
  assert.equal(jar.applySetCookie(['A=fake-a; Domain=youtube.com; Path=/'], 'youtube.com', NOW), true);
  assert.equal(jar.list()[0].http_only, false);
  assert.equal(jar.applySetCookie(['A=fake-a; Path=/'], 'youtube.com', NOW), true);
  assert.equal(jar.list()[0].include_subdomains, false);
  assert.equal(jar.applySetCookie(['A=fake-new; Path=/', 'B=; Domain=youtube.com; Max-Age=0', 'C=fake-c; Domain=youtube.com'], 'youtube.com', NOW), true);
  assert.deepEqual(jar.list().map(c => c.name), ['A', 'C']);
});
test('jar filters unsafe/foreign input, copies values, and requires live SAPISID', () => {
  for (const cookie of [ { ...base, name: '__Secure-3PAPISID', value: 'fake-alt' },
    { ...base, name: 'SAPISID', value: 'fake-expired', expires: 1 },
    { ...base, name: 'SAPISID', value: 'fake-foreign', domain: 'google.com' } ]) {
    assert.equal(new CookieJar([cookie]).isSignedIn(NOW), false);
  }
  const jar = new CookieJar([{ ...base, name: 'SAPISID', value: 'fake-sapisid' }]);
  jar.list()[0].value = 'fake-mutation';
  assert.equal(jar.header('youtube.com', NOW), 'SAPISID=fake-sapisid');
  assert.equal(new CookieJar([{ ...base, name: 'SID', value: 'fake\nunsafe' }]).list().length, 0);
});

test('cookie headers respect path boundaries and secure transport', () => {
  const jar = new CookieJar([{ ...base, name: 'ROOT', value: 'fake-root' },
    { ...base, name: 'PATH', value: 'fake-path', path: '/api' }]);
  assert.equal(jar.header('youtube.com', NOW, '/api/next'), 'PATH=fake-path; ROOT=fake-root');
  assert.equal(jar.header('youtube.com', NOW, '/apix'), 'ROOT=fake-root');
  assert.equal(jar.header('youtube.com', NOW, '/api', false), '');
});

test('empty SAPISID does not count as signed in, matching Rust', () => {
  assert.equal(new CookieJar([{ ...base, name: 'SAPISID', value: '' }]).isSignedIn(NOW), false);
});
