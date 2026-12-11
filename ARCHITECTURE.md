# Architecture

Sillon is a native Windows client. The Rust app owns the UI, playback, storage
and integrations; a small Node process talks to YouTube Music.

## Processes

```
ytm-revamped-gpui.exe (Rust, tokio, GPUI)
 ├─ stdin/stdout, newline-delimited JSON ──► node.exe bridge.mjs (youtubei.js)
 ├─ libmpv-2.dll (loaded at runtime) ─────► audio output
 ├─ yt-dlp.exe (fallback, one track at a time; uses the bundled node.exe)
 ├─ ytm-revamped-sign-in.exe (WebView2 sign-in window, started on demand)
 └─ extension processes (opt-in, see docs/extensions.md)
```

- **Bridge** (`bridge/`, bundled to one `bridge.mjs` with esbuild). It wraps
  [youtubei.js](https://github.com/LuanRT/YouTube.js) (plus bgutils-js and
  happy-dom for PO tokens) and maps YouTube Music responses to a small, versioned
  JSON shape; raw InnerTube responses never reach Rust. Requests look like
  `{"id", "method", "params"}`, replies `{"id", "ok", "result" | "error"}`, and
  events (`cookies.updated`, `session.state`, `log`) have no id. A `hello`
  handshake checks the protocol version. The Rust supervisor
  (`crates/core/src/bridge`) applies per-request timeouts, maps errors to kinds
  (`AuthExpired`, `Network`, `Unplayable`, `Upstream`, `Timeout`, `BridgeDown`,
  …), restarts a crashed bridge with backoff (0.5 s doubling to 30 s) and
  resends the session.
- **mpv**: audio only, through a thin FFI over the part of the libmpv API used.
- **yt-dlp**: a slow fallback when the bridge cannot resolve or start a stream.
- **Sign-in helper**: a separate process hosting a WebView2 window with a
  temporary profile. It reads the YouTube/Google cookies after sign-in and hands
  them back over a private pipe; the profile is then deleted.

## Crates

| Crate | Role |
| --- | --- |
| `crates/core` (`ytm-core`) | Domain models, bridge client and supervisor, session store (DPAPI), SQLite page cache and listening history, Smart Playlist rules, DJ planning primitives, paths, logging and redaction |
| `crates/stream` (`ytm-stream`) | `StreamResolver`: bridge first, then yt-dlp; URL cache keyed by expiry |
| `crates/player` (`ytm-player`) | libmpv wrapper, queue/radio/shuffle engine, Audio Studio equalizer, `PlayerEvent` broadcast |
| `crates/integrations` (`ytm-integrations`) | Windows media controls (SMTC), Discord Rich Presence, Last.fm scrobbling with an offline queue, opt-in Local APIs |
| `crates/extensions` (`ytm-extensions`) | Out-of-process extensions with explicit, user-confirmed capabilities |
| `crates/app-runtime` (`ytm-app-runtime`) | Renderer-neutral app model, commands, services, settings, Smart DJ, Smart Playlists, stats, snapshots, shortcuts, optional AI provider client ([README](crates/app-runtime/README.md)) |
| `crates/app-gpui` (`ytm-revamped-gpui`) | The desktop app: GPUI views, window, tray, mini player, global hotkeys ([docs/gpui](docs/gpui/README.md)) |
| `crates/app` (`ytm-revamped`) | `ytm-revamped-cli` and the `ytm-revamped-sign-in` helper |
| `third_party/` | Pinned GPUI sources with local Windows patches ([README](third_party/README.md)) |

Rules: the UI thread never waits on I/O (view state arrives over channels and
commands go back the same way); an integration failure never stops playback;
the app model has no renderer types, so it is tested without a window.

## Playback data flow

1. The user plays a track; the queue engine (`player`) picks the current and
   next entries.
2. `stream` resolves each through the bridge's `stream.resolve` (signed in,
   preferring itag 774 Opus, then 141 AAC, 251, 140). URLs are cached until just
   before their `expire` time. On failure it falls back to yt-dlp; cookies are
   passed in a private temporary directory that is removed afterwards.
3. `player` hands the URL to mpv, with the track's loudness value for
   normalization and the Audio Studio equalizer. mpv events become
   `PlayerEvent`s.
4. The app model, SMTC, Discord, Last.fm, Local APIs and extensions subscribe to
   those events independently. Plays are recorded in the local listening history
   and reported back to YouTube Music.

Pages (home, library, playlists, artists, albums, search) are drawn from the
SQLite page cache first and refreshed through the bridge in the background.

## Where data lives

| Location | Contents |
| --- | --- |
| `%APPDATA%\ytm-revamped\` | `config.toml` (settings), `session.bin` (YouTube cookies), `lastfm.bin` (Last.fm session), `extensions\` |
| `%LOCALAPPDATA%\ytm-revamped\` | `ytm.db` (page cache, queue, scrobble queue), `history.db` (listening history, library index, Smart Playlists, snapshots), `cache\img`, `logs\`, temporary sign-in profiles |

`--profile <absolute folder>` moves both into `<folder>\config` and
`<folder>\data`. The folder names predate the Sillon name and are kept so
existing installs keep their data.

## Security notes

- Cookies and the Last.fm session key are encrypted with Windows DPAPI for the
  current user (`crates/core/src/session/dpapi.rs`), each with its own purpose
  entropy.
- Cookies reach the bridge only over its stdin pipe (`session.set`), never via
  command-line arguments or environment variables. Rotated cookies come back as
  `cookies.updated` events and are saved.
- Every log line passes through a redaction layer (`crates/core/src/redact.rs`,
  mirrored by `bridge/src/redact.mjs`) that strips cookie values,
  `Authorization` / `SAPISIDHASH` headers and PO tokens and shortens stream URLs.
- Bridge fixtures are sanitized recordings; a test rejects cookies, tokens and
  account data in them.
- The Discord application id and Last.fm API key/secret are user-supplied in
  `config.toml`; none are shipped. The Last.fm secret is stored in plain text
  there.
- Local APIs are off by default, bind to loopback or a current-user-only named
  pipe, and are read-only except for volume and mute ([docs/local-apis.md](docs/local-apis.md)).
