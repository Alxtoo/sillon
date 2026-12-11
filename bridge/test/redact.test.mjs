import { test } from 'node:test';
import assert from 'node:assert/strict';
import { redact } from '../src/redact.mjs';

test('strips cookie headers, pairs, SAPISIDHASH and tokens', () => {
  const out = redact('Cookie: SAPISID=abc; SID=def\nSAPISIDHASH 17_beef __Secure-3PSIDTS=xyz {"poToken":"PT"} visitorData=VD');
  for (const secret of ['abc', 'def', 'beef', 'xyz', 'PT', 'VD']) assert.ok(!out.includes(secret), out);
});

test('shortens googlevideo URLs to host and itag', () => {
  const out = redact('https://rr1---sn-x.googlevideo.com/videoplayback?expire=1&itag=774&sig=S end');
  assert.equal(out, 'https://rr1---sn-x.googlevideo.com/… itag=774 end');
});

test('keeps path but drops query for other URLs', () => {
  assert.equal(redact('https://music.youtube.com/youtubei/v1/player?key=K'), 'https://music.youtube.com/youtubei/v1/player');
});

test('quoted headers and mixed-case auth and URL schemes are redacted', () => {
  for (const header of ['Cookie', 'Set-Cookie', 'Authorization']) {
    for (const quote of ['"', "'"]) {
      assert.ok(!redact(`{${quote}${header}${quote}: ${quote}custom=fake-header${quote}}`).includes('fake-header'));
    }
  }
  assert.ok(!redact('sApIsIdHaSh 17_fake-hash').includes('fake-hash'));
  assert.equal(redact('HTTPS://rr1---sn-fake.googlevideo.com/signed/fake-path?itag=774&sig=fake-sig'),
    'https://rr1---sn-fake.googlevideo.com/… itag=774');
});

test('structured values redact nested keys and cookie objects before stringify', () => {
  const input = { nested: [{ Cookie: 'fake-cookie', AUTHORIZATION: 'fake-auth', sapisid: 'fake-sapisid',
    poToken: 'fake-token', POT: 'fake-pot', visitorData: 'fake-visitor',
    cookie: { name: 'SID', value: 'fake-hidden' } },
    { name: '__Secure-3PSID', value: 'fake-cookie-object' }, { name: 'APISID', value: 'fake-apisid' }], count: 3 };
  const out = redact(input);
  assert.ok(!out.includes('fake-'));
  assert.ok(out.includes('[REDACTED]'));
  assert.equal(JSON.parse(out).count, 3);
  assert.equal(input.nested[1].value, 'fake-cookie-object');
});

test('structured redaction handles cycles and throwing getters safely', () => {
  const input = { poToken: 'fake-token' };
  input.self = input;
  assert.ok(redact(input).includes('[Circular]'));
  assert.equal(redact({ get trouble() { throw new Error('fake-secret'); } }), '"[unserializable]"');
});
