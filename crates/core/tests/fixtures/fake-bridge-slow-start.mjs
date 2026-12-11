// Stay alive past the caller timeout without entering restart backoff.
await new Promise((resolve) => setTimeout(resolve, 6000));
await import("./fake-bridge.mjs");
