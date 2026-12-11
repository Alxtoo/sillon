import { toTrack } from './tracks.mjs';
import { textOf, largestThumbnail } from './text.mjs';
export { textOf, largestThumbnail } from './text.mjs';

const VIDEO_ID = /^[A-Za-z0-9_-]{11}$/;
const ALBUM_TYPES = new Set(['Album', 'Single', 'EP']);
const CATEGORIES = new Set(['Playlist', 'Album', 'Single', 'EP', 'Song', 'Video', 'Mix']);
const stripVl = id => id.startsWith('VL') ? id.slice(2) : id;
const array = value => Array.isArray(value) ? value : [];
const artistsOf = node => {
  const artists = array(node.artists).length ? node.artists : array(node.authors).length ? node.authors : node.author?.name ? [node.author] : [];
  return artists.filter(a => a?.name);
};

export function playlistIdFromEndpoint(endpoint) {
  const id = endpoint?.payload?.browseId;
  return typeof id === 'string' && id.startsWith('VL') ? id.slice(2) || null : null;
}

function playlistAuthor(node) {
  const explicit = textOf(node.author?.name ?? node.authors?.[0]?.name);
  if (explicit) return explicit;
  const count = textOf(node.item_count);
  for (const run of array(node.subtitle?.runs)) {
    const value = textOf(run.text);
    if (value && value !== count && !/^[•·|]+$/.test(value) && !CATEGORIES.has(value) && !/^[\d,.]+(?:\s*[KM])?\s+(?:songs?|videos?|tracks?|episodes?|views?|subscribers?)$/i.test(value)) return value;
  }
  return null;
}

export function mapItem(node) {
  if (!node || typeof node !== 'object') return null;
  try {
    switch (node.item_type) {
      case 'song':
      case 'video':
      case 'non_music_track': {
        const id = node.id ?? node.video_id;
        if (typeof id !== 'string' || !VIDEO_ID.test(id)) return null;
        return { kind: node.item_type === 'song' ? 'song' : 'video', ...toTrack({
          video_id: id, title: textOf(node.title) ?? '', artists: artistsOf(node),
          author: typeof node.author === 'string' ? node.author : null,
          album: node.album, duration: node.duration, thumbnail: node.thumbnail,
        }) };
      }
      case 'album': {
        if (typeof node.id !== 'string' || !node.id) return null;
        const runs = [...array(node.subtitle?.runs), ...array(node.flex_columns).flatMap(column => array(column?.title?.runs))];
        const type = runs.map(run => textOf(run?.text)).find(value => ALBUM_TYPES.has(value)) ?? null;
        return { kind: 'album', id: node.id, title: textOf(node.title) ?? '',
          artists: artistsOf(node).map(a => ({ name: a.name, id: a.channel_id ?? null })),
          year: textOf(node.year), album_type: type, thumbnail: largestThumbnail(node.thumbnail) };
      }
      case 'playlist': {
        if (typeof node.id !== 'string' || !stripVl(node.id)) return null;
        return { kind: 'playlist', id: stripVl(node.id), title: textOf(node.title) ?? '',
          author: playlistAuthor(node), item_count: textOf(node.item_count), thumbnail: largestThumbnail(node.thumbnail) };
      }
      case 'artist':
      case 'library_artist': {
        const endpointId = node.endpoint?.payload?.browseId;
        const id = node.id || (typeof endpointId === 'string' && /^(?:MPLA)?UC[A-Za-z0-9_-]{22}$/.test(endpointId) ? endpointId : null);
        if (typeof id !== 'string' || !id) return null;
        return { kind: 'artist', id: id.replace(/^MPLA(?=UC[A-Za-z0-9_-]{22}$)/, ''), name: textOf(node.title ?? node.name) ?? '',
          subscribers: textOf(node.subscribers), thumbnail: largestThumbnail(node.thumbnail) };
      }
      default: return null;
    }
  } catch {
    return null; // One odd upstream node must not break the page.
  }
}

export function mapItems(nodes) {
  const seen = new Set();
  const items = [];
  for (const node of array(nodes)) {
    const item = mapItem(node);
    if (!item) continue;
    const key = `${item.kind}:${item.video_id ?? item.id}`;
    if (seen.has(key)) continue;
    seen.add(key);
    items.push(item);
  }
  return items;
}

