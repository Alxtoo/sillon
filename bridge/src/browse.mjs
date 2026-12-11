import { YTMusic, YTNodes } from 'youtubei.js';
import { BridgeError } from './protocol.mjs';
import { classifyError } from './errors.mjs';
import { mapShelf, mapShelves, mapItems, mapEntry, textOf, largestThumbnail } from './browse-map.mjs';

export const FILTERS = { songs: 'song', videos: 'video', albums: 'album', artists: 'artist', playlists: 'playlist' };
export const PLAYLIST_ID = /^(VL)?[A-Za-z0-9_-]{2,80}$/;
export const ALBUM_ID = /^MPRE[A-Za-z0-9_-]{4,60}$/;
export const ARTIST_ID = /^UC[A-Za-z0-9_-]{22}$/;
export const LIBRARY = {
  playlists: 'FEmusic_liked_playlists',
  albums: 'FEmusic_liked_albums',
  artists: 'FEmusic_library_corpus_track_artists',
  songs: 'FEmusic_liked_videos',
};
export const VIDEO_ID = /^[A-Za-z0-9_-]{11}$/;
export const SET_VIDEO_ID = /^[A-Za-z0-9_-]{1,64}$/;
export const validVideoId = id => typeof id === 'string' && VIDEO_ID.test(id);
export const validSetVideoId = id => typeof id === 'string' && SET_VIDEO_ID.test(id);
const SHELF_ID = /^[A-Za-z0-9_-]{2,128}$/;
const SHELF_PARAMS = /^[A-Za-z0-9_%=-]{1,2048}$/;
const ALBUM_TYPES = new Set(['Album', 'Single', 'EP']);

export function checkId(re, id) {
  if (typeof id !== 'string' || !re.test(id)) throw new BridgeError('bad_request', 'invalid id');
  return id;
}

export function playlistIdOf(id) {
  const raw = checkId(PLAYLIST_ID, id);
  return checkId(/^[A-Za-z0-9_-]{2,80}$/, raw.startsWith('VL') ? raw.slice(2) : raw);
}

export function videoIds(list) {
  if (!Array.isArray(list) || list.length < 1 || list.length > 100 || !list.every(validVideoId)) {
    throw new BridgeError('bad_request', 'invalid video_ids');
  }
  return list;
}

const runs = t => Array.isArray(t?.runs) ? t.runs.map(r => r?.text ?? '') : (textOf(t) ? [textOf(t)] : []);
const findRun = (t, re) => runs(t).map(s => s.trim()).find(s => re.test(s)) ?? null;
const unwrapHeader = h => h?.type === 'MusicEditablePlaylistDetailHeader' ? h.header : h;
const headerThumb = h => largestThumbnail(h?.thumbnail ?? h?.thumbnails);
const runArtists = t => (t?.runs ?? [])
  .filter(r => r?.endpoint?.payload?.browseId?.startsWith?.('UC'))
  .map(r => ({ name: r.text, id: r.endpoint.payload.browseId }));

export function playlistPageFromPlaylist(pl, id, putCursor) {
  const h = unwrapHeader(pl?.header);
  const editable = pl?.header?.type === 'MusicEditablePlaylistDetailHeader'
    || (pl?.page?.contents_memo?.getType(YTNodes.MusicEditablePlaylistDetailHeader)?.length ?? 0) > 0;
  return {
    id,
    title: textOf(h?.title) ?? '',
    author: textOf(h?.strapline_text_one) ?? textOf(h?.author?.name),
    description: textOf(h?.description?.description ?? h?.description),
    track_count: findRun(h?.second_subtitle, /^\d[\d,.]*\s+(songs?|tracks?|videos?)$/i) ?? textOf(h?.song_count),
    thumbnail: headerThumb(h),
    editable,
    entries: (pl?.items ?? []).map(mapEntry).filter(Boolean),
    cursor: putCursor('entries', pl),
  };
}

export function albumPageFromAlbum(al, id) {
  const h = al?.header;
  const title = textOf(h?.title) ?? '';
  const thumbnail = headerThumb(h);
  const artists = runArtists(h?.strapline_text_one);
  const play = (h?.buttons ?? []).find(b => b?.type === 'MusicPlayButton');
  return {
    id,
    title,
    artists: artists.length ? artists : (h?.author?.name ? [{ name: textOf(h.author.name), id: h.author.channel_id ?? null }] : []),
    year: findRun(h?.subtitle, /^[12]\d{3}$/) ?? textOf(h?.year),
    album_type: runs(h?.subtitle).map(s => s.trim()).find(s => ALBUM_TYPES.has(s)) ?? null,
    thumbnail,
    track_count: findRun(h?.second_subtitle, /^\d[\d,.]*\s+(songs?|tracks?)$/i),
    duration_text: findRun(h?.second_subtitle, /(minutes?|hours?|min|hr)/i),
    playlist_id: play?.endpoint?.payload?.playlistId ?? null,
    tracks: (al?.contents ?? []).map(mapEntry).filter(Boolean).map(({ track }) => ({
      ...track,
      album: track.album ?? { name: title, id },
      thumbnail: track.thumbnail ?? thumbnail,
    })),
    shelves: mapShelves(al?.sections),
  };
}

