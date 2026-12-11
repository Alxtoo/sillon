import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Parser, Misc } from 'youtubei.js';
import { mapItem, mapItems, mapShelf, mapShelves, mapEntry, setVideoIdOf, playlistIdFromEndpoint, textOf, largestThumbnail } from '../src/browse-map.mjs';
import { toTrack } from '../src/tracks.mjs';
import { searchPageFromResult } from '../src/browse.mjs';

const text = s => ({ text: s, runs: [{ text: s }], toString: () => s });
const thumbs = [{ url: 'https://example.invalid/small', width: 60 }, { url: 'https://example.invalid/large', width: 226 }];
const artist = { name: 'Artist A', channel_id: 'UCaaaaaaaaaaaaaaaaaaaaaa' };
const listSong = { item_type: 'song', id: 'aaaaaaaaaaa', title: 'Song A', artists: [artist], album: { id: 'MPREb_album', name: 'Album A' }, duration: { seconds: 185 }, thumbnail: { contents: thumbs } };
const track = { video_id: 'aaaaaaaaaaa', title: 'Song A', artists: [{ name: artist.name, id: artist.channel_id }], album: { id: 'MPREb_album', name: 'Album A' }, duration_s: 185, thumbnail: thumbs[1].url };
const browse = (id, kind) => ({ browseEndpoint: { browseId: id, browseEndpointContextSupportedConfigs: { browseEndpointContextMusicConfig: { pageType: `MUSIC_PAGE_TYPE_${kind}` } } } });
const run = (value, endpoint) => ({ text: value, ...(endpoint ? { navigationEndpoint: endpoint } : {}) });
const artistRun = run(artist.name, browse(artist.channel_id, 'ARTIST'));
const column = runs => ({ musicResponsiveListItemFlexColumnRenderer: { text: { runs } } });
function rawList(kind, setId) {
  const playable = kind === 'song' || kind === 'video';
  const endpoint = playable ? { watchEndpoint: { videoId: 'aaaaaaaaaaa', watchEndpointMusicSupportedConfigs: { watchEndpointMusicConfig: { musicVideoType: kind === 'song' ? 'MUSIC_VIDEO_TYPE_ATV' : 'MUSIC_VIDEO_TYPE_OMV' } } } } : browse(kind === 'album' ? 'MPREb_album' : artist.channel_id, kind.toUpperCase());
  return { musicResponsiveListItemRenderer: {
    navigationEndpoint: endpoint,
    playlistItemData: { videoId: 'aaaaaaaaaaa', playlistSetVideoId: 'NOT_EXPOSED' },
    flexColumns: [column([run(playable ? 'Song A' : kind === 'album' ? 'Album A' : 'Artist A', endpoint)]), column(kind === 'album' ? [run('Album'), run(' • '), artistRun, run(' • '), run('2024')] : [artistRun, run(' • '), run('3:05')])],
    thumbnail: { musicThumbnailRenderer: { thumbnail: { thumbnails: thumbs } } },
    ...(setId ? { menu: { menuRenderer: { items: [{ menuServiceItemRenderer: { text: { simpleText: 'Remove' }, serviceEndpoint: { playlistEditEndpoint: { playlistId: 'PLfake', actions: [{ action: 'ACTION_REMOVE_VIDEO', setVideoId: setId }] } } } }] } } } : {}),
  } };
}
function rawTwo(kind, subtitle) {
  return { musicTwoRowItemRenderer: { title: { simpleText: 'Title' }, subtitle: { runs: subtitle }, navigationEndpoint: browse(kind === 'album' ? 'MPREb_album' : kind === 'playlist' ? 'VLPLfake' : artist.channel_id, kind.toUpperCase()), thumbnailRenderer: { musicThumbnailRenderer: { thumbnail: { thumbnails: thumbs } } } } };
}