function shelfMore(node) {
  const endpoint = node.bottom_button?.endpoint ?? node.endpoint ?? node.header?.more_content?.endpoint;
  const id = playlistIdFromEndpoint(endpoint);
  if (id) return { kind: 'playlist', id };
  const payload = endpoint?.payload;
  return typeof payload?.browseId === 'string' && payload.browseId
    ? { kind: 'browse', id: payload.browseId, params: typeof payload.params === 'string' ? payload.params : null }
    : null;
}

const runBrowseId = r => {
  const id = r.endpoint?.payload?.browseId;
  return typeof id === 'string' ? id : '';
};

function cardPrimary(node) {
  const endpoint = [node.on_tap, node.endpoint, node.title?.endpoint, ...array(node.title?.runs).map(r => r.endpoint)]
    .find(e => e?.payload?.browseId || e?.payload?.videoId);
  const payload = endpoint?.payload;
  const pageType = payload?.browseEndpointContextSupportedConfigs?.browseEndpointContextMusicConfig?.pageType;
  const videoType = payload?.watchEndpointMusicSupportedConfigs?.watchEndpointMusicConfig?.musicVideoType;
  const item_type = payload?.videoId
    ? ({ MUSIC_VIDEO_TYPE_ATV: 'song', MUSIC_VIDEO_TYPE_OMV: 'video', MUSIC_VIDEO_TYPE_UGC: 'video' })[videoType]
    : ({ MUSIC_PAGE_TYPE_ARTIST: 'artist', MUSIC_PAGE_TYPE_ALBUM: 'album', MUSIC_PAGE_TYPE_PLAYLIST: 'playlist' })[pageType];
  const id = payload.videoId ?? payload.browseId;
  if (!item_type || typeof id !== 'string') return null; // Non-string ids mean no primary.
  const runs = array(node.subtitle?.runs);
  const find = re => runs.map(r => textOf(r.text)).find(t => t && re.test(t)) ?? null;
  const album = runs.find(r => runBrowseId(r).startsWith('MPRE'));
  const duration = find(/^\d+(?::[0-5]\d)+$/);
  return mapItem({ ...node, endpoint, item_type, id,
    artists: runs.filter(r => runBrowseId(r).startsWith('UC'))
      .map(r => ({ name: r.text, channel_id: runBrowseId(r) })),
    album: album ? { name: album.text, id: runBrowseId(album) } : null,
    duration: duration ? { seconds: duration.split(':').reduce((seconds, part) => seconds * 60 + Number(part), 0) } : null,
    year: find(/^[12]\d{3}$/),
    subscribers: find(/^[\d.,]+\s*[KMB]?\s+subscribers?$/i),
    item_count: find(/^[\d.,]+\+?\s+(songs?|tracks?|videos?)$/i),
  });
}

export function mapShelf(node) {
  if (!node || typeof node !== 'object') return null;
  const title = textOf(node.header?.title ?? node.title) ?? '';
  const items = mapItems(node.contents ?? node.items);
  if (node.type === 'MusicCardShelf') {
    const primary = cardPrimary(node);
    if (primary) items.unshift(primary);
  }
  return title || items.length ? { title, items, more: shelfMore(node) } : null;
}

export function mapShelves(nodes) {
  return array(nodes).map(mapShelf).filter(Boolean);
}

export function setVideoIdOf(node) {
  for (const value of [node?.playlist_set_video_id, node?.set_video_id]) {
    if (typeof value === 'string') return value;
  }
  const pending = [...array(node?.menu?.items)];
  const seen = new Set();
  while (pending.length) {
    const value = pending.pop();
    if (!value || typeof value !== 'object' || seen.has(value)) continue;
    seen.add(value);
    for (const action of array(value.payload?.actions)) {
      if (action?.action === 'ACTION_REMOVE_VIDEO' && typeof action.setVideoId === 'string') return action.setVideoId;
    }
    // Parsed submenus can be nested in endpoint dialogs or popup actions.
    pending.push(...Object.values(value).filter(child => child && typeof child === 'object'));
  }
  return null;
}

export function mapEntry(node) {
  const item = mapItem(node);
  if (!item || !['song', 'video'].includes(item.kind)) return null;
  const { kind: _kind, ...track } = item;
  return { track, set_video_id: setVideoIdOf(node) };
}