export function artistPageFromArtist(ar, id) {
  const h = ar?.header;
  return {
    id,
    name: textOf(h?.title) ?? '',
    description: textOf(h?.description),
    // The installed header parsers expose no count; subscribed_text is a button label.
    subscribers: null,
    thumbnail: headerThumb(h),
    shelves: mapShelves(ar?.sections),
  };
}

export function itemListFromBrowse(parsed) {
  const nodes = parsed?.contents_memo?.getType(YTNodes.MusicTwoRowItem, YTNodes.MusicResponsiveListItem) ?? [];
  return { items: mapItems(nodes), cursor: null };
}

export function validQuery(q) {
  if (typeof q !== 'string') throw new BridgeError('bad_request', 'invalid query');
  const trimmed = q.trim();
  if (trimmed.length < 1 || trimmed.length > 200) throw new BridgeError('bad_request', 'invalid query');
  return trimmed;
}

function filterForTitle(title) {
  const t = title.toLowerCase();
  if (t === 'songs') return 'songs';
  if (t === 'videos') return 'videos';
  if (t === 'albums') return 'albums';
  if (t === 'artists') return 'artists';
  if (t.includes('playlist')) return 'playlists';
  return null;
}

export function homeFromFeed(feed, putCursor) {
  return { shelves: mapShelves(feed?.sections), cursor: putCursor('shelves', feed) };
}

export function searchPageFromResult(res, query) {
  const shelves = (res?.contents ?? []).map(node => {
    const shelf = mapShelf(node);
    if (!shelf) return null;
    const filter = filterForTitle(shelf.title);
    return { ...shelf, more: filter ? { kind: 'search', filter } : shelf.more };
  }).filter(Boolean);
  const corrected = textOf(res?.did_you_mean?.corrected_query ?? res?.showing_results_for?.corrected_query ?? null);
  return { query, corrected_query: corrected, shelves };
}

export function itemListFromSearch(res, putCursor) {
  return { items: mapItems((res?.contents ?? []).flatMap(s => s?.contents ?? [])), cursor: putCursor('items', res) };
}

export function suggestionsFromSections(sections) {
  const nodes = (sections ?? []).flatMap(s => s?.contents ?? []);
  return {
    queries: nodes.filter(n => n?.suggestion).map(n => textOf(n.suggestion)).filter(Boolean),
    items: mapItems(nodes.filter(n => !n?.suggestion)),
  };
}

export function itemListFromLibrary(lib, putCursor) {
  return { items: mapItems((lib?.contents ?? []).flatMap(c => c?.items ?? c?.contents ?? [])), cursor: putCursor('items', lib) };
}

export function historyFromShelves(shelves) {
  return { shelves: mapShelves(shelves) };
}

