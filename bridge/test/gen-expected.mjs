import { mkdir, writeFile } from 'node:fs/promises';
import { REPLAYS, readRaw } from './replay.mjs';

const dir = new URL('../fixtures/expected/', import.meta.url);
await mkdir(dir, { recursive: true });
for (const [name, replay] of Object.entries(REPLAYS)) {
  const page = replay(await readRaw(name));
  await writeFile(new URL(`${name}.json`, dir), `${JSON.stringify(page, null, 2)}\n`);
}
