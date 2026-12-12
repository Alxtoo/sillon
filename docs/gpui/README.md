# GPUI desktop app

The desktop app (`crates/app-gpui`, `ytm-revamped-gpui.exe`) is built with
[GPUI Kit](https://gpui-kit.com/) on a pinned GPUI with local Windows patches
(see [third_party/README.md](../../third_party/README.md)). It renders the
renderer-neutral state of [`crates/app-runtime`](../../crates/app-runtime/README.md).

- [ADR 0001: GPUI Kit on Windows](adr-0001-gpui-kit-feasibility.md): why GPUI, what was measured and what had to be patched.
- [Smart DJ page](smart-dj.md)
- [Audio Studio panel](audio-studio-redesign.md)
- [Sleep timer and fades](../playback-transitions.md)
- [Synchronized lyrics](../lyrics.md)
- [Design guide](../ui/design-guide.md) and [customization](../ui/customization.md)

## Desktop shell

Home, Library, Smart DJ and Stats are tabs in the top bar. Settings and search sit beside them. Back and Forward move into Navigation options when space is tight. Pinned playlists use the same menu or the Pinned playlists button on wider windows.

The 320 px player column shows the active queue entry, its playback source and the next track. The player distinguishes ordinary queue entries, radio suggestions and Smart DJ entries. Select the artwork to expand Now Playing, the EQ pill to open Audio Studio, or Up next to toggle the queue. The seek strip uses the existing slider's pointer, keyboard and accessibility actions. Playback options contains shuffle, its three styles, repeat, EQ and Mini player.

At shorter heights the cover scales down to keep transport and Up next in reach. Below 800 logical pixels, the Now playing button opens the full player so the routed page can use the window width.

## Up next

The count and duration cover the tracks queued after the current song, including duplicates. A ≥ sign marks the known minimum when some durations are missing. If no duration is available, only the count appears. New radio or Smart DJ picks update the total as they join the queue.

With the queue focused, use **Home**, **End**, **Page Up** or **Page Down** to browse without changing playback. Press **Enter** to play the selection. The track menu offers **Move to top** and **Move to end** for longer moves. **Move up** and **Move down** cover adjacent positions.

Use [**Undo**](../session-queue.md) to reverse the last queue edit. The button stays available after **Clear**, even when the list is empty.

## Home

When a saved track has loaded paused, [**Resume last session**](../session-queue.md) shows the track and saved position. Press it to continue playback.

Home displays the shelves returned by the music service, in their original order. Track shelves use 56 px pill rows at comfortable density. A 260 px minimum column width and 24 px gaps give Quick picks three columns at 1280 px and one at 900 px. The current track has an accent title and a selected background. Hover or use the arrow keys to reveal Like, Track actions and Play next. Double-click or press Enter to play.

Collection shelves scroll horizontally with 160 px covers and 20 px gaps at comfortable density. Left and Right reveal the selected card. **See all** on a mix shelf opens Library. A shelf that also supplies its own destination keeps it under **Open shelf**. The Smart DJ strip appears while the DJ is on and uses the discovery percentage from its current settings.


## Library

The seven Library tabs use the runtime’s collection, track and history data. Playlists, albums, artists and smart playlists use a responsive card grid. The heart opens Liked songs, and folder cards show their membership count. Select **Library filters and tools** beside the title to filter, sort or organise playlists. The filter shortcut opens the field directly.

Playlists, Songs and Liked show **Filter active** and the available match status when the tools are collapsed. Reopen the tools to edit or clear the filter.

## Stats

Hover over any column in the listening time chart, including days with no listening time, to read its date and duration. Alternatively, press **Tab** to focus the chart and use **Left** and **Right** to inspect the period. The latest column stays highlighted.

Choose **This month** or **Last month** under **Monthly recap** to see a [calendar month](../monthly-recap.md). **Month** in the regular period selector still covers the last 30 days.

## Design proposals

Open the [interactive mockups](../ui/sillon-concepts.html) locally to try the controls with fictional data and no audio. The mockups explore different layouts and a daily replay. The app offers replay from the monthly recap.

Sillon uses **Axe**, a record with a single cut from the rim to the centre, in the title bar and as its [Windows icon](../../crates/app/assets/app.ico). See the [vector mark](../../assets/icon.svg) or [compare the original designs](../ui/logos/README.md).

## Native test harness

`crates/app-gpui/tests/*.ps1` drive a packaged build through UI Automation on
synthetic, offline profiles; they are not part of `cargo test`. They expect
`SILLON_NATIVE_ROOT` (a scratch folder for packages, synthetic profiles and
evidence) and, for the seed examples, `CARGO_TARGET_DIR`. The seed examples in
`crates/app-gpui/examples` refuse to write outside `SILLON_NATIVE_ROOT`.
The ignored `lifecycle` test runs `native.ps1` with `YTM_GPUI_TEST_PACKAGE`
and `YTM_GPUI_TEST_EVIDENCE`. Never point any of them at a real profile.
