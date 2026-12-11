// Structure-preserving sanitizer for recorded InnerTube responses (spec §9.2).
const DROP = new Set(['responseContext', 'trackingParams', 'clickTrackingParams', 'serviceTrackingParams',
  'visitorData', 'loggingContext', 'adSignalsInfo', 'frameworkUpdates', 'loggingDirectives']);
// Only parser-consumed literals or the four approved music namespaces survive.
export const ENUM_VALUES = new Map([
  ['pageType', /^MUSIC_PAGE_TYPE_[A-Z_]+$/],
  ['webPageType', /^(MUSIC_PAGE_TYPE|WEB_PAGE_TYPE)_[A-Z_]+$/],
  ['musicVideoType', /^MUSIC_VIDEO_TYPE_[A-Z_]+$/],
  ['displayPriority', /^MUSIC_RESPONSIVE_LIST_ITEM_COLUMN_DISPLAY_PRIORITY_[A-Z_]+$/],
  ['iconType', new Set(['LIKE', 'WATCH_LATER', 'WATCH_HISTORY', 'CONTENT_CUT', 'MODERATOR'])],
  ['style', new Set(['BADGE_STYLE_TYPE_LIVE_NOW', 'BADGE_STYLE_TYPE_VERIFIED', 'BADGE_STYLE_TYPE_VERIFIED_ARTIST', 'LIVE', 'UPCOMING', 'PREMIERE', 'PLAYLIST_VIDEO_RENDERER_STYLE_RECOMMENDED_VIDEO'])],
  ['size', new Set()],
  ['type', new Set()],
  ['action', new Set(['ACTION_REMOVE_VIDEO', 'ACTION_ADD_VIDEO'])],
  ['likeStatus', new Set(['LIKE', 'DISLIKE'])],
  ['status', new Set(['LIKE', 'DISLIKE', 'INDIFFERENT', 'FILTER_STATUS_DISABLED', 'FILTER_STATUS_SELECTED'])],
  ['strikethrough', new Set(['LINE_STYLE_SINGLE'])],
  ['weightLabel', new Set(['FONT_WEIGHT_MEDIUM', 'FONT_WEIGHT_BOLD'])],
]);
const TOKEN_KEYS = new Set(['continuation', 'token', 'ctoken', 'params', 'playerParams', 'clickTrackingParams']);
const TEXT_KEYS = new Set(['text', 'simpleText', 'title', 'label', 'content', 'accessibilityLabel', 'tooltip',
  'placeholder', 'accountName', 'channelHandle', 'handle', 'email', 'description', 'subtitle']);
const WORDS = new Set(['Song', 'Songs', 'Video', 'Videos', 'Album', 'Albums', 'Single', 'Singles', 'EP', 'Singles & EPs',
  'Playlist', 'Playlists', 'Artist', 'Artists', 'Episode', 'Episodes', 'Podcast', 'Podcasts', 'Profile', 'Station',
  'Community playlists', 'Featured playlists', 'Top result', 'Today', 'Yesterday', 'This week', 'Last week',
  'Last month', 'Explicit', 'E', 'Shuffle', 'Play', 'Radio', 'Start radio', 'Liked music', 'More', 'Show all']);
const KEEP_PATTERNS = [
  /^\s*$/,
  /^\s*[•·|,&/\-–—:]\s*$/,
  /^\d+(?::[0-5]\d)+$/,
  /^[12]\d{3}$/,
  /^[\d.,]+\s*[KMB]?(\s+(songs?|tracks?|videos?|views?|plays?|subscribers?|monthly audience|minutes?|hours?|min|hr|sec|episodes?))?$/i,
  /^\d+\+?\s+(hours?|minutes?)(,?\s+\d+\s+(minutes?|seconds?))?$/i,
];
const STATIC_PAGES = new Set(['FEmusic_home', 'FEmusic_liked_playlists', 'FEmusic_liked_albums',
  'FEmusic_library_corpus_track_artists', 'FEmusic_liked_videos', 'FEmusic_history',
  'FEmusic_library_landing', 'FEmusic_explore', 'FEmusic_moods_and_genres',
  'FEmusic_new_releases', 'FEmusic_charts']);
const ID_ALPHABET = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789';

