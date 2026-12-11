import vm from 'node:vm';
import { requestContext } from './protocol.mjs';
import { Innertube, Log, Platform, UniversalCache, Utils } from 'youtubei.js';
import { USER_AGENT } from './constants.mjs';
export { USER_AGENT } from './constants.mjs';

Log.setLevel(Log.Level.NONE);
// Ported from pear-desktop (MIT): src/plugins/downloader/main/index.ts
// node:vm is not a security boundary; player scripts have the same trust as pear-desktop/yt-dlp.
Platform.shim.eval = async (data) => vm.runInNewContext(
  `(function(){${data.output}\n})()`,
  {}, { timeout: 15000 });

const isYoutubeHost = host => host === 'youtube.com' || host.endsWith('.youtube.com');
export function cookieFetch(jar, { baseFetch = fetch, onCookiesChanged = () => {}, timeoutMs = 15000 } = {}) {
  return async (input, init) => {
    const request = new Request(input, init);
    const url = new URL(request.url);
    const headers = new Headers(request.headers);
    headers.delete('cookie');
    const sidAuth = /^SAPISIDHASH\s/i.test(headers.get('authorization') ?? '');
    if (isYoutubeHost(url.hostname) && url.protocol === 'https:') {
      const cookie = jar.header(url.hostname, Date.now() / 1000, url.pathname);
      if (cookie) headers.set('cookie', cookie);
      if (sidAuth) {
        const sid = cookie.split('; ').find(pair => pair.startsWith('SAPISID='))?.slice('SAPISID='.length);
        if (sid) headers.set('authorization', await Utils.generateSidAuth(sid));
        else headers.delete('authorization');
      }
    } else if (sidAuth) headers.delete('authorization');
    const signal = AbortSignal.any([request.signal, AbortSignal.timeout(timeoutMs),
      ...[requestContext.getStore()].filter(Boolean)]);
    signal.throwIfAborted();
    // shortcut: redirects fail closed; add jar-aware redirect handling if an endpoint requires it.
    const response = await baseFetch(new Request(request, { headers, signal, redirect: 'error' }));
    const setCookies = response.headers.getSetCookie?.() ?? [];
    if (url.protocol === 'https:' && setCookies.length && jar.applySetCookie(setCookies, url.hostname)) onCookiesChanged(jar.list());
    return response;
  };
}
export async function createSession(jar, { onCookiesChanged, baseFetch = fetch } = {}) {
  return Innertube.create({ cache: new UniversalCache(false), cookie: jar.header('music.youtube.com'),
    generate_session_locally: true, retrieve_player: true, user_agent: USER_AGENT,
    fetch: cookieFetch(jar, { baseFetch, onCookiesChanged }) });
}
