import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { copyFile, mkdtemp, readdir, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
const script = fileURLToPath(new URL('../dist/bridge.mjs', import.meta.url));
test('relocated bundle answers hello and exits on EOF without node_modules', { timeout: 15000 }, async () => {
  assert.equal(process.version, 'v24.4.0');
  const dir = await mkdtemp(join(tmpdir(), 'ytm-bundle-'));
  let child;
  let closed;
  try {
    await copyFile(script, join(dir, 'bridge.mjs'));
    assert.deepEqual(await readdir(dir), ['bridge.mjs']);
    const env = { ...process.env };
    delete env.NODE_PATH;
    delete env.NODE_OPTIONS;
    child = spawn(process.execPath, [join(dir, 'bridge.mjs')], { cwd: dir, env, stdio: ['pipe', 'pipe', 'pipe'], timeout: 10000 });
    closed = new Promise((resolve, reject) => { child.once('error', reject); child.once('close', resolve); });
    let out = '';
    let err = '';
    child.stdout.on('data', data => { out += data; });
    child.stderr.on('data', data => { err += data; });
    child.stdin.on('error', () => {});
    child.stdin.end(JSON.stringify({ id: 1, method: 'hello', params: {} }) + '\n');
    assert.equal(await closed, 0);
    assert.equal(err, '');
    assert.deepEqual(out.trim().split('\n').map(line => JSON.parse(line)),
      [{ id: 1, ok: true, result: { protocol: 1, youtubei: '18.1.0' } }]);
  } finally {
    if (child && child.exitCode === null) child.kill();
    if (closed) await closed.catch(() => {});
    await rm(dir, { recursive: true, force: true });
  }
});
