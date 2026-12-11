import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { sanitize, ENUM_VALUES } from '../src/sanitize.mjs';

test('explicit identity fields never use parser text exemptions', () => {
  for (const key of ['accountName', 'channelHandle', 'handle', 'email', 'displayName', 'ownerName', 'ownerEmail', 'userDisplayName', 'display_name']) {
    for (const value of ['42 songs', '2024', '3:05', 'Album', '33612345678', '2 hours, 5 minutes', ' • ']) {
      assert.ok(!JSON.stringify(sanitize({ [key]: value })).includes(value), `${key} must redact identity text`);
      assert.ok(!JSON.stringify(sanitize({ [key]: { runs: [{ text: value }] } })).includes(value), `${key} must redact wrapped identity text`);
    }
  }
});

const raw = {
  responseContext: { visitorData: 'CgtSECRET', serviceTrackingParams: [{ params: [{ key: 'k', value: 'v' }] }] },
  trackingParams: 'CAAQSECRET',
  frameworkUpdates: { entityBatchUpdate: { mutations: [{ payload: 'x' }] } },
  contents: { musicResponsiveListItemRenderer: {
    flexColumns: [{ musicResponsiveListItemFlexColumnRenderer: { text: { runs: [
      { text: 'My Secret Playlist', navigationEndpoint: { clickTrackingParams: 'CBQQSECRET', browseEndpoint: { browseId: 'VLPLabcdefghijklmnop', browseEndpointContextSupportedConfigs: { browseEndpointContextMusicConfig: { pageType: 'MUSIC_PAGE_TYPE_PLAYLIST' } } } } },
      { text: ' • ' }, { text: '42 songs' }, { text: '3:05' }, { text: '2024' }, { text: 'Album' },
      { text: 'Alex Owner', navigationEndpoint: { browseEndpoint: { browseId: 'UCabcdefghijklmnopqrstuv' } } },
    ] } } }],
    playlistItemData: { videoId: 'aaaaaaaaaaa', playlistSetVideoId: '56B44F6D10557CC6' },
    thumbnail: { musicThumbnailRenderer: { thumbnail: { thumbnails: [{ url: 'https://lh3.googleusercontent.com/REAL=w120-h120-l90-rj', width: 120, height: 120 }] } } },
    menu: { menuRenderer: { items: [{ menuNavigationItemRenderer: { text: { runs: [{ text: 'Start radio' }] }, icon: { iconType: 'MIX' },
      navigationEndpoint: { watchEndpoint: { videoId: 'aaaaaaaaaaa', playlistId: 'RDAMVMaaaaaaaaaaa', params: 'wAEB8gEC' } } } }] } },
    accountName: 'Alex Owner', email: 'someone@example.com',
    continuations: [{ nextContinuationData: { continuation: '4qmFsgSECRETTOKEN' } }],
  } },
};

test('drops tracking blobs and keeps structure', () => {
  const s = sanitize(raw);
  assert.equal(s.responseContext, undefined);
  assert.equal(s.trackingParams, undefined);
  assert.equal(s.frameworkUpdates, undefined);
  const item = s.contents.musicResponsiveListItemRenderer;
  const r = item.flexColumns[0].musicResponsiveListItemFlexColumnRenderer.text.runs;
  assert.equal(r.length, 7);
  assert.equal(r[0].navigationEndpoint.clickTrackingParams, undefined);
  assert.equal(r[0].navigationEndpoint.browseEndpoint.browseEndpointContextSupportedConfigs.browseEndpointContextMusicConfig.pageType, 'MUSIC_PAGE_TYPE_PLAYLIST');
  assert.equal(item.menu.menuRenderer.items[0].menuNavigationItemRenderer.icon.iconType, 'UNKNOWN_ENUM');
});

test('replaces personal text but keeps parser-relevant patterns', () => {
  const r = sanitize(raw).contents.musicResponsiveListItemRenderer.flexColumns[0].musicResponsiveListItemFlexColumnRenderer.text.runs;
  assert.match(r[0].text, /^Text \d+$/);
  assert.deepEqual(r.slice(1, 6).map(x => x.text), [' • ', '42 songs', '3:05', '2024', 'Album']);
  assert.match(r[6].text, /^Text \d+$/);
  const json = JSON.stringify(sanitize(raw));
  for (const secret of ['My Secret Playlist', 'Alex Owner', 'someone@example.com', 'SECRET', 'REAL', 'PLabcdefghijklmnop', 'UCabcdefghijklmnopqrstuv', '56B44F6D10557CC6', 'wAEB8gEC']) {
    assert.ok(!json.includes(secret), `leaked ${secret}`);
  }
});

