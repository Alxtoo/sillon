# GPUI desktop app

The desktop app (`crates/app-gpui`, `ytm-revamped-gpui.exe`) is built with
[GPUI Kit](https://gpui-kit.com/) on a pinned GPUI with local Windows patches
(see [third_party/README.md](../../third_party/README.md)). It renders the
renderer-neutral state of [`crates/app-runtime`](../../crates/app-runtime/README.md).

- [ADR 0001: GPUI Kit on Windows](adr-0001-gpui-kit-feasibility.md): why GPUI, what was measured and what had to be patched.
- [Smart DJ page](smart-dj.md)
- [Audio Studio panel](audio-studio-redesign.md)
- [Design guide](../ui/design-guide.md) and [customization](../ui/customization.md)

## Desktop shell

Home, Library, Smart DJ and Stats are tabs in the top bar. Settings and search sit beside them. Back and Forward move into Navigation options when space is tight. Pinned playlists use the same menu or the Pinned playlists button on wider windows.

The 344 px player column shows the active queue entry, its playback source and the next track. The player distinguishes ordinary queue entries, radio suggestions and Smart DJ entries. Select the artwork to expand Now Playing, the EQ pill to open Audio Studio, or Up next to toggle the queue. The seek strip uses the existing slider's pointer, keyboard and accessibility actions. Volume opens the slider and mute control. More playback options contains shuffle, its three styles, repeat, EQ and Mini player.

At shorter heights the cover scales down to keep transport and Up next in reach. Below 800 logical pixels, the Now playing button opens the full player so the routed page can use the window width.


## Home

Home displays the shelves returned by the music service, in their original order. Track shelves use 56 px pill rows at comfortable density. A 260 px minimum column width and 24 px gaps give Quick picks three columns at 1280 px and one at 900 px. The current track has an accent title and a selected background. Hover or use the arrow keys to reveal Like, Track actions and Play next. Double-click or press Enter to play.

Collection shelves scroll horizontally with 160 px covers and 20 px gaps at comfortable density. Left and Right reveal the selected card. **See all** on a mix shelf opens Library. A shelf that also supplies its own destination keeps it under **Open shelf**. The Smart DJ strip appears while the DJ is on and uses the discovery percentage from its current settings.


## Library

The seven Library tabs use the runtime’s collection, track and history data. Playlists, albums, artists and smart playlists use a responsive card grid. The heart opens Liked songs, and folder cards show their membership count. Select **Library filters and tools** beside the title to filter, sort or organise playlists. The filter shortcut opens the field directly.

## Native test harness

`crates/app-gpui/tests/*.ps1` drive a packaged build through UI Automation on
synthetic, offline profiles; they are not part of `cargo test`. They expect
`SILLON_NATIVE_ROOT` (a scratch folder for packages, synthetic profiles and
evidence) and, for the seed examples, `CARGO_TARGET_DIR`. The seed examples in
`crates/app-gpui/examples` refuse to write outside `SILLON_NATIVE_ROOT`.
The ignored `lifecycle` test runs `native.ps1` with `YTM_GPUI_TEST_PACKAGE`
and `YTM_GPUI_TEST_EVIDENCE`. Never point any of them at a real profile.
