import { USER_AGENT } from './constants.mjs';

export const IDENTITY_PAGE_LIMIT = 2 * 1024 * 1024;

export async function accountIdentity(session, isCurrent) {
  const source = 'datasync';
  try {
    // fetch_function is the session's cookieFetch, without HTTPClient's body-bearing errors.
    // Production uses account index 0 and no delegation; adding either selector must also select this request's account.
    const response = await session.http.fetch_function('https://music.youtube.com/', {
      headers: { 'User-Agent': USER_AGENT },
    });
    if (!isCurrent()) {
      await response.body?.cancel();
      return { outcome: 'session_changed', source };
    }
    if (!response.ok) {
      await response.body?.cancel();
      return { outcome: 'request_failed', source };
    }
    const reader = response.body.getReader();
    const decoder = new TextDecoder();
    let text = '';
    let remaining = IDENTITY_PAGE_LIMIT;
    try {
      while (remaining > 0) {
        const { value, done } = await reader.read();
        if (done) break;
        const part = value.subarray(0, remaining);
        text += decoder.decode(part, { stream: true });
        remaining -= part.byteLength;
      }
      text += decoder.decode();
    } finally {
      await reader.cancel();
      reader.releaseLock();
    }
    if (!isCurrent()) return { outcome: 'session_changed', source };
    const ids = new Set(Array.from(text.matchAll(/"(?:DATASYNC_ID|datasyncId)"\s*:\s*"([A-Za-z0-9_-]{6,64}\|\|(?:[A-Za-z0-9_-]{6,64})?)"/g), m => m[1]));
    if (ids.size > 1) return { outcome: 'ambiguous', count: ids.size, source };
    if (ids.size === 1) return { outcome: 'resolved', account_id: [...ids][0], source };
    return { outcome: 'no_identity', source };
  } catch {
    // Neither upstream exception text nor the fetched page may enter diagnostics/capture.
    return { outcome: isCurrent() ? 'request_failed' : 'session_changed', source };
  }
}
