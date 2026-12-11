import { test } from 'node:test';
import assert from 'node:assert/strict';
import { checkBundleImports } from '../build-check.mjs';

test('metafile permits builtin external imports and bundled internal imports', () => {
  assert.doesNotThrow(() => checkBundleImports({ outputs: {
    'bridge.mjs': { imports: [{ path: 'node:module', external: true }, { path: 'fs/promises', external: true },
      { path: './chunk.mjs', external: false }] },
  } }));
});

test('metafile rejects an external package in any output', () => {
  assert.throws(() => checkBundleImports({ outputs: {
    'bridge.mjs': { imports: [{ path: 'node:module', external: true }] },
    'chunk.mjs': { imports: [{ path: 'synthetic-missing-package', external: true }] },
  } }), /Bundle is not self-contained: external import synthetic-missing-package in chunk.mjs/);
});
