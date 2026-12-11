import { build } from 'esbuild';
import { builtinModules } from 'node:module';
import { checkBundleImports } from './build-check.mjs';

const { metafile } = await build({
  entryPoints: ['src/main.mjs'],
  bundle: true,
  metafile: true,
  platform: 'node',
  format: 'esm',
  target: 'node24',
  // Keep ws on its built-in implementations instead of optional native addons.
  define: { 'process.env.WS_NO_BUFFER_UTIL': 'true', 'process.env.WS_NO_UTF_8_VALIDATE': 'true' },
  alias: Object.fromEntries(builtinModules.filter(name => !name.startsWith('node:')).map(name => [name, `node:${name}`])),
  outfile: 'dist/bridge.mjs',
  minify: true,
  legalComments: 'external',
  banner: { js: "import { createRequire as __ytmCreateRequire } from 'node:module'; const require = __ytmCreateRequire(import.meta.url);" },
});
checkBundleImports(metafile);
