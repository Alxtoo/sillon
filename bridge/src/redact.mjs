// Keep in sync with crates/core/src/redact.rs.
const HEADER_RE = /\b(cookie|set-cookie|authorization)(["']?\s*[:=]\s*)[^\r\n]+/gi;
const SAPISIDHASH_RE = /SAPISIDHASH\s+\S+/gi;
const COOKIE_PAIR_RE = /\b((?:__Secure-|__Host-)[0-9A-Za-z_-]+|SAPISID|APISID|HSID|SSID|SID|SIDCC|LOGIN_INFO|VISITOR_INFO1_LIVE|VISITOR_PRIVACY_METADATA|YSC|PREF)=[^;\s,]+/g;
const TOKEN_RE = /\b(po_?token|pot|visitor_?data|account_?id|data_?sync_?id)("?\s*[:=]\s*"?)[^\s",;&}]+/gi;
const URL_RE = /https?:\/\/[^\s"'<>]+/gi;
const SECRET_KEY_RE = /cookie|authorization|sapisid|token|pot|visitor|account_?id|data_?sync_?id/i;
const COOKIE_NAME_RE = /^(?:(?:__Secure-|__Host-)[0-9A-Za-z_-]+|SAPISID|APISID|HSID|SSID|SID|SIDCC|LOGIN_INFO|VISITOR_INFO1_LIVE|VISITOR_PRIVACY_METADATA|YSC|PREF)$/i;

// Copy to plain data before formatting so custom inspectors cannot bypass redaction.
export function sanitize(value, seen = new WeakSet()) {
  if (typeof value === 'string') return redact(value);
  if (value === null || (typeof value !== 'object' && typeof value !== 'function')) return value;
  if (seen.has(value)) return '[Circular]';
  seen.add(value);
  try {
    if (value instanceof Error) return redact(`${value.name}: ${value.message}\n${value.stack ?? ''}`);
    const cookie = typeof value.name === 'string' && COOKIE_NAME_RE.test(value.name);
    const result = Array.isArray(value) ? [] : Object.create(null);
    for (const [key, item] of Object.entries(value)) {
      result[key] = SECRET_KEY_RE.test(key) || (cookie && key === 'value')
        ? '[REDACTED]' : sanitize(item, seen);
    }
    return result;
  } catch {
    return '[unserializable]';
  } finally {
    seen.delete(value);
  }
}

export function redact(text) {
  if (text !== null && (typeof text === 'object' || typeof text === 'function')) {
    try { return JSON.stringify(sanitize(text)); } catch { return '[unserializable]'; }
  }
  return String(text)
    .replace(HEADER_RE, '$1$2[redacted]')
    .replace(SAPISIDHASH_RE, 'SAPISIDHASH [redacted]')
    .replace(COOKIE_PAIR_RE, '$1=[redacted]')
    .replace(TOKEN_RE, '$1$2[redacted]')
    .replace(URL_RE, shortenUrl);
}

function shortenUrl(raw) {
  try {
    const u = new URL(raw);
    const itag = u.searchParams.get('itag');
    // googlevideo paths can carry signed parameters, so only the host survives.
    const base = u.hostname.endsWith('googlevideo.com')
      ? `${u.protocol}//${u.hostname}/…`
      : `${u.protocol}//${u.hostname}${u.pathname}`;
    return itag ? `${base} itag=${itag}` : base;
  } catch {
    return '[url]';
  }
}
