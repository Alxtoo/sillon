import { test } from 'node:test';
import assert from 'node:assert/strict';
import { YTMusic, Misc } from 'youtubei.js';
import * as browse from '../src/browse.mjs';
import { handlersWithSession, fakeCookies } from './helpers.mjs';
import { validQuery, FILTERS, homeFromFeed, searchPageFromResult, itemListFromSearch, suggestionsFromSections } from '../src/browse.mjs';

const text = s => ({ toString: () => s, text: s });
const song = id => ({ type: 'MusicResponsiveListItem', item_type: 'song', id, title: `T${id}` });
const shelf = (title, ids) => ({ type: 'MusicShelf', title: text(title), contents: ids.map(song) });

test('home maps carousel sections and issues a cursor when there is more', async () => {
  const feed = { sections: [{ type: 'MusicCarouselShelf', header: { title: text('Quick picks') }, contents: [song('aaaaaaaaaaa')] }],
    has_continuation: true, getContinuation: async () => ({ sections: [], has_continuation: false }) };
  const h = await handlersWithSession({ music: { getHomeFeed: async () => feed } });
  const page = await h.home({});
  assert.equal(page.shelves[0].title, 'Quick picks');
  assert.equal(page.shelves[0].items[0].video_id, 'aaaaaaaaaaa');
  assert.match(page.cursor, /^[0-9a-f]{16}$/);
  const more = await h.more({ cursor: page.cursor });
  assert.deepEqual(more, { items: [], entries: [], shelves: [], cursor: null });
});

test('unfiltered search tags shelves with their filter', async () => {
  const calls = [];
  const res = { contents: [shelf('Songs', ['aaaaaaaaaaa']), shelf('Community playlists', []), shelf('Albums', [])],
    did_you_mean: { corrected_query: text('daft punk') }, has_continuation: false };
  const h = await handlersWithSession({ music: { search: async (q, f) => { calls.push([q, f]); return res; } } });
  const page = await h.search({ query: '  daft pnk ' });
  assert.deepEqual(calls, [['daft pnk', undefined]]);
  assert.equal(page.query, 'daft pnk');
  assert.equal(page.corrected_query, 'daft punk');
  assert.deepEqual(page.shelves.map(s => s.more), [{ kind: 'search', filter: 'songs' }, { kind: 'search', filter: 'playlists' }, { kind: 'search', filter: 'albums' }]);
});

test('filtered search returns a flat item list with a cursor', async () => {
  const calls = [];
  const res = { contents: [shelf('Songs', ['aaaaaaaaaaa', 'bbbbbbbbbbb'])], has_continuation: true,
    getContinuation: async () => ({ contents: { contents: [song('ccccccccccc')] }, has_continuation: false }) };
  const h = await handlersWithSession({ music: { search: async (q, f) => { calls.push([q, f]); return res; } } });
  const list = await h.search({ query: 'x', filter: 'songs' });
  assert.deepEqual(calls, [['x', { type: 'song' }]]);
  assert.equal(list.items.length, 2);
  const more = await h.more({ cursor: list.cursor });
  assert.equal(more.items[0].video_id, 'ccccccccccc');
  await assert.rejects(h.search({ query: 'x', filter: 'podcasts' }), { kind: 'bad_request' });
});

test('suggestions split query strings from items', async () => {
  const sections = [{ contents: [{ suggestion: text('daft punk') }, { suggestion: text('daft punk get lucky') }] },
                    { contents: [song('aaaaaaaaaaa')] }];
  const h = await handlersWithSession({ music: { getSearchSuggestions: async () => sections } });
  const s = await h['search.suggestions']({ query: 'daft' });
  assert.deepEqual(s.queries, ['daft punk', 'daft punk get lucky']);
  assert.equal(s.items[0].video_id, 'aaaaaaaaaaa');
});

// Review Focus 5
test('search_query_validation', () => {
  assert.equal(validQuery('  AC/DC & "Queen" #1 ?! '), 'AC/DC & "Queen" #1 ?!');
  for (const bad of [undefined, null, '', '   ', 42, 'x'.repeat(201)]) {
    assert.throws(() => validQuery(bad), { kind: 'bad_request' });
  }
  assert.equal(validQuery('x'.repeat(200)).length, 200);
});


