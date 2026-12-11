const isYoutubeDomain = domain => domain === 'youtube.com' || domain.endsWith('.youtube.com');
export function domainMatches(domain, host) {
  return host === domain || host.endsWith('.' + domain);
}
function normalize(c) {
  if (!c || typeof c.name !== 'string' || !/^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/.test(c.name)
    || typeof c.value !== 'string' || /[\x00-\x1f\x7f;]/.test(c.value)
    || typeof c.domain !== 'string' || /[\s\x00-\x1f\x7f]/.test(c.domain)
    || typeof c.path !== 'string' || /[\x00-\x1f\x7f]/.test(c.path)
    || typeof c.include_subdomains !== 'boolean' || typeof c.secure !== 'boolean' || typeof c.http_only !== 'boolean'
    || !(c.expires === null || Number.isSafeInteger(c.expires))) return null;
  const domain = c.domain.replace(/^\.+/, '').toLowerCase();
  if (!isYoutubeDomain(domain)) return null;
  return { name: c.name, value: c.value, domain, include_subdomains: c.include_subdomains,
    path: c.path, expires: c.expires, secure: c.secure, http_only: c.http_only };
}
export class CookieJar {
  constructor(cookies = []) {
    this.map = new Map();
    for (const input of cookies) {
      const c = normalize(input);
      if (c) this.map.set(CookieJar.key(c), c);
    }
  }
  static key(c) { return `${c.name}\u0000${c.domain}\u0000${c.path}`; }
  list() { return [...this.map.values()].map(c => ({ ...c })); }
  header(host, now = Date.now() / 1000, path = '/', secure = true) {
    return this.list().filter(c => (c.include_subdomains ? domainMatches(c.domain, host) : c.domain === host)
      && (c.expires === null || c.expires > now) && (!c.secure || secure)
      && (path === c.path || (path.startsWith(c.path) && (c.path.endsWith('/') || path[c.path.length] === '/'))))
      .sort((a, b) => b.path.length - a.path.length)
      .map(c => `${c.name}=${c.value}`).join('; ');
  }
  isSignedIn(now = Date.now() / 1000) {
    return this.list().some(c => c.name === 'SAPISID' && c.value !== '' && (c.expires === null || c.expires > now));
  }
  applySetCookie(headers, requestHost, now = Date.now() / 1000) {
    let changed = false;
    for (const header of headers) {
      const c = parseSetCookie(header, requestHost, now);
      if (!c) continue;
      const key = CookieJar.key(c);
      if (c.expires !== null && c.expires <= now) {
        if (this.map.delete(key)) changed = true;
      } else {
        const prev = this.map.get(key);
        if (!prev || Object.keys(c).some(k => prev[k] !== c[k])) {
          this.map.set(key, c);
          changed = true;
        }
      }
    }
    return changed;
  }
}
export function parseSetCookie(header, requestHost, now = Date.now() / 1000) {
  if (typeof header !== 'string' || /[\x00-\x1f\x7f]/.test(header)) return null;
  const [pair, ...attrs] = header.split(';');
  const eq = pair.indexOf('=');
  if (eq <= 0) return null;
  const c = { name: pair.slice(0, eq).trim(), value: pair.slice(eq + 1).trim(), domain: requestHost.toLowerCase(),
    include_subdomains: false, path: '/', expires: null, secure: false, http_only: false };
  let maxAge = null;
  for (const attr of attrs) {
    const [k, ...rest] = attr.split('=');
    const key = k.trim().toLowerCase(), v = rest.join('=').trim();
    if (key === 'domain') {
      if (!v) return null;
      c.domain = v.replace(/^\./, '').toLowerCase();
      c.include_subdomains = true;
    } else if (key === 'path' && v.startsWith('/')) c.path = v;
    else if (key === 'expires') {
      const t = Date.parse(v);
      if (!Number.isNaN(t)) c.expires = Math.floor(t / 1000);
    } else if (key === 'max-age' && /^-?\d+$/.test(v) && Number.isSafeInteger(Number(v))) maxAge = Number(v);
    else if (key === 'secure') c.secure = true;
    else if (key === 'httponly') c.http_only = true;
  }
  if (maxAge !== null) c.expires = maxAge <= 0 ? 0 : Math.floor(now + maxAge);
  if (!domainMatches(c.domain, requestHost.toLowerCase())) return null;
  return normalize(c);
}
