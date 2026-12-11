import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readdir, readFile, mkdtemp, mkdir, writeFile, rm } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';
const forbidden = /SAPISID|__Secure-|SAPISIDHASH|Authorization|"pot"|\bpot\s*=|po_?token|[?&](sig|signature|lsig|n)=/i;
function hasCookie(value) {
  if (!value || typeof value !== 'object') return false;
  if (typeof value.name === 'string' && typeof value.value === 'string' && value.value && !value.value.startsWith('fake-')) return true;
  return Object.values(value).some(hasCookie);
}
function isAnonymized(value) {
  if (typeof value === 'string') {
    if (/@|visitorData|responseContext|trackingParams/i.test(value)) return false;
    const urls = value.split(/(?=https?:\/\/)/i).filter(part => /^https?:\/\//i.test(part));
    return urls.every(url => /^https?:\/\/(?:lh3\.googleusercontent\.com|example\.invalid)\/fake/.test(url));
  }
  if (!value || typeof value !== 'object') return true;
  return Object.entries(value).every(([key, child]) =>
    !/@|visitorData|responseContext|trackingParams/i.test(key)
    && isAnonymized(child));
}
async function scanFixtures(dir, anonymized = false) {
  let count = 0;
  for (const entry of await readdir(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) {
      count += await scanFixtures(path, anonymized || entry.name === 'raw' || entry.name === 'expected');
    } else if (entry.isFile() && entry.name.endsWith('.json')) {
      const text = await readFile(path, 'utf8');
      assert.ok(!forbidden.test(text) && !hasCookie(JSON.parse(text)), `${entry.name} contains a secret-looking value`);
      if (anonymized) assert.ok(isAnonymized(JSON.parse(text)), `${entry.name} contains personal data or a non-fake URL`);
      count++;
    }
  }
  return count;
}

test('fixtures contain no secrets', async () => {
  const count = await scanFixtures(fileURLToPath(new URL('../fixtures/', import.meta.url)));
  assert.ok(count > 0, 'at least one fixture must be checked');
});

test('fixture scanner checks nested JSON, counts files, and ignores other files', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'ytm-fixture-scan-'));
  try {
    await mkdir(join(dir, 'raw', 'empty.json'), { recursive: true });
    await writeFile(join(dir, 'ignored.txt'), 'not JSON');
    await writeFile(join(dir, 'raw', 'home.json'), '{}');
    assert.equal(await scanFixtures(dir), 1);
    await writeFile(join(dir, 'raw', 'home.json'), '{"test":"authorization"}');
    await assert.rejects(scanFixtures(dir), /contains a secret-looking value/);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
test('fixture guard recognizes synthetic examples of forbidden shapes', () => {
  for (const text of ['authorization', 'sapisidhash', 'pot=fake-token', '"pot"', 'po_token', '?sig=fake', '&lsig=fake', '&n=fake']) assert.ok(forbidden.test(text));
  assert.ok(hasCookie({ nested: [{ value: 'synthetic-test-value', name: 'SID' }] }));
  assert.ok(!hasCookie({ name: 'SID', value: 'fake-cookie' }));
});

for (const forbiddenUrl of ['https://example.com/private', 'https://example.invalid/private', 'http://lh3.googleusercontent.com/private']) {
  test(`fixture guard rejects adjacent forbidden URL: ${forbiddenUrl}`, () => {
    assert.equal(isAnonymized(`https://example.invalid/fake${forbiddenUrl}`), false);
  });
}
test('fixture guard accepts adjacent fake URLs', () => {
  assert.equal(isAnonymized('https://example.invalid/fakehttps://lh3.googleusercontent.com/fake'), true);
});

test('recorded and expected fixture guards reject personal data and non-fake URLs', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'ytm-fixture-scan-'));
  try {
    for (const folder of ['raw', 'expected']) {
      await mkdir(join(dir, folder), { recursive: true });
      const path = join(dir, folder, 'sample.json');
      for (const value of [
        { text: 'person@example.invalid' }, { visitorData: 'fake' },
        { responseContext: {} }, { trackingParams: 'fake' },
        { url: 'https://example.com/fake' }, { text: 'embedded https://example.com/fake' },
        { url: 'https://example.invalid.evil/fake' },
        { thumbnail: 'https://example.invalid/other' },
        { thumbnails: [{ url: 'https://lh3.googleusercontent.com/real' }] },
      ]) {
        await writeFile(path, JSON.stringify(value));
        await assert.rejects(scanFixtures(dir), /contains personal data or a non-fake URL/);
      }
      await writeFile(path, JSON.stringify({ text: 'Text 1https://example.invalid/fakeText 2', thumbnail: 'https://example.invalid/fake', thumbnails: [{ url: 'https://lh3.googleusercontent.com/fake=w100-h100' }], url: 'https://example.invalid/fake-extra' }));
    }
    await writeFile(join(dir, 'legacy.json'), JSON.stringify({ url: 'https://music.youtube.com/', text: '@legacy' }));
    assert.equal(await scanFixtures(dir), 3);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
