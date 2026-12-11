import { randomUUID } from 'node:crypto';
import { mapShelves, mapItems, mapEntry } from './browse-map.mjs';

export class CursorStore {
  constructor(limit = 64) {
    this.limit = limit;
    this.map = new Map();
  }
  put(kind, source) {
    const id = randomUUID().replaceAll('-', '').slice(0, 16);
    this.map.set(id, { kind, source });
    while (this.map.size > this.limit) this.map.delete(this.map.keys().next().value);
    return id;
  }
  take(id) {
    return this.map.get(id);
  }
}

const listOf = page => page?.items ?? page?.contents?.contents ?? page?.contents ?? [];

export async function nextPage(kind, source, store) {
  const next = await source.getContinuation();
  const out = { items: [], entries: [], shelves: [], cursor: null };
  if (kind === 'shelves') out.shelves = mapShelves(next?.sections ?? next?.contents);
  else if (kind === 'items') out.items = mapItems(listOf(next));
  else out.entries = listOf(next).map(mapEntry).filter(Boolean);
  if (next?.has_continuation) out.cursor = store.put(kind, next);
  return out;
}
