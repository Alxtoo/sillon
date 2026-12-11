// Protocol-only fake, with provider work held beyond the RPC timeout. No network or session.
import { startServer, BridgeError } from '../../../../bridge/src/protocol.mjs';
let active = 0, maximum = 0, calls = 0, release;
const server = startServer({ input: process.stdin, output: process.stdout, handlers: {
  hello: () => ({ protocol: 1, youtubei: 'fake' }),
  library: async (_, { emit, signal }) => {
    calls++;
    active++;
    maximum = Math.max(maximum, active);
    try {
      if (calls === 1) throw new BridgeError('network', 'fake completed error', true);
      if (calls === 2) {
        emit('log', { level: 'info', message: 'held' });
        signal.addEventListener('abort', () => emit('log', { level: 'info', message: 'aborted' }), { once: true });
        await new Promise(r => { release = r; });
      }
      return { items: [], cursor: null };
    } finally { active--; }
  },
  playlist: () => { calls++; active++; maximum = Math.max(maximum, active); active--; return { id: 'LM', title: 'Synthetic', editable: false, entries: [], cursor: null }; },
  'fake.state': () => ({ active, maximum, calls }),
  'fake.release': () => { release?.(); return null; },
} });
await server.closed;