for (const [method, params] of [['home', {}], ['search', { query: 'x', filter: 'songs' }], ['playlist', { id: 'LM' }]]) {
  test(`${method} captures its cursor store before session replacement`, async () => {
    let release;
    const pending = new Promise(resolve => { release = resolve; });
    const h = await handlersWithSession({ music: { getHomeFeed: () => pending, search: () => pending, getPlaylist: () => pending } });
    const oldStore = h.__debugState().cursors;
    const request = h[method](params);
    await h['session.set']({ cookies: fakeCookies }, { emit() {} });
    release({ sections: [], contents: [], has_continuation: true });
    const result = await request;
    assert.ok(oldStore.take(result.cursor));
    assert.equal(h.__debugState().cursors.map.size, 0);
    await assert.rejects(h.more({ cursor: result.cursor }), { kind: 'cursor_expired' });
  });
}

test('invalid filters and queries make zero upstream calls', async () => {
  let calls = 0;
  const h = await handlersWithSession({ music: {
    search: async () => { calls++; return {}; },
    getSearchSuggestions: async () => { calls++; return []; },
  } });
  for (const filter of [null, 'toString', 'constructor', 42, {}, ['songs'], '', 'podcasts']) {
    await assert.rejects(h.search({ query: 'x', filter }), { kind: 'bad_request', message: 'invalid filter' });
  }
  for (const query of [undefined, null, '', '  ', 42, 'x'.repeat(201)]) {
    await assert.rejects(h.search({ query }), { kind: 'bad_request' });
    await assert.rejects(h['search.suggestions']({ query }), { kind: 'bad_request' });
  }
  assert.equal(calls, 0);
});

test('pure page builders expose replayable shapes and cursor sources', () => {
  const calls = [];
  const put = (kind, source) => { calls.push([kind, source]); return 'cursor'; };
  const feed = { sections: [shelf('Home', [])] };
  const res = { contents: [shelf('Songs', ['aaaaaaaaaaa'])] };
  assert.equal(homeFromFeed(feed, put).cursor, 'cursor');
  assert.equal(itemListFromSearch(res, put).items[0].video_id, 'aaaaaaaaaaa');
  assert.deepEqual(calls, [['shelves', feed], ['items', res]]);
  const page = searchPageFromResult({ contents: ['Songs', 'Videos', 'Albums', 'Artists', 'Community playlists', 'Other'].map(t => shelf(t, [])), showing_results_for: { corrected_query: text('fixed') } }, 'query');
  assert.equal(page.corrected_query, 'fixed');
  assert.deepEqual(page.shelves.map(s => s.more?.filter ?? null), ['songs', 'videos', 'albums', 'artists', 'playlists', null]);
  assert.deepEqual(searchPageFromResult({}, 'x'), { query: 'x', corrected_query: null, shelves: [] });
  assert.deepEqual(suggestionsFromSections(undefined), { queries: [], items: [] });
});

test('all search filters use the installed API values', async () => {
  const calls = [];
  const h = await handlersWithSession({ music: { search: async (q, options) => { calls.push([q, options]); return {}; } } });
  for (const filter of Object.keys(FILTERS)) assert.deepEqual(await h.search({ query: ' x ', filter }), { items: [], cursor: null });
  assert.deepEqual(calls, ['song', 'video', 'album', 'artist', 'playlist'].map(type => ['x', { type }]));
});

test('browse handlers require a session and classify upstream failures', async () => {
  const absent = await handlersWithSession(null);
  const broken = await handlersWithSession({ music: {
    getHomeFeed: async () => { throw new TypeError('offline'); },
    search: async () => { throw new TypeError('offline'); },
    getSearchSuggestions: async () => { throw new TypeError('offline'); },
  } });
  for (const [method, params] of [['home', {}], ['search', { query: 'x' }], ['search', { query: 'x', filter: 'songs' }], ['search.suggestions', { query: 'x' }]]) {
    await assert.rejects(absent[method](params), { kind: 'auth_expired' });
    await assert.rejects(broken[method](params), { kind: 'network', retryable: true });
  }
});
const thumbs = [{ url: 'https://lh3.googleusercontent.com/fake=w544-h544', width: 544, height: 544 }];
const entry = (id, set) => ({ ...song(id), playlist_set_video_id: set });

