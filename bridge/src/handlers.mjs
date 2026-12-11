import { createCaptureHandler } from './capture.mjs';
import { accountIdentity } from './account-id.mjs';
import { YTNodes } from 'youtubei.js';
import { likeStatusOf } from './like-status.mjs';
import { createBrowseHandlers } from './browse.mjs';
import { tracksFromPanel } from './tracks.mjs';
import { pickAudioFormat, expiresAt, codecOf } from './formats.mjs';
import { playabilityError, classifyError } from './errors.mjs';
import { USER_AGENT } from './constants.mjs';
import pkg from '../package.json' with { type: 'json' };
import { BridgeError, PROTOCOL_VERSION } from './protocol.mjs';
import { CookieJar } from './cookies.mjs';
import { CursorStore, nextPage } from './cursors.mjs';

export function createHandlers(deps = {}) {
  let state = { jar: null, yt: null, generation: 0, sessionGeneration: undefined };
  let generation = 0;
  let nextGeneration = 0;
  const requireSession = () => {
    if (!state.yt) throw new BridgeError('auth_expired', 'no session');
    return state.yt;
  };
  const requirePublished = () => {
    requireSession();
    return state;
  };

  const MAX_INFOS = 16;
  const fetchInfo = (session, id) => {
    let pending = session.pending.get(id);
    if (!pending) {
      // In-flight work is separate from the bounded cache so eviction cannot duplicate it.
      pending = Promise.resolve().then(() => session.yt.music.getInfo(id)).then(info => {
        session.infos.delete(id);
        session.infos.set(id, info);
        if (session.infos.size > MAX_INFOS) session.infos.delete(session.infos.keys().next().value);
        return info;
      }).finally(() => session.pending.delete(id));
      session.pending.set(id, pending);
    }
    return pending;
  };

  const acquireInfo = (session, id) => session.infos.has(id)
    ? Promise.resolve(session.infos.get(id)) : fetchInfo(session, id);

  const loadDefaults = async () => ({
    createSession: deps.createSession ?? (await import('./session.mjs')).createSession,
    generatePoToken: deps.generatePoToken ?? (await import('./po-token.mjs')).generatePoToken,
  });
  const tryPoToken = async (yt, generatePoToken) => {
    try { return await generatePoToken(yt); }
    catch {
      // Playback can work without a PO token; never log arbitrary BotGuard error payloads.
      console.warn('PO token generation failed');
      return false;
    }
  };
  const build = async (jar, emit, candidateGeneration, sessionGeneration) => {
    const { createSession, generatePoToken } = await loadDefaults();
    if (candidateGeneration !== generation) return null;
    const pendingCookies = [];
    const publish = cookies => emit('cookies.updated', { cookies, ...(sessionGeneration === undefined ? {} : { session_generation: sessionGeneration }) });
    const yt = await createSession(jar, { onCookiesChanged: cookies => {
      if (candidateGeneration === state.generation) publish(cookies);
      else if (candidateGeneration === generation) pendingCookies.push(cookies);
    } });
    // Only a successful replacement publishes its jar and buffered cookie events.
    if (candidateGeneration !== generation) return null;
    // Refresh keeps established plays, but never carries unused or in-flight acquisitions.
    const active = candidateGeneration === state.generation ? new Map(state.active) : new Map();
    const cursors = candidateGeneration === state.generation ? state.cursors : new CursorStore();
    state = { jar, yt, generation: candidateGeneration, sessionGeneration,
      infos: new Map(), pending: new Map(), active, played: new WeakSet(), cursors };
    for (const cookies of pendingCookies) publish(cookies);
    return { yt, generatePoToken };
  };
  return {
    ...createBrowseHandlers({ requireSession, requirePublished, makeLibrary: deps.makeLibrary }),
    ...(deps.fixtureCapture === true ? { 'fixture.capture': createCaptureHandler({ requireSession }) } : {}),
    __debugState: () => state,
    more: async ({ cursor } = {}) => {
      if (typeof cursor !== 'string' || !/^[0-9a-f]{16}$/.test(cursor)) throw new BridgeError('bad_request', 'invalid cursor');
      const session = requirePublished();
      const entry = session.cursors.take(cursor);
      if (!entry) throw new BridgeError('cursor_expired', 'cursor expired');
      try {
        return await nextPage(entry.kind, entry.source, session.cursors);
      } catch (e) {
        throw classifyError(e);
      }
    },
    'stream.resolve': async ({ video_id: videoId } = {}) => {
      if (!/^[A-Za-z0-9_-]{11}$/.test(videoId ?? '')) throw new BridgeError('bad_request', 'invalid video_id');
      const yt = requireSession();
      const session = state;
      try {
        const info = await fetchInfo(session, videoId);
        const status = info.playability_status?.status;
        if (status && status !== 'OK') throw playabilityError(status, info.playability_status?.reason);
        const sd = info.streaming_data;
        const format = pickAudioFormat([...(sd?.adaptive_formats ?? []), ...(sd?.formats ?? [])]);
        if (!format) throw new BridgeError('upstream', 'no audio formats in player response (SABR-only?)', true);
        const url = await format.decipher(yt.session.player);
        if (new URL(url).searchParams.get('sabr') === '1') throw new BridgeError('upstream', 'SABR-only stream', true);
        return {
          url,
          itag: format.itag,
          mime: format.mime_type,
          codec: codecOf(format.mime_type),
          bitrate: format.average_bitrate ?? format.bitrate ?? null,
          expires_at: expiresAt(url),
          loudness_db: format.loudness_db ?? info.player_config?.audio_config?.loudness_db ?? null,
          duration_s: info.basic_info?.duration ?? null,
          headers: { 'User-Agent': USER_AGENT, Referer: 'https://music.youtube.com/' },
        };
      } catch (e) {
        throw classifyError(e);
      }
    },
    'account.id': async () => {
      const session = requirePublished();
      return accountIdentity(session.yt.session, () => session === state);
    },
    'history.report': async ({ video_id: videoId, kind, position_s: position } = {}) => {
      if (!/^[A-Za-z0-9_-]{11}$/.test(videoId ?? '')) throw new BridgeError('bad_request', 'invalid video_id');
      if (kind !== 'playback' && kind !== 'watchtime') throw new BridgeError('bad_request', 'invalid kind');
      if (kind === 'watchtime' && !(Number.isFinite(position) && position >= 0)) {
        throw new BridgeError('bad_request', 'invalid position_s');
      }
      requireSession();
      const session = state;
      try {
        if (kind === 'playback') {
          let info = await acquireInfo(session, videoId);
          // Concurrent playback reports must claim distinct CPNs too.
          while (session.played.has(info)) info = await acquireInfo(session, videoId);
          session.played.add(info);
          session.infos.delete(videoId);
          session.active.set(videoId, info);
          await info.addToWatchHistory();
        } else {
          const info = session.active.get(videoId) ?? await acquireInfo(session, videoId);
          await info.updateWatchTime(position);
          if (session.active.get(videoId) === info) session.active.delete(videoId);
          if (state.generation === session.generation && state.active.get(videoId) === info) {
            state.active.delete(videoId);
          }
        }
        return { reported: true };
      } catch (e) {
        throw classifyError(e);
      }
    },
    'track.like_status': async ({ video_id: videoId } = {}) => {
      if (typeof videoId !== 'string' || !/^[A-Za-z0-9_-]{11}$/.test(videoId)) throw new BridgeError('bad_request', 'invalid video_id');
      const yt = requireSession();
      try {
        // Like mutations can make the playback TrackInfo cache stale.
        const res = await yt.actions.execute('/next', {
          videoId, racyCheckOk: false, contentCheckOk: false, client: 'YTMUSIC', parse: true,
        });
        return { status: likeStatusOf({ player_overlays: res.player_overlays?.item().as(YTNodes.PlayerOverlay) }) };
      } catch (e) {
        throw classifyError(e);
      }
    },
    next: async ({ video_id: videoId } = {}) => {
      if (!/^[A-Za-z0-9_-]{11}$/.test(videoId ?? '')) throw new BridgeError('bad_request', 'invalid video_id');
      const yt = requireSession();
      try {
        return tracksFromPanel(await yt.music.getUpNext(videoId, true));
      } catch (e) {
        throw classifyError(e);
      }
    },
    hello: async () => ({ protocol: PROTOCOL_VERSION, youtubei: pkg.dependencies['youtubei.js'] }),
    'session.set': async ({ cookies, session_generation: sessionGeneration }, { emit }) => {
      try {
        if (!Array.isArray(cookies)) throw new BridgeError('bad_request', 'cookies must be an array');
        const jar = new CookieJar(cookies);
        if (!jar.isSignedIn()) throw new BridgeError('auth_expired', 'no signed-in YouTube cookies');
        const candidateGeneration = generation = ++nextGeneration;
        let built;
        try {
          built = await build(jar, emit, candidateGeneration, sessionGeneration);
        } catch (error) {
          // Restore the retained session without reviving any superseded attempt.
          if (generation === candidateGeneration) generation = state.generation;
          throw error;
        }
        if (!built) throw new BridgeError('auth_expired', 'session superseded');
        const { yt, generatePoToken } = built;
        void tryPoToken(yt, generatePoToken);
        return { signed_in: true, ...(sessionGeneration === undefined ? {} : { session_generation: sessionGeneration }) };
      } catch (e) { throw classifyError(e); }
    },
    'session.clear': async ({ session_generation: sessionGeneration } = {}) => {
      try {
        if (sessionGeneration !== undefined && !(Number.isSafeInteger(sessionGeneration) && sessionGeneration >= 0)) {
          throw new BridgeError('bad_request', 'invalid session_generation');
        }
        // A newer generation makes any in-flight build return "superseded" without publishing.
        generation = ++nextGeneration;
        state = { jar: null, yt: null, generation, sessionGeneration };
        return { signed_in: false, ...(sessionGeneration === undefined ? {} : { session_generation: sessionGeneration }) };
      } catch (e) { throw classifyError(e); }
    },
    'session.refresh': async (_params, { emit }) => {
      try {
        if (!state.jar) throw new BridgeError('auth_expired', 'no session');
        const built = await build(state.jar, emit, state.generation, state.sessionGeneration);
        if (!built) return { po_token: false };
        const { yt, generatePoToken } = built;
        return { po_token: await tryPoToken(yt, generatePoToken) };
      } catch (e) { throw classifyError(e); }
    },
  };
}
