import { createInterface } from 'node:readline';
let cookies = [], generation;
let latest = 0;
let failNextClear = false;
let accountCalls = 0, accountOutcome;
let holdAccount = false, accountReplies = [];
const out = o => process.stdout.write(JSON.stringify(o) + '\n');
const rotate = (jar, gen) => out({ event: 'cookies.updated', data: { cookies: jar, session_generation: gen } });
const rl = createInterface({ input: process.stdin });
rl.on('line', line => {
  const { id, method, params } = JSON.parse(line);
  const ok = result => out({ id, ok: true, result });
  switch (method) {
    case 'hello': return ok({ protocol: 1, youtubei: 'fake' });
    case 'session.set': {
      const mine = ++latest;
      if (params.cookies.length === 7) {
        // Slow replacement: installs only if nothing newer arrived meanwhile.
        return setTimeout(() => {
          if (mine !== latest) return out({ id, ok: false, error: { kind: 'auth_expired', message: 'session superseded', retryable: false } });
          cookies = params.cookies;
          generation = params.session_generation;
          ok({ signed_in: true, session_generation: generation });
        }, 2000);
      }
      if (params.cookies.length === 6) {
        return out({ id, ok: false, error: { kind: 'network', message: 'fake quiet failure', retryable: true } });
      }
      if (cookies.length) {
        cookies = cookies.map(c => ({ ...c, value: 'fake-old-rotation' }));
        rotate(cookies, generation);
      }
      if (params.cookies.length === 4) {
        out({ id, ok: false, error: { kind: 'network', message: 'fake replacement failure', retryable: true } });
        return rotate(cookies.map(c => ({ ...c, value: 'fake-after-failure' })), generation);
      }
      if (params.cookies.length === 8) {
        out({ event: 'log', data: { level: 'info', message: 'replacement pending' } });
        return setTimeout(() => {
          cookies = params.cookies;
          generation = params.session_generation;
          ok({ signed_in: true, session_generation: generation });
        }, 100);
      }
      cookies = params.cookies;
      generation = params.session_generation;
      // New-session rotations may precede the session.set response too.
      if (cookies.length === 3) {
        cookies = cookies.map(c => ({ ...c, value: 'fake-new-rotation' }));
        rotate(cookies, generation);
      }
      return ok({ signed_in: true, session_generation: generation });
    }
    case 'fail-next-clear': failNextClear = true; return ok(null);
    case 'session.clear':
      if (failNextClear) {
        failNextClear = false;
        return out({ id, ok: false, error: { kind: 'network', message: 'fake clear failure', retryable: true } });
      }
      ++latest;
      cookies = [];
      generation = params.session_generation;
      return ok({ signed_in: false, session_generation: generation });
    case 'account.outcome': accountOutcome = params.outcome; return ok(null);
    case 'account.hold': holdAccount = true; return ok(null);
    case 'account.release':
      holdAccount = false;
      for (const reply of accountReplies.splice(0)) reply();
      return ok(null);
    case 'account.id': {
      accountCalls++;
      if (accountOutcome) return ok({ outcome: accountOutcome, source: 'datasync', count: 2 });
      if (cookies.length === 5) return out({ id, ok: false, error: { kind: 'network', message: 'synthetic offline', retryable: true } });
      const result = { outcome: 'resolved', source: 'datasync', account_id: (cookies.length === 3 ? 'b' : 'a').repeat(22) + '||' };
      if (holdAccount) {
        accountReplies.push(() => ok(result));
        return out({ event: 'log', data: { level: 'info', message: 'identity pending' } });
      }
      return ok(result);
    }
    case 'account.calls': return ok(accountCalls);
    case 'session.current': return ok(cookies);
    case 'rotate': cookies = params.cookies; rotate(cookies, generation); return ok(null);
    case 'crash': return process.exit(3);
    default: return ok(null);
  }
});
rl.on('close', () => process.exit(0));
