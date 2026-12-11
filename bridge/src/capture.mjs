import { BridgeError } from './protocol.mjs';
import { classifyError } from './errors.mjs';
import { sanitize } from './sanitize.mjs';
import { LIBRARY, FILTERS, validQuery, playlistIdOf, checkId, ALBUM_ID, ARTIST_ID, VIDEO_ID } from './browse.mjs';

const REQUESTS = {
  home: () => ['/browse', { browseId: 'FEmusic_home' }],
  search: p => ['/search', { query: validQuery(p.query) }],
  suggestions: p => ['/music/get_search_suggestions', { input: validQuery(p.query) }],
  playlist: p => ['/browse', { browseId: `VL${playlistIdOf(p.id)}` }],
  album: p => ['/browse', { browseId: checkId(ALBUM_ID, p.id) }],
  artist: p => ['/browse', { browseId: checkId(ARTIST_ID, p.id) }],
  library: p => {
    if (typeof p.section !== 'string' || !Object.hasOwn(LIBRARY, p.section)) {
      throw new BridgeError('bad_request', 'invalid section');
    }
    return ['/browse', { browseId: LIBRARY[p.section] }];
  },
  history: () => ['/browse', { browseId: 'FEmusic_history' }],
  // getUpNext's WatchNextEndpoint includes these two flags, even when false.
  next: p => ['/next', { videoId: checkId(VIDEO_ID, p.video_id), racyCheckOk: false, contentCheckOk: false }],
};

/** Registered only in explicit developer fixture-capture mode. */
export function createCaptureHandler({ requireSession }) {
  return async (params = {}) => {
    if (!params || typeof params.name !== 'string' || !Object.hasOwn(REQUESTS, params.name)) {
      throw new BridgeError('bad_request', 'invalid capture name');
    }
    try {
      const [path, args] = REQUESTS[params.name](params);
      const response = await requireSession().actions.execute(path, { ...args, client: 'YTMUSIC' });
      const unknown_enums = [];
      const raw = sanitize(response?.data ?? {}, {
        onUnknownEnum: (key, value) => unknown_enums.push({ key, value }),
      });
      return { raw, unknown_enums };
    } catch (e) {
      const error = classifyError(e);
      throw new BridgeError(error.kind, 'fixture capture failed', error.retryable);
    }
  };
}
