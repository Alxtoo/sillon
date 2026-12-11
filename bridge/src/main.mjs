import { captureConsole } from './console.mjs';

// Must run before any library loads: stdout is reserved for the protocol.
captureConsole();
const { startServer } = await import('./protocol.mjs');
const { createHandlers } = await import('./handlers.mjs');

const server = startServer({ input: process.stdin, output: process.stdout, handlers: createHandlers({ fixtureCapture: process.argv.includes('--fixture-capture') }) });
await server.closed;
process.exit(0);