test('ids keep their shape, are consistent, and differ from the originals', () => {
  const s = sanitize(raw).contents.musicResponsiveListItemRenderer;
  const browseId = s.flexColumns[0].musicResponsiveListItemFlexColumnRenderer.text.runs[0].navigationEndpoint.browseEndpoint.browseId;
  assert.match(browseId, /^VLPL[A-Za-z0-9_-]{16}$/);
  const channel = s.flexColumns[0].musicResponsiveListItemFlexColumnRenderer.text.runs[6].navigationEndpoint.browseEndpoint.browseId;
  assert.match(channel, /^UC[A-Za-z0-9_-]{22}$/);
  assert.match(s.playlistItemData.videoId, /^[A-Za-z0-9_-]{11}$/);
  assert.notEqual(s.playlistItemData.videoId, 'aaaaaaaaaaa');
  const watch = s.menu.menuRenderer.items[0].menuNavigationItemRenderer.navigationEndpoint.watchEndpoint;
  assert.equal(watch.videoId, s.playlistItemData.videoId, 'same original id -> same fake id');
  assert.match(watch.playlistId, /^RDAMVM[A-Za-z0-9_-]{11}$/);
  assert.match(s.thumbnail.musicThumbnailRenderer.thumbnail.thumbnails[0].url, /^https:\/\/lh3\.googleusercontent\.com\/fake=w120-h120$/);
  assert.match(s.continuations[0].nextContinuationData.continuation, /^fake-token-\d+$/);
});

test('sanitize is deterministic and does not mutate its input', () => {
  const before = JSON.stringify(raw);
  assert.deepEqual(sanitize(raw), sanitize(raw));
  assert.equal(JSON.stringify(raw), before);
});
import { Parser } from 'youtubei.js';

test('unknown leaves fail closed, including private browse ids and handles', () => {
  const privateValues = ['Private Owner', 'private search', '/playlist?list=PLprivate', 'private-entity',
    'FEmusic_library_privately_owned_artist_X', 'private-cookie', 'private-auth', 'private-hash', 'private-pot',
    'owner@example.test', '@privateHandle'];
  const sample = { name: privateValues[0], searchEndpoint: { query: privateValues[1] },
    commandMetadata: { webCommandMetadata: { url: privateValues[2], apiUrl: '/youtubei/v1/browse' } },
    subscribedEntityKey: privateValues[3], browseId: privateValues[4],
    nested: { cookie: privateValues[5], authorization: privateValues[6], SAPISIDHASH: privateValues[7], poToken: privateValues[8] },
    email: privateValues[9], handle: privateValues[10], ownerAlias: privateValues[0],
    text: 'PRIVATE_OWNER', pageType: 'MUSIC_PAGE_TYPE_ALBUM' };
  const output = sanitize(sample);
  const json = JSON.stringify(output);
  for (const value of privateValues) assert.ok(!json.includes(value), `leaked ${value}`);
  assert.ok(!json.includes('@'));
  assert.match(output.name, /^x-\d+$/);
  assert.equal(output.name, output.ownerAlias);
  assert.match(output.searchEndpoint.query, /^Text \d+$/);
  assert.equal(output.commandMetadata.webCommandMetadata.url, '/fake');
  assert.equal(output.commandMetadata.webCommandMetadata.apiUrl, '/youtubei/v1/browse');
  assert.equal(output.pageType, 'MUSIC_PAGE_TYPE_ALBUM');
  assert.match(output.text, /^Text \d+$/);
});

test('static browse allow-list is exact and unknown arrays are sanitized', () => {
  const pages = ['FEmusic_home', 'FEmusic_liked_playlists', 'FEmusic_liked_albums',
    'FEmusic_library_corpus_track_artists', 'FEmusic_liked_videos', 'FEmusic_history',
    'FEmusic_library_landing', 'FEmusic_explore', 'FEmusic_moods_and_genres',
    'FEmusic_new_releases', 'FEmusic_charts'];
  for (const browseId of pages) assert.equal(sanitize({ browseId }).browseId, browseId);
  for (const browseId of ['SPprivate', 'MPSPprivate', 'FEmusic_home_private']) {
    assert.notEqual(sanitize({ browseId }).browseId, browseId);
  }
  assert.deepEqual(sanitize({ unknown: ['private', null, 42, false, 'private'] }),
    { unknown: ['x-1', null, 42, false, 'x-1'] });
  const sample = JSON.parse('{"__proto__":{"name":"private owner"}}');
  assert.ok(Object.hasOwn(sanitize(sample), '__proto__'));
});