test('playlist pages map header, entries, editability and paging', async () => {
  const pl = {
    header: { type: 'MusicEditablePlaylistDetailHeader', header: { type: 'MusicResponsiveHeader', title: text('My Mix'),
      strapline_text_one: text('Alex'), second_subtitle: { text: '42 songs • 2 hours', runs: [{ text: '42 songs' }, { text: ' • ' }, { text: '2 hours' }] },
      description: { description: text('desc') }, thumbnail: { contents: thumbs } } },
    items: [entry('aaaaaaaaaaa', 'S1'), entry('aaaaaaaaaaa', 'S2')],
    has_continuation: true,
    getContinuation: async () => ({ items: [entry('bbbbbbbbbbb', 'S3')], has_continuation: false }),
  };
  const calls = [];
  const h = await handlersWithSession({ music: { getPlaylist: async id => { calls.push(id); return pl; } } });
  const page = await h.playlist({ id: 'VLPLfake123' });
  assert.deepEqual(calls, ['PLfake123']);
  assert.equal(page.id, 'PLfake123');
  assert.equal(page.title, 'My Mix');
  assert.equal(page.author, 'Alex');
  assert.equal(page.track_count, '42 songs');
  assert.equal(page.editable, true);
  assert.deepEqual(page.entries.map(e => e.set_video_id), ['S1', 'S2'], 'duplicates are kept as separate entries');
  const more = await h.more({ cursor: page.cursor });
  assert.equal(more.entries[0].set_video_id, 'S3');
  await assert.rejects(h.playlist({ id: 'bad id!' }), { kind: 'bad_request' });
});

test('album pages fill track album refs and find the play-all playlist', async () => {
  const al = {
    header: { type: 'MusicResponsiveHeader', title: text('Discovery'),
      subtitle: { text: 'Album • 2001', runs: [{ text: 'Album' }, { text: ' • ' }, { text: '2001' }] },
      strapline_text_one: { text: 'Daft Punk', runs: [{ text: 'Daft Punk', endpoint: { payload: { browseId: 'UCdaftpunkdaftpunkdaftpu' } } }] },
      second_subtitle: { text: '14 songs • 1 hour', runs: [{ text: '14 songs' }, { text: ' • ' }, { text: '1 hour' }] },
      thumbnail: { contents: thumbs },
      buttons: [{ type: 'MusicPlayButton', endpoint: { payload: { playlistId: 'OLAK5uy_fake' } } }] },
    contents: [song('aaaaaaaaaaa')],
    sections: [{ type: 'MusicCarouselShelf', header: { title: text('Other versions') }, contents: [] }],
  };
  const h = await handlersWithSession({ music: { getAlbum: async () => al } });
  const page = await h.album({ id: 'MPREb_discovery' });
  assert.equal(page.title, 'Discovery');
  assert.equal(page.album_type, 'Album');
  assert.equal(page.year, '2001');
  assert.deepEqual(page.artists, [{ name: 'Daft Punk', id: 'UCdaftpunkdaftpunkdaftpu' }]);
  assert.equal(page.track_count, '14 songs');
  assert.equal(page.duration_text, '1 hour');
  assert.equal(page.playlist_id, 'OLAK5uy_fake');
  assert.deepEqual(page.tracks[0].album, { name: 'Discovery', id: 'MPREb_discovery' });
  assert.equal(page.tracks[0].thumbnail, 'https://lh3.googleusercontent.com/fake=w544-h544');
  assert.deepEqual(page.shelves, [{ title: 'Other versions', items: [], more: null }]);
});

test('artist pages map header and shelves', async () => {
  const ar = {
    header: { type: 'MusicImmersiveHeader', title: text('Daft Punk'), description: text('French duo'),
      thumbnail: { contents: thumbs }, subscription_button: { subscribed_text: text('Subscribed') } },
    sections: [{ type: 'MusicShelf', title: text('Songs'), contents: [song('aaaaaaaaaaa')],
      bottom_button: { endpoint: { payload: { browseId: 'VLOLAK5uy_songs' } } } }],
  };
  const h = await handlersWithSession({ music: { getArtist: async () => ar } });
  const page = await h.artist({ id: 'UCdaftpunkdaftpunkdaftpu' });
  assert.equal(page.name, 'Daft Punk');
  assert.equal(page.description, 'French duo');
  assert.equal(page.subscribers, null);
  assert.deepEqual(page.shelves[0].more, { kind: 'playlist', id: 'OLAK5uy_songs' });
  await assert.rejects(h.artist({ id: 'UCshort' }), { kind: 'bad_request' });
});


