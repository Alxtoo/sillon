# Shared application runtime

The renderer-neutral application layer: model, commands, services and persistence shared
by the GPUI desktop app (`crates/app-gpui`) and the CLI / sign-in helper (`crates/app`).
It depends on core, stream, player, integrations and extensions. It has no renderer
dependency or build script; `crates/app` re-exports its public modules.

Shared modules: vm (model, commands, updates, ports and page/visit contract), services,
settings, appearance, artwork_accent, images, folder_artwork, library_index,
listening_history, listening_stats, playlist_organisation, playlist_snapshots,
smart_playlists, smart_dj, dj_prompts, discovery, extensions, shortcuts, studio_settings,
mini_player (settings/placement model), perf, login_process, cli, browse_cli, capture_cli
and shuffle_sim.

The frontend supplies the existing integrations OpenUrl closure to AppServices::start.
Its browser adapter retains URL validation and native UI-thread dispatch. LiveAccount's
login_program closure selects the executable lazily: the GPUI app supplies the packaged
`ytm-revamped-sign-in.exe` helper next to its own executable, which handles --sign-in. The bounded private pipe, exit-code mapping, cancellation
and child cleanup remain in login_process. UiSink remains the model-to-frontend adapter;
window, tray, HWND/SMTC, hotkey and motion dispatch stay in the desktop app.

Decoded stores Arc<[u8]> plus dimensions and accent: tightly packed row-major RGBA8,
straight alpha. The corner mask changes alpha only, after accent extraction. Shared
cache hits and cross-thread delivery clone the Arc. The frontend copies to its native
buffer once per cached source identity and reuses that allocation across bindings.
Its native conversion LRU is capped at 64 MiB and holds weak source identities;
expired entries are removed on the next conversion. The shared 64 MiB pixel cache,
300 MiB disk cache, 5 MiB download limit, 4096 dimension limit, four download/four decode
slots, one writer and 16 MiB pending-write cap bound the shared side. Raw and native pixels
coexist, which adds bounded conversion memory/copy cost. Live image handles can outlive
cache eviction. GPU textures are not counted.

`crates/app` keeps cli_main, login (the process-isolated native WebView2 entry) and the
`ytm-revamped-cli` / `ytm-revamped-sign-in` binaries; reusable CLI helpers live here.

Tests run in the runtime without a renderer. The opt-in test-support feature exposes
only offline fixtures and model probes for frontend integration tests; the desktop enables
it solely as a dev-dependency. Ordinary release builds do not enable test-support.

The runtime also owns `--profile <absolute folder>` argument parsing and the Windows
single-instance owner. Explicit profiles also isolate yt-dlp cookie scratch data.
LiveAccount passes the selected profile to its injected sign-in helper.
