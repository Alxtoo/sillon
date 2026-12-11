import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { REPLAYS, readRaw } from './replay.mjs';
import { Parser, YTNodes } from 'youtubei.js';
import { mapItem, mapShelf } from '../src/browse-map.mjs';

const raws = Object.fromEntries(await Promise.all(Object.keys(REPLAYS).map(async name => [name, await readRaw(name)])));

test('recorded search top result starts with its primary artist', () => {
  const card = Parser.parseResponse(raws.search).contents_memo.getType(YTNodes.MusicCardShelf)[0];
  const shelf = REPLAYS.search(raws.search).shelves.find(s => s.title === (card.header?.title ?? card.title).toString());
  assert.equal(shelf.items[0].kind, 'artist');
  assert.equal(shelf.items[0].id, card.on_tap.payload.browseId);
  assert.equal(shelf.items[0].name, card.title.toString());
});

const MIN_NON_EMPTY = {
  home: p => p.shelves.length > 0 && p.shelves.some(s => s.items.length > 0),
  search: p => p.shelves.some(s => s.items.length > 0),
  suggestions: p => p.queries.length + p.items.length > 0,
  playlist: p => p.entries.length > 0,
  liked: p => p.entries.length > 0,
  album: p => p.tracks.length > 0 && p.title !== '',
  artist: p => p.shelves.length > 0 && p.name !== '',
  library_playlists: p => p.items.length > 0,
  library_albums: p => p.items.length > 0,
  library_artists: p => p.items.length > 0 && p.items.every(i => i.kind === 'artist' && /^UC[A-Za-z0-9_-]{22}$/.test(i.id)),
  library_songs: p => p.items.length > 0,
  history: p => p.shelves.length > 0,
  next: p => p.tracks.length > 0,
};
for (const [name, replay] of Object.entries(REPLAYS)) {
  test(`contract: ${name}`, async () => {
    const actual = replay(raws[name]);
    assert.ok(MIN_NON_EMPTY[name](actual), `${name} mapped to an empty page`);
    const expected = JSON.parse(await readFile(new URL(`../fixtures/expected/${name}.json`, import.meta.url), 'utf8'));
    assert.deepEqual(actual, expected);
  });
}

test('recorded podcast two-row items are intentionally unsupported', () => {
  const shelf = raws.home.contents.singleColumnBrowseResultsRenderer.tabs[0].tabRenderer.content.sectionListRenderer.contents[2].musicCarouselShelfRenderer;
  assert.equal(shelf.contents.length, 30);
  for (const raw of shelf.contents) {
    assert.equal(raw.musicTwoRowItemRenderer.navigationEndpoint.browseEndpoint.browseEndpointContextSupportedConfigs.browseEndpointContextMusicConfig.pageType, 'MUSIC_PAGE_TYPE_PODCAST_SHOW_DETAIL_PAGE');
    assert.equal(mapItem(Parser.parseItem(raw)), null);
  }
});

test('recorded search ItemSections preserve absent headings', () => {
  const sections = raws.search.contents.tabbedSearchResultsRenderer.tabs[0].tabRenderer.content.sectionListRenderer.contents;
  const untitled = sections.filter(s => s.itemSectionRenderer);
  assert.ok(untitled.length > 0);
  let mapped = 0;
  for (const raw of untitled) {
    assert.equal(raw.itemSectionRenderer.header, undefined);
    assert.equal(raw.itemSectionRenderer.title, undefined);
    const node = Parser.parseItem(raw);
    assert.equal(node.header, null);
    const shelf = mapShelf(node);
    if (shelf) {
      assert.equal(shelf.title, '');
      mapped++;
    } else {
      assert.ok(node.contents.every(item => mapItem(item) === null));
    }
  }
  assert.ok(mapped > 0);
});

test('library icon thumbnail belongs to an unmapped navigation item', () => {
  const raw = raws.library_songs.contents.singleColumnBrowseResultsRenderer.tabs[0].tabRenderer.content.sectionListRenderer.contents[0].musicShelfRenderer.contents[0];
  assert.deepEqual(Object.keys(raw.musicResponsiveListItemRenderer.thumbnail), ['musicIconBadgeRenderer']);
  const node = Parser.parseItem(raw);
  assert.equal(node.item_type, 'endpoint');
  assert.equal(node.thumbnail, null);
  assert.equal(mapItem(node), null);
});