test('parsed editable playlist keeps editability when the selected header is inner', async () => {
  for (const editable of [true, false]) {
    const inner = { musicResponsiveHeaderRenderer: { title: { runs: [{ text: 'Synthetic mix' }] }, buttons: [] } };
    const header = editable ? { musicEditablePlaylistDetailHeaderRenderer: { header: inner, playlistId: 'PLfake123' } } : inner;
    const pl = new YTMusic.Playlist({ data: { contents: { sectionListRenderer: { contents: [header] } } } }, {});
    assert.equal(pl.header.type, 'MusicResponsiveHeader');
    const h = await handlersWithSession({ music: { getPlaylist: async () => pl } });
    const page = await h.playlist({ id: 'LM' });
    assert.equal(page.editable, editable);
    assert.equal(page.title, 'Synthetic mix');
    assert.equal(page.cursor, null);
  }
});

test('page ids reject malformed and non-string values before upstream calls', async () => {
  let calls = 0;
  const get = async () => { calls++; return {}; };
  const h = await handlersWithSession({ music: { getPlaylist: get, getAlbum: get, getArtist: get } });
  for (const method of ['playlist', 'album', 'artist']) {
    for (const id of [undefined, null, 42, {}, [], '', 'bad id!', 'x'.repeat(129)]) {
      await assert.rejects(h[method]({ id }), { kind: 'bad_request' });
    }
  }
  await assert.rejects(h.album({ id: 'MPREabc' }), { kind: 'bad_request' });
  await assert.rejects(h.artist({ id: 'UCshort' }), { kind: 'bad_request' });
  assert.equal(calls, 0);
});

test('playlist validates normalized ids before upstream calls', async () => {
  const calls = [];
  const h = await handlersWithSession({ music: { getPlaylist: async id => { calls.push(id); return {}; } } });
  for (const id of ['VL', 'VLx', 'VL_', 'VL-', 'x', 'x'.repeat(81), `VL${'x'.repeat(81)}`]) {
    await assert.rejects(h.playlist({ id }), { kind: 'bad_request' });
  }
  assert.deepEqual(calls, []);
  for (const id of ['LM', 'xx', 'x'.repeat(80)]) {
    for (const input of [id, `VL${id}`]) {
      assert.equal((await h.playlist({ id: input })).id, id);
      assert.equal(calls.at(-1), id);
    }
  }
});

test('missing parser header text maps to null', () => {
  const empty = new Misc.Text({});
  assert.equal(browse.playlistPageFromPlaylist({ header: { strapline_text_one: empty } }, 'LM', () => null).author, null);
  assert.equal(browse.artistPageFromArtist({ header: { description: empty } }, 'UCfake').description, null);
});

test('shelf validates params and maps the parsed memo using the browse endpoint', async () => {
  const calls = [];
  const nodes = [song('aaaaaaaaaaa'), { type: 'MusicTwoRowItem', item_type: 'artist', id: 'UCfake', title: 'Artist' }];
  const parsed = { contents_memo: { getType: (...types) => nodes.filter(n => types.some(t => t.type === n.type)) } };
  const h = await handlersWithSession({ actions: { execute: async (...args) => { calls.push(args); return parsed; } } });
  for (const id of [undefined, null, 42, {}, [], 'x', 'bad id', 'x'.repeat(129)]) {
    await assert.rejects(h.shelf({ id }), { kind: 'bad_request' });
  }
  for (const params of [null, 42, {}, [], '', 'bad params!', 'x'.repeat(2049)]) {
    await assert.rejects(h.shelf({ id: 'browse_id', params }), { kind: 'bad_request' });
  }
  assert.equal(calls.length, 0);
  for (const id of ['browse_id', 'constructor', 'toString', '__proto__', 'x'.repeat(128)]) {
    const page = await h.shelf({ id, params: 'abc_%=-' });
    assert.deepEqual(page.items.map(n => n.kind), ['song', 'artist']);
    assert.equal(page.cursor, null);
    assert.deepEqual(calls.at(-1), ['/browse', { browseId: id, params: 'abc_%=-', client: 'YTMUSIC', parse: true }]);
  }
  await h.shelf({ id: 'browse_id' });
  assert.deepEqual(calls.at(-1), ['/browse', { browseId: 'browse_id', params: undefined, client: 'YTMUSIC', parse: true }]);
  assert.deepEqual(browse.itemListFromBrowse({}), { items: [], cursor: null });
});

