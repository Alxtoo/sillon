<img src="crates/app/assets/app-256.png" width="64" height="64" alt="">

# Sillon

Sillon (French for the groove of a vinyl record) is a native Windows 11 client
for YouTube Music. The app is written in Rust with a [GPUI](https://gpui-kit.com/)
interface and plays audio through mpv. A small Node.js bridge built on
[youtubei.js](https://github.com/LuanRT/YouTube.js) talks to YouTube Music.

> **Disclaimer.** Sillon is an unofficial, independent project. It is not
> affiliated with, endorsed by or sponsored by Google or YouTube. "YouTube" and
> "YouTube Music" are trademarks of Google LLC. Sillon signs in with your own
> YouTube Music account and acts only on that account. You are responsible for
> using it in line with YouTube's Terms of Service.

## Features

- **Playback**: high-quality audio streams (Opus/AAC, up to 256 kbps with
  Premium) through libmpv, with loudness normalization, a queue, radio,
  autoplay suggestions and Random, Balanced and Discovery shuffle styles.
  [Playback options](docs/playback-transitions.md) include a sleep timer
  and optional fades between tracks. Load a local [LRC file](docs/lyrics.md)
  in Now Playing to follow the lyrics or jump to a line. You can also
  [resume a saved session or undo the last queue edit](docs/session-queue.md).
- **Library and browse**: home, search with suggestions, playlists, liked
  songs, albums, artists and history. Pages come from a local cache first, so
  they open instantly and still show offline. Playlist folders, tags, filters
  and snapshots are stored locally.
- **[Smart DJ](docs/gpui/smart-dj.md)**: a local planner that steers between
  familiar and new music, with artist spacing, locks and an editable "Coming up"
  list. Choose continuous playback or a mix of about 15, 30, 45 or 60 minutes. Optional
  natural-language [DJ prompts](docs/dj-prompts.md) work with any
  OpenAI-compatible provider, including a local server.
- **Smart Playlists**: rule-based playlists evaluated against your local
  library index, which you can also
  [generate or refine with AI](docs/smart-playlist-ai.md) (optional).
- **Listening history and stats**: a durable local history of what you play,
  with stats and CSV export. Open a [monthly recap](docs/monthly-recap.md)
  to see your most played artists and replay your top songs.
- **[Audio Studio](docs/audio-studio.md)**: a ten-band equalizer with preamp,
  presets and an output meter.
- **Desktop integration**: Windows media keys and media overlay (SMTC), tray
  icon, mini player, configurable global shortcuts, keyboard and screen-reader
  access.
- **Integrations** (optional): Discord Rich Presence and Last.fm scrobbling
  with an offline queue (both use your own API credentials; see
  [customization](docs/ui/customization.md#set-up-discord-and-lastfm)).
- **[Extensions](docs/extensions.md)**: opt-in, out-of-process programs with
  explicit capabilities ([example](examples/extensions/track-logger)).
- **[Local APIs](docs/local-apis.md)** (off by default): an Amuse-compatible
  stream widget server and a volume control pipe for Toolbelt.

## Install

Download the latest build from the
[Releases](https://github.com/Alxtoo/sillon/releases) page:

- `ytm-revamped-<version>-win-x64-setup.exe`: per-user installer, no
  administrator rights needed. It installs to `%LOCALAPPDATA%\Programs\Sillon`,
  upgrades in place, and its uninstaller keeps your settings and library.
- `ytm-revamped-<version>-win-x64.zip`: portable folder. Extract it and run
  `ytm-revamped-gpui.exe`, keeping all its files together.

To update, open **Settings → About → Check now**. An installed copy offers
**Install … and restart**. From the ZIP, **Install on Windows** installs
or upgrades the Windows copy and opens it after confirmation. Your ZIP folder
stays unchanged. To keep using the portable version, choose **Open Releases**
and extract the new ZIP to a fresh folder.

The file names keep the project's earlier name so existing installs and data
keep working. Requirements: Windows 11 x64 (Windows 10 x64 is intended but not
yet verified), a D3D11 GPU driver, the Microsoft Edge WebView2 Runtime (for
sign-in) and a Vulkan runtime (normally installed with the GPU driver). The
builds are not code-signed, so SmartScreen may warn on first run: check the
file against `SHA256SUMS.txt`, then choose **More info → Run anyway**.

Settings and sessions live in `%APPDATA%\ytm-revamped`, caches, history and
logs in `%LOCALAPPDATA%\ytm-revamped`. Start the app with
`--profile <absolute folder>` to use a separate profile.

## Build from source

You need Windows 11 x64, Rust 1.99 with the MSVC toolchain (pinned in
`rust-toolchain.toml`), Node.js 24.4.0, CMake and PowerShell 7.

```powershell
pwsh tools/fetch-deps.ps1          # node.exe, yt-dlp.exe and libmpv-2.dll, checked against SHA-256
cd bridge; npm ci; npm test; npm run build; cd ..
cargo build -p ytm-revamped -p ytm-revamped-gpui --bins
cargo test --workspace
```

Add `-j 4` to the cargo commands if the linker runs out of memory. Run
`cargo run -p ytm-revamped-gpui` to start the app from the repository, or build
the portable package and installer with `pwsh tools/package.ps1 -Zip` /
`-Installer` (see [docs/release.md](docs/release.md)). CI runs the same steps
plus `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings`
([.github/workflows/ci.yml](.github/workflows/ci.yml)).

## Repository layout

| Path | Contents |
| --- | --- |
| `crates/app-gpui` | The desktop app (`ytm-revamped-gpui.exe`) |
| `crates/app-runtime` | Renderer-neutral app model, services and settings |
| `crates/app` | Command-line companion and sign-in helper |
| `crates/core`, `stream`, `player` | Models, bridge client, storage; stream resolution; mpv playback and queue |
| `crates/integrations`, `extensions` | SMTC, Discord, Last.fm, Local APIs; extension host |
| `bridge/` | Node.js bridge to YouTube Music (youtubei.js) |
| `third_party/` | Pinned GPUI sources with local Windows patches |
| `packaging/`, `tools/` | Installer, package notes and build/test scripts |
| `docs/` | User and developer documentation |

See [ARCHITECTURE.md](ARCHITECTURE.md) for how the pieces fit together.

## Documentation

- [Architecture](ARCHITECTURE.md)
- [Customization, Discord and Last.fm](docs/ui/customization.md) and the [design guide](docs/ui/design-guide.md)
- [GPUI app overview](docs/gpui/README.md), [Smart DJ page](docs/gpui/smart-dj.md), [Audio Studio panel](docs/gpui/audio-studio-redesign.md), [ADR 0001: GPUI on Windows](docs/gpui/adr-0001-gpui-kit-feasibility.md)
- [Audio Studio](docs/audio-studio.md), [DJ prompts](docs/dj-prompts.md), [Smart Playlist AI](docs/smart-playlist-ai.md)
- [Extensions](docs/extensions.md) and [Local APIs](docs/local-apis.md)
- [Releases and the installer](docs/release.md)
- [App runtime](crates/app-runtime/README.md) and [GPUI patches](third_party/README.md)

## License

Sillon is released under the [MIT License](LICENSE). Bundled components (Node.js,
yt-dlp, libmpv and others) keep their own licences; see
[packaging/THIRD-PARTY-NOTICES.md](packaging/THIRD-PARTY-NOTICES.md). Parts of
the integrations are ported from
[pear-desktop](https://github.com/pear-devs/pear-desktop) (MIT).