export function createBrowseHandlers({ requirePublished, makeLibrary = (res, actions) => new YTMusic.Library(res, actions) }) {
  const withCursor = (session, kind, source) =>
    source?.has_continuation ? session.cursors.put(kind, source) : null;
  const guarded = fn => async params => {
    try {
      return await fn(params ?? {});
    } catch (e) {
      throw classifyError(e);
    }
  };

  const handlers = {
    playlist: guarded(async ({ id }) => {
      const plain = playlistIdOf(id);
      const session = requirePublished();
      const pl = await session.yt.music.getPlaylist(plain);
      return playlistPageFromPlaylist(pl, plain, (kind, source) => withCursor(session, kind, source));
    }),
    album: guarded(async ({ id }) => {
      const albumId = checkId(ALBUM_ID, id);
      const session = requirePublished();
      return albumPageFromAlbum(await session.yt.music.getAlbum(albumId), albumId);
    }),
    artist: guarded(async ({ id }) => {
      const artistId = checkId(ARTIST_ID, id);
      const session = requirePublished();
      return artistPageFromArtist(await session.yt.music.getArtist(artistId), artistId);
    }),
    shelf: guarded(async ({ id, params }) => {
      checkId(SHELF_ID, id);
      if (params !== undefined && (typeof params !== 'string' || !SHELF_PARAMS.test(params))) {
        throw new BridgeError('bad_request', 'invalid params');
      }
      const session = requirePublished();
      return itemListFromBrowse(await session.yt.actions.execute('/browse', { browseId: id, params, client: 'YTMUSIC', parse: true }));
    }),
    home: guarded(async () => {
      const session = requirePublished();
      const feed = await session.yt.music.getHomeFeed();
      return homeFromFeed(feed, (kind, source) => withCursor(session, kind, source));
    }),
    search: guarded(async ({ query, filter }) => {
      const q = validQuery(query);
      if (filter !== undefined && (typeof filter !== 'string' || !Object.hasOwn(FILTERS, filter))) {
        throw new BridgeError('bad_request', 'invalid filter');
      }
      const session = requirePublished();
      if (filter === undefined) {
        return searchPageFromResult(await session.yt.music.search(q), q);
      }
      const res = await session.yt.music.search(q, { type: FILTERS[filter] });
      return itemListFromSearch(res, (kind, source) => withCursor(session, kind, source));
    }),
    'search.suggestions': guarded(async ({ query }) => {
      const q = validQuery(query);
      const session = requirePublished();
      return suggestionsFromSections(await session.yt.music.getSearchSuggestions(q));
    }),
    library: guarded(async ({ section }) => {
      if (typeof section !== 'string' || !Object.hasOwn(LIBRARY, section)) throw new BridgeError('bad_request', 'invalid section');
      const session = requirePublished();
      const res = await session.yt.actions.execute('/browse', { browseId: LIBRARY[section], client: 'YTMUSIC' });
      const lib = makeLibrary(res, session.yt.actions);
      return itemListFromLibrary(lib, (kind, source) => withCursor(session, kind, source));
    }),
    'library.history': guarded(async () => {
      const session = requirePublished();
      const res = await session.yt.actions.execute('/browse', { browseId: 'FEmusic_history', client: 'YTMUSIC', parse: true });
      return historyFromShelves(res?.contents_memo?.getType(YTNodes.MusicShelf) ?? []);
    }),
    like: guarded(async ({ video_id: id }) => {
      if (!validVideoId(id)) throw new BridgeError('bad_request', 'invalid video_id');
      await new YTNodes.NavigationEndpoint({ likeEndpoint: { status: 'LIKE', target: { videoId: id } } })
        .call(requirePublished().yt.actions, { client: 'YTMUSIC' });
      return { ok: true };
    }),
    unlike: guarded(async ({ video_id: id }) => {
      if (!validVideoId(id)) throw new BridgeError('bad_request', 'invalid video_id');
      await new YTNodes.NavigationEndpoint({ likeEndpoint: { status: 'INDIFFERENT', target: { videoId: id } } })
        .call(requirePublished().yt.actions, { client: 'YTMUSIC' });
      return { ok: true };
    }),
    'playlist.create': guarded(async ({ title, video_ids: ids }) => {
      const t = typeof title === 'string' ? title.trim() : '';
      if (t.length < 1 || t.length > 150) throw new BridgeError('bad_request', 'invalid title');
      const videos = videoIds(ids);
      const result = await requirePublished().yt.playlist.create(t, videos);
      return { playlist_id: result.playlist_id };
    }),
    'playlist.add': guarded(async ({ playlist_id: pid, video_ids: ids, allow_duplicates = false }) => {
      const playlistId = playlistIdOf(pid);
      if (typeof allow_duplicates !== 'boolean') throw new BridgeError('bad_request', 'invalid allow_duplicates');
      const actions = videoIds(ids).map(addedVideoId => ({ action: 'ACTION_ADD_VIDEO', addedVideoId,
        ...(allow_duplicates ? { dedupeOption: 'DEDUPE_OPTION_SKIP' } : {}),
      }));
      await requirePublished().yt.actions.execute('/browse/edit_playlist', { playlistId, client: 'YTMUSIC', actions });
      return { ok: true };
    }),
    'playlist.remove': guarded(async ({ playlist_id: pid, entries }) => {
      const playlistId = playlistIdOf(pid);
      if (!Array.isArray(entries) || entries.length < 1 || entries.length > 100
        || !entries.every(e => validVideoId(e?.video_id) && validSetVideoId(e?.set_video_id))) {
        throw new BridgeError('bad_request', 'invalid entries');
      }
      const actions = entries.map(e => ({ action: 'ACTION_REMOVE_VIDEO', setVideoId: e.set_video_id, removedVideoId: e.video_id }));
      await requirePublished().yt.actions.execute('/browse/edit_playlist', { playlistId, client: 'YTMUSIC', actions });
      return { ok: true };
    }),
  };
  return {
    ...handlers,
    'library.playlists': () => handlers.library({ section: 'playlists' }),
    'library.albums': () => handlers.library({ section: 'albums' }),
    'library.artists': () => handlers.library({ section: 'artists' }),
    'library.liked': () => handlers.playlist({ id: 'LM' }),
  };
}
