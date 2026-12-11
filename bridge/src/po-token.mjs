import { BG } from 'bgutils-js';
import { Window } from 'happy-dom';

// Ported from pear-desktop (MIT): src/plugins/downloader/main/index.ts
const REQUEST_KEY = 'O43z0dpjhgX20SCx4KAo';
const flights = new WeakMap();
let queue = Promise.resolve();

async function generate(yt, fetchImpl) {
  const window = new Window({ width: 1280, height: 720, console });
  const saved = Object.fromEntries(['window', 'document'].map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
  try {
    Object.assign(globalThis, { window, document: window.document });
    const bgConfig = { fetch: fetchImpl, globalObj: globalThis, identifier: yt.session.context.client.visitorData, requestKey: REQUEST_KEY };
    const challenge = await BG.Challenge.create(bgConfig);
    const js = challenge?.interpreterJavascript?.privateDoNotAccessOrElseSafeScriptWrappedValue;
    if (!js) throw new Error('BotGuard challenge returned no interpreter');
    new Function(js)();
    const result = await BG.PoToken.generate({ program: challenge.program, globalName: challenge.globalName, bgConfig });
    yt.session.po_token = result.poToken;
    if (yt.session.player) yt.session.player.po_token = result.poToken;
    return true;
  } finally {
    for (const key of ['window', 'document']) {
      if (saved[key]) Object.defineProperty(globalThis, key, saved[key]);
      else delete globalThis[key];
    }
    await window.happyDOM.close();
  }
}

/** Share work per session and serialize different visitors because BotGuard uses globals. */
export function generatePoToken(yt, { fetchImpl = fetch, timeoutMs = 20000 } = {}) {
  let work = flights.get(yt);
  if (!work) {
    work = queue.then(() => generate(yt, fetchImpl));
    flights.set(yt, work);
    queue = work.catch(() => {}).finally(() => flights.delete(yt));
  }
  let timer;
  const timeout = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error('BotGuard timed out')), timeoutMs);
  });
  // A caller timing out must not release globals still used by the underlying work.
  return Promise.race([work, timeout]).finally(() => clearTimeout(timer));
}