function rawCard(endpoint, subtitle, contents = []) {
  return { musicCardShelfRenderer: {
    title: { runs: [run('Primary', endpoint)] }, subtitle: { runs: subtitle }, onTap: endpoint,
    header: { musicCardShelfHeaderBasicRenderer: { title: { simpleText: 'Top result' } } },
    thumbnail: { musicThumbnailRenderer: { thumbnail: { thumbnails: thumbs } } }, contents,
  } };
}
test('real parser card artist primary precedes secondary songs', () => {
  const node = Parser.parseItem(rawCard(browse(artist.channel_id, 'ARTIST'), [run('Artist'), run(' • '), run('1.2M subscribers')], [rawList('song')]));
  assert.deepEqual(mapShelf(node).items, [
    { kind: 'artist', id: artist.channel_id, name: 'Primary', subscribers: '1.2M subscribers', thumbnail: thumbs[1].url },
    { kind: 'song', ...track, album: null },
  ]);
});
test('real parser card playable primary keeps metadata', () => {
  for (const [type, kind] of [['ATV', 'song'], ['OMV', 'video']]) {
    const endpoint = { watchEndpoint: { videoId: 'bbbbbbbbbbb', watchEndpointMusicSupportedConfigs: { watchEndpointMusicConfig: { musicVideoType: `MUSIC_VIDEO_TYPE_${type}` } } } };
    const node = Parser.parseItem(rawCard(endpoint, [run(kind === 'song' ? 'Song' : 'Video'), run(' • '), artistRun, run(' • '), run('3:05')]));
    assert.deepEqual(mapShelf(node).items, [{ kind, ...track, video_id: 'bbbbbbbbbbb', title: 'Primary', album: null }]);
  }
});
test('real parser card album and playlist primaries and unsupported kinds', () => {
  for (const [page, id, kind] of [['ALBUM', 'MPREb_album', 'album'], ['PLAYLIST', 'VLPLfake', 'playlist']]) {
    const node = Parser.parseItem(rawCard(browse(id, page), [run(page === 'ALBUM' ? 'Album' : 'Playlist'), run(' • '), artistRun, run(' • '), run('2024')]));
    assert.equal(mapShelf(node).items[0]?.kind, kind);
    assert.equal(mapShelf(node).items[0]?.id, id.replace(/^VL/, ''));
  }
  const node = Parser.parseItem(rawCard(browse('MPSPfake', 'PODCAST_SHOW_DETAIL_PAGE'), [run('Podcast')]));
  assert.deepEqual(mapShelf(node).items, []);
});

const atv = videoId => ({ payload: { videoId, watchEndpointMusicSupportedConfigs: { watchEndpointMusicConfig: { musicVideoType: 'MUSIC_VIDEO_TYPE_ATV' } } } });
const linked = (value, browseId) => ({ text: value, endpoint: { payload: { browseId } } });
const plainCard = (on_tap, runs) => ({ type: 'MusicCardShelf', header: { title: text('Top result') }, title: text('Primary'), on_tap, subtitle: { runs }, thumbnail: thumbs, contents: [listSong] });
const malformedLinks = [linked('Bad artist', 42), linked('Bad album', { id: 'MPREb_x' }), run(' • '), linked(artist.name, artist.channel_id), run(' • '), linked('Album A', 'MPREb_album'), run(' • '), run('3:05')];
test('card subtitle runs with non-string browse ids drop only those links', () => {
  assert.deepEqual(mapShelf(plainCard(atv('bbbbbbbbbbb'), malformedLinks)).items, [
    { kind: 'song', ...track, video_id: 'bbbbbbbbbbb', title: 'Primary' },
    { kind: 'song', ...track },
  ]);
});
test('card primary endpoints with non-string ids yield no primary', () => {
  for (const on_tap of [atv(12345678901), atv({ id: 'bbbbbbbbbbb' }), { payload: { videoId: 0, ...browse('MPREb_album', 'ALBUM').browseEndpoint } }, { payload: browse(['UCaaaaaaaaaaaaaaaaaaaaaa'], 'ARTIST').browseEndpoint }]) {
    assert.deepEqual(mapShelf(plainCard(on_tap, malformedLinks)).items, [{ kind: 'song', ...track }]);
  }
});
test('search page builder survives cards with non-string ids', () => {
  const page = searchPageFromResult({ contents: [plainCard(atv('bbbbbbbbbbb'), malformedLinks), plainCard(atv(7), malformedLinks)] }, 'q');
  assert.deepEqual(page.shelves.map(s => s.items.map(i => i.video_id)), [['bbbbbbbbbbb', 'aaaaaaaaaaa'], ['aaaaaaaaaaa']]);
});