test('installed parser preserves renderer node types after sanitizing', () => {
  const sample = { sectionListRenderer: {
    contents: [{ musicTwoRowItemRenderer: { thumbnailRenderer: { musicThumbnailRenderer: { thumbnail: { thumbnails: [] } } }, title: { runs: [{ text: 'Private album' }] },
      subtitle: { runs: [{ text: 'Album' }] },
      navigationEndpoint: { browseEndpoint: { browseId: 'MPREb_private',
        browseEndpointContextSupportedConfigs: { browseEndpointContextMusicConfig: { pageType: 'MUSIC_PAGE_TYPE_ALBUM' } } } } } }] } };
  const before = Parser.parseItem(sample);
  const after = Parser.parseItem(sanitize(sample));
  assert.equal(before.type, 'SectionList');
  assert.equal(after.type, before.type);
  assert.deepEqual(after.contents.map(n => n.type), before.contents.map(n => n.type));
  assert.equal(after.contents[0].type, 'MusicTwoRowItem');
});

test('query and opaque token replacements are stable and never retain parser text', () => {
  const output = sanitize({ query: 'Album', searchQuery: 'Album', text: 'Album',
    continuation: 'synthetic-token', token: 'synthetic-token' });
  assert.match(output.query, /^Text \d+$/);
  assert.equal(output.query, output.searchQuery);
  assert.equal(output.text, 'Album');
  assert.equal(output.continuation, output.token);
});

import { mapItem, mapItems } from '../src/browse-map.mjs';

const browse = (browseId, pageType) => ({ browseEndpoint: { browseId,
  browseEndpointContextSupportedConfigs: { browseEndpointContextMusicConfig: { pageType } } } });
const column = runs => ({ musicResponsiveListItemFlexColumnRenderer: { text: { runs } } });
function song(duration = '3:05') {
  return { musicResponsiveListItemRenderer: {
    playlistItemData: { videoId: 'aaaaaaaaaaa' },
    flexColumns: [column([{ text: 'Private song', navigationEndpoint: { watchEndpoint: {
      videoId: 'aaaaaaaaaaa', watchEndpointMusicSupportedConfigs: { watchEndpointMusicConfig: { musicVideoType: 'MUSIC_VIDEO_TYPE_ATV' } }
    } } }]), column([{ text: 'Private artist', navigationEndpoint: browse('UCabcdefghijklmnopqrstuv', 'MUSIC_PAGE_TYPE_ARTIST') },
      { text: 'Private album', navigationEndpoint: browse('MPREb_private', 'MUSIC_PAGE_TYPE_ALBUM') }, { text: duration }])]
  } };
}

test('uppercase private leaves and sensitive keys never inherit keep rules', () => {
  const sample = { name: 'PRIVATE_OWNER', cookie: 'PRIVATE_COOKIE', subscribedEntityKey: 'PRIVATE_ENTITY',
    runs: [{ text: 'PRIVATE_OWNER' }], nested: { authorization: 'Album', SAPISIDHASH: '2024', poToken: 'MUSIC_PAGE_TYPE_ALBUM',
      secret: '3:05', password: 'E', credential: '42 songs', session: 'Song', authVideoId: 'LM' } };
  const json = JSON.stringify(sanitize(sample));
  for (const value of ['PRIVATE_OWNER', 'PRIVATE_COOKIE', 'PRIVATE_ENTITY', ...Object.values(sample.nested)]) {
    assert.ok(!json.includes(JSON.stringify(value)), `leaked ${value}`);
  }
});

test('enum values fail closed and report each distinct pair once', () => {
  const probe = { owner: { type: 'PRIVATE_OWNER', size: 'PRIVATE_ENTITY', style: 'PRIVATE_PLAYLIST' } };
  const values = Object.fromEntries([...ENUM_VALUES.keys()].map(key => [key, 'PRIVATE_UPPERCASE']));
  const seen = [];
  const output = sanitize([probe, values, values], { onUnknownEnum: (key, value) => seen.push({ key, value }) });
  for (const value of ['PRIVATE_OWNER', 'PRIVATE_ENTITY', 'PRIVATE_PLAYLIST', 'PRIVATE_UPPERCASE']) {
    assert.ok(!JSON.stringify(output).includes(value));
  }
  assert.deepEqual(seen, [...Object.entries(probe.owner), ...Object.entries(values)].map(([key, value]) => ({ key, value })));
  for (const key of ENUM_VALUES.keys()) assert.equal(output[1][key], 'UNKNOWN_ENUM');
  assert.deepEqual(output, sanitize([probe, values, values]));
});

test('exact allowed enum values and approved namespaces survive', () => {
  for (const [key, allowed] of ENUM_VALUES) {
    if (allowed instanceof Set) for (const value of allowed) assert.equal(sanitize({ [key]: value })[key], value);
  }
  for (const [key, value] of Object.entries({ pageType: 'MUSIC_PAGE_TYPE_ALBUM', webPageType: 'WEB_PAGE_TYPE_UNKNOWN',
    musicVideoType: 'MUSIC_VIDEO_TYPE_ATV', displayPriority: 'MUSIC_RESPONSIVE_LIST_ITEM_COLUMN_DISPLAY_PRIORITY_HIGH' })) {
    assert.equal(sanitize({ [key]: value })[key], value);
  }
  assert.notEqual(sanitize({ unknown: 'ENUM_VALUE' }).unknown, 'ENUM_VALUE');
});

