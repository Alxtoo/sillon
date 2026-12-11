import { createHandlers } from '../src/handlers.mjs';

export const fakeCookies = [{ name: 'SAPISID', value: 'fake-sapisid', domain: '.youtube.com', include_subdomains: true, path: '/', expires: null, secure: true, http_only: false }];

/** Handlers with `yt` published as the session; `yt === null` gives handlers with no session. */
export async function handlersWithSession(yt, extraDeps = {}) {
  if (yt === null) return createHandlers({ ...extraDeps, createSession: async () => ({}), generatePoToken: async () => true });
  const h = createHandlers({ ...extraDeps, createSession: async () => yt, generatePoToken: async () => true });
  await h['session.set']({ cookies: fakeCookies }, { emit: () => {} });
  return h;
}
