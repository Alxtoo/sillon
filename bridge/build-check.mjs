import { builtinModules } from 'node:module';

export function checkBundleImports(metafile) {
  for (const [output, { imports }] of Object.entries(metafile.outputs)) {
    for (const entry of imports) {
      if (entry.external && !entry.path.startsWith('node:') && !builtinModules.includes(entry.path)) {
        throw new Error(`Bundle is not self-contained: external import ${entry.path} in ${output}`);
      }
    }
  }
}