test('maps a list song using the Track shape', () => assert.deepEqual(mapItem(listSong), { kind: 'song', ...track }));
test('maps two-row albums playlists and artists', () => {
  assert.deepEqual(mapItem({ item_type: 'album', id: 'MPREb_album', title: text('Album A'), subtitle: { runs: [run('Album')] }, artists: [artist], year: '2024', thumbnail: thumbs }), { kind: 'album', id: 'MPREb_album', title: 'Album A', artists: track.artists, year: '2024', album_type: 'Album', thumbnail: thumbs[1].url });
  assert.deepEqual(mapItem({ item_type: 'playlist', id: 'VLPLfake', title: text('Mix'), subtitle: { runs: [run('Playlist'), run(' • '), run('YouTube Music'), run(' • '), run('50 songs')] }, item_count: '50 songs', thumbnail: thumbs }), { kind: 'playlist', id: 'PLfake', title: 'Mix', author: 'YouTube Music', item_count: '50 songs', thumbnail: thumbs[1].url });
  assert.deepEqual(mapItem({ item_type: 'artist', id: artist.channel_id, title: text('Band'), subscribers: '1.2M subscribers', thumbnail: thumbs }), { kind: 'artist', id: artist.channel_id, name: 'Band', subscribers: '1.2M subscribers', thumbnail: thumbs[1].url });
});
test('unknown_and_partial_items_never_throw', () => {
  for (const node of [null, undefined, {}, { item_type: 'podcast_show', id: 'x' }, { item_type: 'endpoint' }, { item_type: 'unknown' }, { item_type: 'album' }, { item_type: 'song' }, { type: 'MusicNavigationButton' }]) assert.equal(mapItem(node), null);
  assert.deepEqual(mapItem({ item_type: 'song', id: 'bbbbbbbbbbb', title: 'B' }), { kind: 'song', video_id: 'bbbbbbbbbbb', title: 'B', artists: [], album: null, duration_s: null, thumbnail: null });
});
test('mapItems deduplicates by kind and id', () => assert.deepEqual(mapItems([listSong, null, listSong, { ...listSong, item_type: 'video' }]).map(i => i.kind), ['song', 'video']));
test('shelves include stateless more targets and grids', () => {
  assert.deepEqual(mapShelf({ header: { title: text('Listen again') }, contents: [listSong] }), { title: 'Listen again', items: [mapItem(listSong)], more: null });
  assert.deepEqual(mapShelf({ title: 'Songs', bottom_button: { endpoint: { payload: { browseId: 'VLPLfake' } } } }).more, { kind: 'playlist', id: 'PLfake' });
  for (const params of ['fake-params', null]) assert.deepEqual(mapShelf({ title: 'Albums', header: { more_content: { endpoint: { payload: { browseId: 'UCfake', params } } } } }).more, { kind: 'browse', id: 'UCfake', params });
  assert.equal(mapShelf({ title: '', contents: [] }), null);
  assert.equal(mapShelf({ title: 'X', endpoint: { payload: { videoId: 'aaaaaaaaaaa' } } }).more, null);
  assert.equal(mapShelves([null, { items: [listSong] }]).length, 1);
});
test('playlist ids lose only the VL prefix', () => {
  assert.equal(playlistIdFromEndpoint({ payload: { browseId: 'VLPL123' } }), 'PL123');
  assert.equal(playlistIdFromEndpoint({ payload: { browseId: 'MPREb_x' } }), null);
  assert.equal(playlistIdFromEndpoint(), null);
});
test('text and thumbnails tolerate missing values and wrappers', () => {
  for (const value of [null, undefined, {}, '  ']) assert.equal(textOf(value), null);
  assert.equal(textOf(text(' A ')), 'A');
  assert.equal(largestThumbnail({ contents: [null, ...thumbs] }), thumbs[1].url);
  assert.equal(largestThumbnail([null]), null);
  assert.equal(toTrack({ video_id: 'aaaaaaaaaaa', thumbnail: { contents: thumbs } }).thumbnail, thumbs[1].url);
});
test('textOf preserves real parser text and maps absent text to null', () => {
  for (const data of [undefined, {}, { runs: [] }, { simpleText: '' }]) {
    assert.equal(textOf(new Misc.Text(data)), null);
  }
  assert.equal(textOf(new Misc.Text({ simpleText: ' A ' })), 'A');
  assert.equal(textOf(new Misc.Text({ runs: [{ text: ' B ' }] })), 'B');
  assert.equal(textOf(' N/A '), 'N/A');
  assert.equal(textOf({ text: ' C ' }), 'C');
});
for (const kind of ['song', 'video', 'album', 'artist', 'library_artist']) test(`real parser maps responsive ${kind}`, () => {
  const node = Parser.parseItem(rawList(kind));
  assert.equal(node.item_type, kind);
  const item = mapItem(node);
  assert.equal(item.kind, kind === 'library_artist' ? 'artist' : kind);
  assert.equal(item.thumbnail, thumbs[1].url);
  if (kind === 'album') { assert.deepEqual(item.artists, track.artists); assert.equal(item.year, '2024'); assert.equal(item.album_type, 'Album'); }
  if (kind === 'song' || kind === 'video') { assert.deepEqual(item.artists, track.artists); assert.equal(item.duration_s, 185); }
  if (kind.includes('artist')) assert.equal(item.id, artist.channel_id);
});
test('real parser maps composite library artist browse ids to channel ids', () => {
  const raw = rawList('library_artist');
  raw.musicResponsiveListItemRenderer.navigationEndpoint = browse(`MPLA${artist.channel_id}`, 'LIBRARY_ARTIST');
  const node = Parser.parseItem(raw);
  assert.equal(node.item_type, 'library_artist');
  assert.deepEqual(mapItem(node), { kind: 'artist', id: artist.channel_id, name: 'Artist A', subscribers: null, thumbnail: thumbs[1].url });
});
test('real parser normalizes composite artist ids populated from browse endpoints', () => {
  const raw = rawList('artist');
  raw.musicResponsiveListItemRenderer.navigationEndpoint = browse(`MPLA${artist.channel_id}`, 'ARTIST');
  const node = Parser.parseItem(raw);
  assert.equal(node.item_type, 'artist');
  assert.equal(node.id, `MPLA${artist.channel_id}`);
  assert.deepEqual(mapItem(node), { kind: 'artist', id: artist.channel_id, name: 'Artist A', subscribers: null, thumbnail: thumbs[1].url });
});
test('artist endpoint ids accept only plain or composite channel ids', () => {
  for (const item_type of ['artist', 'library_artist']) {
    for (const browseId of [artist.channel_id, `MPLA${artist.channel_id}`]) {
      assert.equal(mapItem({ item_type, endpoint: { payload: { browseId } } }).id, artist.channel_id);
    }
    for (const browseId of ['MPLAother', 'UCshort', `MPLA${artist.channel_id}x`, 'other', null]) {
      assert.equal(mapItem({ item_type, endpoint: { payload: { browseId } } }), null);
    }
  }
});
test('real parser maps two-row playlist author from subtitle', () => {
  const node = Parser.parseItem(rawTwo('playlist', [run('Playlist'), run(' • '), run('YouTube Music'), run(' • '), run('50 songs')]));
  assert.equal(node.author, undefined);
  assert.deepEqual(mapItem(node), { kind: 'playlist', id: 'PLfake', title: 'Title', author: 'YouTube Music', item_count: '50 songs', thumbnail: thumbs[1].url });
  assert.equal(mapItem(Parser.parseItem(rawTwo('playlist', [run('Playlist'), run(' • '), run('50 songs')]))).author, null);
});
test('real parser excludes parsed playlist counts from author candidates', () => {
  for (const count of ['50+ songs', ' 50+ songs ']) {
    const node = Parser.parseItem(rawTwo('playlist', [run('Playlist'), run(' • '), run(count)]));
    assert.equal(node.item_count, count);
    assert.deepEqual(mapItem(node), { kind: 'playlist', id: 'PLfake', title: 'Title', author: null, item_count: '50+ songs', thumbnail: thumbs[1].url });
    const withAuthor = Parser.parseItem(rawTwo('playlist', [run('Playlist'), run(' • '), run(count), run(' • '), run('YouTube Music')]));
    assert.equal(mapItem(withAuthor).author, 'YouTube Music');
  }
});
test('real parser preserves distinct removal identities for duplicate entries', () => {
  const nodes = ['SET1', 'SET2'].map(id => Parser.parseItem(rawList('song', id)));
  assert.equal(nodes[0].playlist_set_video_id, undefined);
  assert.equal(nodes[0].menu.items[0].endpoint.payload.actions[0].setVideoId, 'SET1');
  const entries = nodes.map(mapEntry);
  assert.deepEqual(entries.map(e => e.set_video_id), ['SET1', 'SET2']);
  assert.deepEqual(entries[0].track, entries[1].track);
  assert.equal(mapEntry(Parser.parseItem(rawList('song'))).set_video_id, null);
  assert.equal(mapEntry({ item_type: 'album', id: 'MPREb_album' }), null);
});
test('removal identity prefers explicit fields and searches nested menus', () => {
  const nested = { menu: { items: [{ endpoint: { open_popup: { popup: { items: [{ endpoint: { payload: { actions: [{ action: 'OTHER', setVideoId: 'wrong' }, { action: 'ACTION_REMOVE_VIDEO', setVideoId: 'nested' }] } } }] } } } }] } };
  assert.equal(setVideoIdOf(nested), 'nested');
  assert.equal(setVideoIdOf({ ...nested, playlist_set_video_id: 'explicit' }), 'explicit');
  assert.equal(setVideoIdOf({ ...nested, set_video_id: 'explicit2' }), 'explicit2');
  assert.equal(setVideoIdOf(listSong), null);
});
