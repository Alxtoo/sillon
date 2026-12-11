import { Console } from 'node:console';
import { Writable } from 'node:stream';
import { redact, sanitize } from './redact.mjs';

/** Routes every console method to redacted stderr; restores the original console. */
export function captureConsole(stderr = process.stderr) {
  const saved = globalThis.console;
  const sink = new Writable({
    write(chunk, encoding, done) {
      stderr.write(redact(chunk.toString()), done);
    },
  });
  const captured = new Console({ stdout: sink, stderr: sink });
  for (const key of Object.keys(captured)) {
    if (typeof captured[key] !== 'function') continue;
    const method = captured[key].bind(captured);
    // Keep format placeholders intact until Console has interpolated their values.
    captured[key] = (...args) => method(...args.map((arg) =>
      arg !== null && (typeof arg === 'object' || typeof arg === 'function') ? sanitize(arg) : arg));
  }
  globalThis.console = captured;
  return () => { globalThis.console = saved; };
}