test('collision retry preserves two distinct mapped songs', () => {
  const samples = ['SK8ASYwMA2W', 'bbbbbbbbbbb'].map(id => JSON.parse(JSON.stringify(song()).replaceAll('aaaaaaaaaaa', id)));
  const output = sanitize(samples);
  assert.equal(mapItems(samples.map(sample => Parser.parseItem(sample))).length, 2);
  assert.equal(mapItems(output.map(sample => Parser.parseItem(sample))).length, 2);
  assert.deepEqual(output, sanitize(samples));
});

test('fake id space exhaustion throws promptly', () => {
  const result = spawnSync(process.execPath, ['--input-type=module', '--eval', `
    import assert from 'node:assert/strict';
    import { sanitize } from ${JSON.stringify(new URL('../src/sanitize.mjs', import.meta.url).href)};
    assert.throws(
      () => sanitize([...'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_'].map(id => ({ id }))),
      { name: 'Error', message: 'fake id space exhausted' },
    );
  `], { timeout: 5000, encoding: 'utf8' });
  assert.ifError(result.error);
  assert.equal(result.status, 0, result.stderr);
});

test('fake ids differ even when the original is the first generated candidate', () => {
  const input = { videoId: 'SK8ASYwMA2W', nested: { videoId: 'SK8ASYwMA2W' } };
  const output = sanitize(input);
  assert.notEqual(output.videoId, input.videoId);
  assert.match(output.videoId, /^[A-Za-z0-9_-]{11}$/);
  assert.equal(output.videoId, output.nested.videoId);
  assert.deepEqual(output, sanitize(input));
  for (const id of ['LM', 'UC', '']) assert.notEqual(sanitize({ id }).id, id);
});

test('composite browse prefixes survive with stable fake suffixes', () => {
  for (const prefix of ['MPLAUC', 'MPLA', 'MPSP', 'MPED']) {
    const browseId = prefix + 'abcdefghijklmnopqrstuv';
    const output = sanitize({ browseId, nested: { browseId } });
    assert.ok(output.browseId.startsWith(prefix));
    assert.equal(output.browseId.length, browseId.length);
    assert.notEqual(output.browseId, browseId);
    assert.equal(output.browseId, output.nested.browseId);
    assert.deepEqual(output, sanitize({ browseId, nested: { browseId } }));
  }
});

function nonNullShape(value) {
  if (value == null) return null;
  if (Array.isArray(value)) return value.map(nonNullShape);
  if (typeof value === 'object') return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, nonNullShape(v)]));
  return typeof value;
}

test('song, album, playlist and artist retain mapped non-null fields', () => {
  const samples = [song(), ...[
    ['album', 'MPREb_private', [{ text: 'Album' }, { text: 'Private artist', navigationEndpoint: browse('UCabcdefghijklmnopqrstuv', 'MUSIC_PAGE_TYPE_ARTIST') }, { text: '2024' }]],
    ['playlist', 'VLPLabcdefghijklmnop', [{ text: 'Playlist' }, { text: 'PRIVATE_OWNER' }, { text: '42 songs' }]],
    ['artist', 'UCabcdefghijklmnopqrstuv', [{ text: '1.2M subscribers' }]]
  ].map(([kind, id, runs]) => ({ musicTwoRowItemRenderer: {
    title: { runs: [{ text: 'Private title' }] }, subtitle: { runs },
    navigationEndpoint: browse(id, `MUSIC_PAGE_TYPE_${kind.toUpperCase()}`),
    thumbnailRenderer: { musicThumbnailRenderer: { thumbnail: { thumbnails: [{ url: 'https://lh3.googleusercontent.com/private=w120-h120', width: 120, height: 120 }] } } }
  } }))];
  for (const [index, sample] of samples.entries()) {
    const before = mapItem(Parser.parseItem(sample));
    const after = mapItem(Parser.parseItem(sanitize(sample)));
    assert.ok(before);
    assert.equal(before.kind, ['song', 'album', 'playlist', 'artist'][index]);
    assert.ok(after);
    assert.equal(after.kind, before.kind);
    assert.deepEqual(nonNullShape(after), nonNullShape(before), before.kind);
  }
});

test('installed parser duration survives sanitizing long minute counts', () => {
  const sample = song('123:45');
  assert.equal(Parser.parseItem(sample).duration.seconds, 7425);
  assert.deepEqual(Parser.parseItem(sanitize(sample)).duration, Parser.parseItem(sample).duration);
});
