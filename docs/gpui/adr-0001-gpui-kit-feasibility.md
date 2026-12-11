# ADR 0001: GPUI Kit on Windows

Status: accepted. GPUI is the desktop frontend; the earlier Slint frontend has
been retired.

## Context

The first frontend used Slint. Before replacing it, a standalone probe tested
whether [GPUI Kit](https://gpui-kit.com/) could carry a Windows desktop music
player: a synthetic 10,000-row release build with search, a list, a slider,
artwork, a GPU-startup guard and UI Automation checks.

Engineering budgets were recorded before measuring:

| Metric | Budget |
| --- | --- |
| First presented frame | warm median 500 ms (max 1000 ms) |
| Idle working set / private bytes after 30 s | 250 / 350 MiB |
| Idle CPU over 20 s after settling | 0.5% of one logical core |
| Scripted-scroll frame interval | p95 <= 1.25 and p99 <= 2 refresh periods |
| Release executable | 50 MiB |

## Findings

- Startup, memory, scrolling and size were well inside budget: about 280 ms to
  the first submitted frame, about 73 MiB working set / 100 MiB private bytes
  idle, frame intervals at the refresh period at 240 Hz, a 22 MiB executable.
- **Idle CPU failed.** Upstream `gpui-pre-windows` invalidated every registered
  window on every vsync, including minimized and static windows, so an idle
  window cost work at the display refresh rate.
- **Shutdown** produced invalid-HWND errors: native `WM_CLOSE` destroyed the
  window, then GPUI's own disposal and late vsync/dispatcher wakeups touched it
  again.
- **No present-success signal.** The renderer's `Present` result was discarded,
  so a "first frame really presented" GPU-startup guard could not be built from
  public callbacks.
- **Keyboard focus.** The stock Kit slider had no focus or key handling.

## Decision

Adopt GPUI Kit, exactly pinned (`gpui-kit =0.9.0` on `gpui-pre 0.3.11`), with
idle CPU judged relative to the Slint frontend on the same machine and workload
instead of the absolute 0.5% ceiling. The other findings had to be fixed, not
waived, before GPUI could become the default:

- A small, documented local patch of `gpui-pre` and `gpui-pre-windows`
  ([third_party/README.md](../../third_party/README.md)) gives native window
  destruction one owner, stops vsync and dispatcher wakeups before disposal,
  exposes per-window `Presented` / `Skipped` / `Failed` outcomes, skips
  minimized windows and makes vsync invalidation demand-driven.
- The app's GPU-startup guard (`gpu_starting` marker) clears only after a real
  `Presented` outcome.
- The app's slider components are keyboard-focusable and operable, with
  accessible names and values.

The application layer was first extracted into the renderer-neutral
`crates/app-runtime`, so the GPUI frontend reuses the same model, services,
persistence and playback owner as the Slint frontend did, and both read the
same profile data.

## Consequences

- The patched GPUI sources live in `third_party/` and are applied through
  `[patch.crates-io]` in the root `Cargo.toml`. Every Kit/GPUI upgrade must
  re-check each patch against the new upstream source and drop the parts
  upstream has fixed.
- D3D11 (feature level 10.1 or higher) with 4x MSAA is required; there is no
  CPU rendering fallback.
- OS-cold startup, real driver failures and Windows 10 were not measured.
