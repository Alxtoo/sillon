import { createInterface } from "node:readline";
import { appendFile, rename, stat, unlink } from "node:fs/promises";
import { fileURLToPath } from "node:url";

const log = fileURLToPath(new URL("./track-log.txt", import.meta.url));
const backup = `${log}.1`;
const clean = (value) => String(value ?? "").replace(/[\r\n\t]/g, " ");
const input = createInterface({ input: process.stdin, crlfDelay: Infinity });
for await (const line of input) {
  try {
    const message = JSON.parse(line);
    if (message.method === "initialize") {
      if (message.params.api_version !== 1) break;
      process.stdout.write(`${JSON.stringify({
        jsonrpc: "2.0", id: message.id, result: { api_version: 1 },
      })}\n`);
    } else if (message.method === "shutdown") {
      break;
    } else if (message.method === "track.changed" && message.params) {
      const { artists, title } = message.params;
      const entry = `${new Date().toISOString()}\t${artists.map(clean).join(", ")} — ${clean(title)}\n`;
      const size = await stat(log).then((s) => s.size).catch((e) => {
        if (e.code === "ENOENT") return 0;
        throw e;
      });
      if (size + Buffer.byteLength(entry) > 1024 * 1024) {
        await unlink(backup).catch((e) => { if (e.code !== "ENOENT") throw e; });
        await rename(log, backup);
      }
      await appendFile(log, entry, "utf8");
    }
  } catch {
    // stdout is exclusively the protocol; stderr is reserved for failure diagnostics.
    process.exitCode = 1;
    break;
  }
}
input.close();