test('page builders preserve existing album fields and expose nullable empty shapes', () => {
  const source = { items: [entry('aaaaaaaaaaa', 'S1')] };
  const calls = [];
  const page = browse.playlistPageFromPlaylist(source, 'LM', (...args) => { calls.push(args); return 'cursor'; });
  assert.deepEqual(calls, [['entries', source]]);
  assert.equal(page.cursor, 'cursor');
  assert.equal(page.editable, false);
  const al = browse.albumPageFromAlbum({ contents: [{ ...song('aaaaaaaaaaa'), album: { name: 'Original', id: 'MPREoriginal' }, thumbnail: thumbs }] }, 'MPREfake');
  assert.deepEqual(al.tracks[0].album, { name: 'Original', id: 'MPREoriginal' });
  assert.equal(al.tracks[0].thumbnail, thumbs[0].url);
  assert.equal(Object.hasOwn(al, 'cursor'), false);
  assert.deepEqual(browse.artistPageFromArtist({}, 'UCfake'), { id: 'UCfake', name: '', description: null, subscribers: null, thumbnail: null, shelves: [] });
  assert.equal(browse.checkId(browse.PLAYLIST_ID, 'LM'), 'LM');
  assert.equal(browse.checkId(browse.ALBUM_ID, 'MPREfake'), 'MPREfake');
  assert.equal(browse.checkId(browse.ARTIST_ID, 'UCdaftpunkdaftpunkdaftpu'), 'UCdaftpunkdaftpunkdaftpu');
});

test('new page handlers require sessions and classify upstream errors', async () => {
  const absent = await handlersWithSession(null);
  const fail = async () => { throw new TypeError('offline'); };
  const broken = await handlersWithSession({ music: { getPlaylist: fail, getAlbum: fail, getArtist: fail }, actions: { execute: fail } });
  for (const [method, id] of [['playlist', 'LM'], ['album', 'MPREfake'], ['artist', 'UCdaftpunkdaftpunkdaftpu'], ['shelf', 'browse_id']]) {
    await assert.rejects(absent[method]({ id }), { kind: 'auth_expired' });
    await assert.rejects(broken[method]({ id }), { kind: 'network', retryable: true });
  }
});

test('library sections browse their ids and page with cursors', async () => {
  const seen = [];
  const yt = { actions: { execute: async (...args) => { seen.push(args); return { data: {} }; } } };
  const lib = { contents: [{ items: [{ item_type: 'playlist', id: 'VLPLmine', title: text('Mine') }] }], has_continuation: true,
    getContinuation: async () => ({ contents: { contents: [song('aaaaaaaaaaa')] }, has_continuation: false }) };
  const h = await handlersWithSession(yt, { makeLibrary: (res, actions) => { assert.deepEqual(res, { data: {} }); assert.equal(actions, yt.actions); return lib; } });
  for (const [section, browseId] of Object.entries({ playlists: 'FEmusic_liked_playlists', albums: 'FEmusic_liked_albums', artists: 'FEmusic_library_corpus_track_artists', songs: 'FEmusic_liked_videos' })) {
    const list = await h.library({ section });
    assert.deepEqual(seen.at(-1), ['/browse', { browseId, client: 'YTMUSIC' }]);
    assert.equal(list.items[0].id, 'PLmine');
    assert.match(list.cursor, /^[0-9a-f]{16}$/);
    assert.equal((await h.more({ cursor: list.cursor })).items[0].video_id, 'aaaaaaaaaaa');
  }
  seen.length = 0;
  for (const section of ['podcasts', 'toString', 'constructor', '__proto__', 42, ['songs'], null, undefined]) await assert.rejects(h.library({ section }), { kind: 'bad_request' });
  assert.deepEqual(seen, []);
});

test('history groups by shelf using the installed MusicShelf class', async () => {
  const { YTNodes } = await import('youtubei.js');
  const h = await handlersWithSession({ actions: { execute: async (path, args) => {
    assert.equal(path, '/browse');
    assert.deepEqual(args, { browseId: 'FEmusic_history', client: 'YTMUSIC', parse: true });
    return { contents_memo: { getType: type => { assert.equal(type, YTNodes.MusicShelf); return [shelf('Today', ['aaaaaaaaaaa']), shelf('Yesterday', ['bbbbbbbbbbb'])]; } } };
  } } });
  assert.deepEqual((await h['library.history']({})).shelves.map(s => s.title), ['Today', 'Yesterday']);
});