export function sanitize(input, { onUnknownEnum } = {}) {
  const unknownEnums = new Set();
  const issuedIds = new Set();
  let idSeed = 1;
  const ids = new Map();
  const texts = new Map();
  const placeholders = new Map();
  const tokens = new Map();

  const fakeChars = (seed, len) => {
    let out = '';
    let x = seed * 2654435761 >>> 0;
    for (let i = 0; i < len; i++) {
      x = (x * 1103515245 + 12345) >>> 0;
      out += ID_ALPHABET[x % ID_ALPHABET.length];
    }
    return out;
  };
  const fakeId = original => {
    if (!ids.has(original)) {
      const prefixes = ['VLOLAK5uy_', 'RDCLAK5uy_', 'OLAK5uy_', 'RDAMVM', 'MPREb_', 'MPLAUC', 'VLPL', 'VLRD', 'MPRE', 'MPLA', 'MPSP', 'MPED', 'VL', 'PL', 'RD', 'UC', 'LM'];
      const prefix = prefixes.find(p => original.startsWith(p) && original.length > p.length) ?? '';
      let candidate;
      let attempts = 0;
      do {
        if (attempts++ === 1024) throw new Error('fake id space exhausted');
        candidate = prefix + fakeChars(idSeed++, Math.max(1, original.length - prefix.length));
      } while (candidate === original || issuedIds.has(candidate));
      issuedIds.add(candidate);
      ids.set(original, candidate);
    }
    return ids.get(original);
  };
  const textPlaceholder = original => {
    if (!texts.has(original)) texts.set(original, `Text ${texts.size + 1}`);
    return texts.get(original);
  };
  const fakeText = original => WORDS.has(original.trim()) || KEEP_PATTERNS.some(re => re.test(original))
    ? original : textPlaceholder(original);
  const fakeUrl = original => {
    const size = /=w(\d+)-h(\d+)/.exec(original);
    if (/googleusercontent\.com|ggpht\.com|ytimg\.com/.test(original)) {
      return size ? `https://lh3.googleusercontent.com/fake=w${size[1]}-h${size[2]}` : 'https://lh3.googleusercontent.com/fake';
    }
    return 'https://example.invalid/fake';
  };
  const isIdKey = key => /(^|[a-z])(videoId|playlistId|browseId|channelId|setVideoId|playlistSetVideoId|externalChannelId|targetId)$/i.test(key)
    || key === 'id';

  const walk = (value, key, identity = false) => {
    identity ||= /account_?id|data_?sync_?id|account_?name|channel_?handle|^handle$|email|display_?name|owner_?name/i.test(key);
    if (Array.isArray(value)) return value.map(v => walk(v, key, identity));
    if (value && typeof value === 'object') {
      const out = {};
      for (const [k, v] of Object.entries(value)) {
        if (DROP.has(k)) continue;
        Object.defineProperty(out, k, { value: walk(v, k, identity), enumerable: true, writable: true, configurable: true });
      }
      return out;
    }
    if (identity && (typeof value === 'string' || typeof value === 'number')) return textPlaceholder(String(value));
    if (typeof value !== 'string') return value;
    if (/cookie|auth|token|sapisid|secret|password|credential|session/i.test(key) || TOKEN_KEYS.has(key)) {
      if (!tokens.has(value)) tokens.set(value, `fake-token-${tokens.size + 1}`);
      return tokens.get(value);
    }
    if (/^https?:\/\//.test(value)) return fakeUrl(value);
    if (value.includes('@')) return fakeText(value);
    if (isIdKey(key)) {
      if (key === 'browseId' && STATIC_PAGES.has(value)) return value;
      return fakeId(value);
    }
    if (TEXT_KEYS.has(key)) return fakeText(value);
    if (key === 'apiUrl' && /^\/youtubei\/v1\/[a-z_/]+$/.test(value)) return value;
    if (value.startsWith('/')) return '/fake';
    if (key.toLowerCase().includes('query')) return textPlaceholder(value);
    if (ENUM_VALUES.has(key) && /^[A-Z][A-Z0-9_]*$/.test(value)) {
      const allowed = ENUM_VALUES.get(key);
      if (allowed instanceof Set ? allowed.has(value) : allowed.test(value)) return value;
      const pair = JSON.stringify([key, value]);
      if (!unknownEnums.has(pair)) {
        unknownEnums.add(pair);
        onUnknownEnum?.(key, value);
      }
      return 'UNKNOWN_ENUM';
    }
    if (!placeholders.has(value)) placeholders.set(value, `x-${placeholders.size + 1}`);
    return placeholders.get(value);
  };
  return walk(input, '');
}