for (const [method, section] of [['library.playlists', 'playlists'], ['library.albums', 'albums'], ['library.artists', 'artists']]) {
  test(`${method} dispatches to its library section`, async () => {
    const calls = [];
    const h = await handlersWithSession({ actions: { execute: async (_path, args) => { calls.push(args.browseId); return { data: {} }; } } }, { makeLibrary: () => ({ contents: [] }) });
    assert.deepEqual(await h[method]({ section: 'songs' }), { items: [], cursor: null });
    assert.deepEqual(calls, [browse.LIBRARY[section]]);
  });
}

test('library.liked dispatches to the LM playlist', async () => {
  const calls = [];
  const h = await handlersWithSession({ music: { getPlaylist: async id => { calls.push(id); return { items: [song('aaaaaaaaaaa')] }; } } });
  assert.deepEqual(await h['library.liked']({ id: 'PLother' }), await h.playlist({ id: 'LM' }));
  assert.deepEqual(calls, ['LM', 'LM']);
});

test('library captures its cursor store before session replacement', async () => {
  let release;
  const pending = new Promise(resolve => { release = resolve; });
  const actions = { execute: () => pending };
  const h = await handlersWithSession({ actions }, { makeLibrary: (_res, actual) => { assert.equal(actual, actions); return { contents: [], has_continuation: true }; } });
  const oldStore = h.__debugState().cursors;
  const request = h.library({ section: 'songs' });
  await h['session.set']({ cookies: fakeCookies }, { emit() {} });
  release({ data: {} });
  const result = await request;
  assert.ok(oldStore.take(result.cursor));
  assert.equal(h.__debugState().cursors.map.size, 0);
  await assert.rejects(h.more({ cursor: result.cursor }), { kind: 'cursor_expired' });
});

test('library default constructor parses synthetic grid and shelf responses and continuations', async () => {
  for (const grid of [true, false]) {
    const node = { musicTwoRowItemRenderer: { thumbnailRenderer: { musicThumbnailRenderer: { thumbnail: { thumbnails: [] } } }, title: { simpleText: 'Mine' }, subtitle: { runs: [] }, navigationEndpoint: { browseEndpoint: { browseId: 'VLPLmine', browseEndpointContextSupportedConfigs: { browseEndpointContextMusicConfig: { pageType: 'MUSIC_PAGE_TYPE_PLAYLIST' } } } } } };
    const item = grid ? node : { musicResponsiveListItemRenderer: {
      navigationEndpoint: node.musicTwoRowItemRenderer.navigationEndpoint,
      flexColumns: [{ musicResponsiveListItemFlexColumnRenderer: { text: { runs: [{ text: 'Mine' }] } } }],
    } };
    const contents = { [grid ? 'items' : 'contents']: [item], continuations: [{ nextContinuationData: { continuation: 'synthetic' } }] };
    let calls = 0;
    const h = await handlersWithSession({ actions: { execute: async () => {
      if (calls++ === 0) return { data: { contents: { sectionListRenderer: { contents: [{ [grid ? 'gridRenderer' : 'musicShelfRenderer']: contents }] } } } };
      return { data: { continuationContents: { [grid ? 'gridContinuation' : 'musicShelfContinuation']: { [grid ? 'items' : 'contents']: [item] } } } };
    } } });
    const page = await h.library({ section: 'playlists' });
    assert.equal(page.items[0].id, 'PLmine');
    const more = await h.more({ cursor: page.cursor });
    assert.equal(more.items[0].id, 'PLmine');
    assert.equal(more.cursor, null);
  }
});

test('library and history require sessions and classify failures', async () => {
  const absent = await handlersWithSession(null);
  const broken = await handlersWithSession({ actions: { execute: async () => { throw new TypeError('offline'); } } });
  for (const [method, params] of [['library', { section: 'songs' }], ['library.history', {}]]) {
    await assert.rejects(absent[method](params), { kind: 'auth_expired' });
    await assert.rejects(broken[method](params), { kind: 'network', retryable: true });
  }
});
