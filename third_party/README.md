# Local GPUI 0.3.11 patch

The two versioned directories are pristine registry imports followed by a
scoped patch. UPSTREAM-SHA256.txt records SHA256 of the original .crate
archives; archive contents include upstream licenses. The root workspace
applies them through [patch.crates-io].

Changes:
- WM_CLOSE requests GPUI state removal before native destruction, so queued
  callbacks cannot query a destroyed HWND. Repeated close requests are idempotent;
  deferred activation callbacks stop once closure begins.
- Native WM_DESTROY marks an HWND destroyed, removes it synchronously from the
  vsync registry under its write lock, and revokes drag/drop. Rust Drop skips
  already destroyed windows; deferred disposal rechecks the same ownership flag.
- Dispatcher shutdown serializes with background wake posts. Platform Drop stops
  and joins vsync workers, servicing synchronous sent messages during the join,
  before destroying remaining app windows and the dispatcher window and exiting
  COM. Recovery and force-update send only to that platform HWND across threads.
  Its UI-thread handler owns a clone of the device state, snapshots live windows,
  and rechecks each HWND plus its unique frame-signal Arc identity immediately
  before synchronous delivery. This serializes delivery with destruction and
  rejects recycled handles, including closure during an earlier callback's nested
  message pump. No registry lock is held across SendMessage.
- PlatformWindow::on_present is an optional callback. Window::on_present forwards
  it. Windows calls it outside the renderer borrow with Presented, Skipped, or
  Failed(String). Only a real S_OK Present yields Presented; recovery skips,
  hidden/minimized windows and successful non-S_OK statuses yield Skipped.
  Rendering errors remain logged and are also delivered as Failed.

Visible-window per-vsync invalidation remains unchanged. Presented means swapchain acceptance,
not physical scanout. Other platforms default to no callback. Callbacks must not
reenter GPUI; the frontend uses a mailbox and a failure latch.

Patched source files: gpui-pre `src/platform.rs`, `src/window.rs`; gpui-pre-windows
`src/directx_renderer.rs`, `src/dispatcher.rs`, `src/events.rs`, `src/platform.rs`,
`src/window.rs`.

Rebase policy: on every Kit/GPUI upgrade, compare against the exact new upstream
sources, reapply only still-needed changes, rerun lifecycle and present checks,
and review the resulting patch. Drop each part once upstream fixes
it. Do not carry this patch automatically across versions.

## Ready-to-file upstream report (not filed)

Title: Windows shutdown double-disposes HWNDs; expose actual present outcomes

With gpui-kit 0.9.0 / gpui-pre-windows 0.3.11 on Windows, open a static window,
wait for initial presentation and post WM_CLOSE. Native destruction invokes the
close callback; later WindowsWindow::drop hides/revokes/destroys that same HWND.
The posted registry removal and dispatcher wake posts race disposal. The original
app logs lifecycle errors despite exit 0. A bare window is sufficient.

Expected: one native destruction owner; no invalidation/wake post after disposal;
vsync workers end before their platform resources disappear. Preserve normal
per-vsync behavior and service synchronous platform recovery messages during
shutdown. Do not snapshot raw app HWNDs on the worker and send after unlocking:
WM_DESTROY can invalidate or recycle them in between. Route both recovery and
force-update through the platform UI thread, own the recovered device state,
and resolve each window lifetime immediately before delivery without retaining
the registry lock through SendMessage.

Separately, draw currently discards DirectXRenderer's Result, including recovery
skip and non-S_OK Present statuses. A per-window optional outcome callback lets
applications distinguish actual successful swapchain submission from frame demand,
recovery skip, occlusion, or failure without depending on profiler heuristics.

Suggested validation: repeated WM_CLOSE, early close with queued foreground work,
hidden startup, visible successful presentation, programmatic/platform teardown,
device recovery and multiple windows. Real driver failures were not injected.

The deterministic regression uses message-only HWNDs and the production delivery
seam: destroy A after the snapshot, retain B, insert a different lifetime at A's
numeric handle, then deliver recovery and force-update. B receives each exactly
once; A is never targeted; a reentrant removal also revokes a later target;
zero lifecycle errors are logged. It does not inject a real GPU/driver failure.
Run separately (the vendor crate is not a workspace test member):
`cargo test -p gpui-pre-windows --lib platform::tests::recovery_delivery_rechecks_closed_and_recycled_windows -- --exact --nocapture`.

## Minimized redraw repair

Minimized windows kept costing idle CPU (about 2.5 points of one core above the
Slint frontend), so iconic windows are excluded from vsync invalidation. Hidden
or occluded non-minimized windows retain their previous behavior.

Additional patched files: Windows `src/platform.rs` and `src/events.rs`.
No additional gpui-pre surface, disposal ordering, or on_present change.

Upstream-ready description: VSyncProvider invalidates iconic windows every
refresh. WM_SIZE temporarily takes the frame callback; draw_window can return
before its explicit ValidateRect, falling back to DefWindowProcW for WM_PAINT.
This establishes repeated invalidation/default-paint work, not a proven full
scene redraw or unvalidated-region spin. Skip iconic HWNDs while holding the
existing registry read lock, clear their stale frame signal, and validate any
residual minimized paint without drawing. Retain forced-recovery demand until
restore. Existing WM_SIZE restores the callback and invokes resize; the next
normal vsync invalidates it. A visible peer still receives every vsync.

The worker keeps the original DwmFlush wait and its short-wait sleep fallback;
there is no new polling loop. The regression checks actual native update regions
for minimized, visible-peer, and restored HWNDs. The app native test additionally
checks zero minimized Present callbacks, first restore Presented, current position
and playback state, and visible mini Present callbacks while main is minimized.
Run `cargo test -p gpui-pre-windows --lib platform::tests::minimized_vsync -- --nocapture`.
The existing recovery-lifetime regression is rerun separately. Keep the rebase
and removal policy above.

## Activation disposal repair

This fixes the remaining multi-window shutdown error within the same
disposal-ordering scope. Windows `src/events.rs` adds two lines; no API,
renderer, vsync or app close-order change. Native regression coverage lives in app-gpui `tests/teardown-steps.ps1`,
called through `slice.ps1 -Fixture -TeardownOrder mini-main|main-mini|tray-mini`.

Upstream-ready description: after GPUI removes main-window state, its HWND stays
alive until deferred disposal. Hiding/destroying the active mini can cause Windows
to send WM_ACTIVATE to that retiring main HWND. The activation handler dispatches
ModifiersChanged synchronously before its existing deferred closing-state check,
so it calls on_input for an already removed WindowId. Check the existing closing
flag at activation-handler entry, before accessibility and modifier callbacks;
keep the deferred check as closure can begin between scheduling and execution.
Native default message processing still runs. This stops the callback at its
lifetime boundary, without suppressing errors or testing IsWindow.

A temporary diagnostic build confirmed main WindowId(1v1), closing=true, immediately
before the input error; mini is WindowId(2v1). Diagnostic logging is not retained
in the patch. The no-playback native regression fails before the repair for
main-with-mini and tray-with-mini. Run all three close orders at least four times,
requiring exit zero, no lifecycle errors and no surviving recorded descendants.
Rebase/removal policy above also applies to this activation lifetime check.

## Accessibility click on clipped controls

gpui-pre `src/element.rs` stores each accessibility node's visible bounds,
clipped by the current content mask, as the target of the Click fallback in
`Window::handle_a11y_action`. That fallback is how Windows maps UIA Invoke and
Toggle for elements without their own action listener. It clicked the centre of
the full bounds, so a control whose centre was clipped at a scroll edge got no
click. A fully clipped node keeps its full bounds,
as before. The bounds reported to UI Automation are unchanged.

gpui-pre `src/window.rs` and `src/window/a11y.rs` add two hidden hooks, built
only for tests or `test-support`: `Window::simulate_a11y_activation` and
`Window::simulate_a11y_action`. They let headless app tests turn accessibility on
and deliver an action request. Regression test:
`view::p116e_tests::p116e_uia_click_reaches_a_control_with_a_clipped_centre`.
Rebase/removal policy above also applies.

## Idle vsync repair

An idle visible main window (+1.1 points of one core) and mini player (+1.4
points) still cost more idle CPU than the Slint frontend at 240 Hz with zero
presents. This patch stops an idle visible window from costing work every vsync.
The minimized repair above covered iconic windows only.

Patched files: Windows `src/vsync.rs`, `src/platform.rs`, `src/window.rs`,
`src/events.rs`, and three lines in gpui-pre `src/window.rs`. No API change, no
renderer, disposal-order, present-callback or app change.

Upstream-ready description: on Windows the `VSyncProvider` thread called
`RedrawWindow(RDW_INVALIDATE)` on every registered window each refresh, so an idle
visible window received a WM_PAINT and a full GPUI frame callback that drew
nothing, 240 times a second at 240 Hz, and the worker itself woke every refresh.
GPUI already has a demand-driven frame protocol (`PlatformWindow::frame_waker` and
`schedule_frame`, used by macOS to pause its display link); Windows did not
implement it. This patch implements it:

- Each window has a `FrameDemand` flag shared with its `TrackedWindow`. The frame
  waker, `schedule_frame`, every present (`PlatformWindow::draw`), a deferred
  re-entrant draw, restore from minimized, WM_SHOWWINDOW(show) and a failed
  renderer resize set it. New windows start with demand.
- The worker invalidates only windows whose demand it consumes. A window that
  neither presented nor asked for a frame during its last frame therefore gets no
  further vsync invalidations. Presenting keeps one more vsync coming, as macOS
  keeps its link running after a frame that used a drawable, which covers GPUI's
  post-input presentation without new demand.
- With no demand the worker parks on an auto-reset event. It also waits on a D3D
  device-removed event (`ID3D11Device4::RegisterDeviceRemovedEvent`), so device
  loss is still detected while parked, without polling; it re-registers after
  recovery. Without that interface it never parks (previous behaviour). Stop and
  detach signal the event before joining, and a stopping worker passes on any
  wake it consumed.
- The first frame after a real park is invalidated immediately instead of after
  `DwmFlush`, which can return early after idle and then sleep a whole interval.
  Later frames are paced to vsync as before. Presents still use sync interval 0.
- gpui-pre: the `draw_in_progress` deferral in `Window::new`'s `on_request_frame`
  now calls `invalidator.wake_platform()`. Without it a window that was already
  dirty when its request was deferred would never be asked again on a platform
  that stops requesting frames for idle windows (its waker only fires on the
  clean-to-dirty transition).

Minimized handling, hidden-window invalidation, recovery delivery and forced
updates are unchanged (`invalidate_on_vsync` itself is unchanged; the worker gates
calls to it).

Regression, native HWNDs, fails before the fix (with the gate removed, the idle
window is invalidated on every pass and the worker never parks):
`cargo test -p gpui-pre-windows --lib platform::tests::idle_vsync_invalidates_only_windows_with_frame_demand_and_parks -- --exact --nocapture`.
Rerun `platform::tests::minimized_vsync` and the recovery-lifetime regression with
`-- --test-threads=1` (the recovery test counts logged errors process-wide, so
another test's error log can fail it in parallel). Rebase/removal policy
above applies; drop this once upstream Windows implements `frame_waker`.

### Direct Manipulation follow-up

The demand gate stranded Direct Manipulation input. The viewport is `MANUALUPDATE`: it is updated and drained
only in `draw_window`, and nothing asked for that frame, so an idle window could
hold a precision-touchpad pan or pinch until an unrelated frame.

Patched files: Windows `src/direct_manipulation.rs`, `src/events.rs`,
`src/window.rs`, `src/platform.rs`, `src/vsync.rs`. No API, renderer or app change.

- `DirectManipulationHandler` holds the window's `FrameDemand`. A touchpad
  `DM_POINTERHITTEST` that sets a contact, every viewport status transition and
  every content update that queues input request a frame.
- `update()` + `drain_events()` became `service()`, still called once per
  `draw_window`. After `Update` it requests the next frame while the viewport is
  `RUNNING` or `INERTIA`, so a gesture or its inertia keeps being updated. Once
  it is `READY`/`ENABLED` and drained, nothing asks again and the worker parks.
- The worker loop moved unchanged from a closure in `begin_vsync_thread` into
  `VSyncWorker::run`, so a test runs the production loop. Behaviour changes in it:
  after a device recovery it requests a frame for every tracked window (the
  forced redraw can be deferred or skipped, and a parked worker would otherwise
  never retry it); it also stops before recovery when the window registry is gone.
- Test-only seams (`#[cfg(test)]`): a loop counter in `VSyncWorker::run`, the list
  of registered device-removed event handles, and `VSyncWake::take_pending`.

Regressions (native HWNDs; each fails with its hook removed):

- `direct_manipulation::tests::idle_window_viewport_activity_requests_frames_until_drained`:
  from an idle window, a programmatic animated zoom on the production viewport
  must wake the worker, deliver `Started`/`Moved`/`Ended` through `service()` and
  then leave the window idle. A programmatic zoom completes within one `Update`,
  so the `RUNNING`/`INERTIA` continuation in `service()` is not exercised; that
  needs real touchpad contact.
- `platform::tests::parked_vsync_worker_recovers_on_device_removed_event_and_reregisters`:
  runs `VSyncWorker::run` with a real D3D device. While it is parked, the test
  signals only the registered device-removed event (with the device-invalidation
  flag, since the device is not really removed). Twice in a row the worker must
  wake, run `handle_gpu_device_lost`, redraw the idle window, register a new event
  and park again.

Run them with `cargo test -p gpui-pre-windows --lib -- --test-threads=1`.

### Paint order and worker stop follow-up

Patched files: Windows `src/events.rs`, `src/vsync.rs`, `src/platform.rs`. No API,
renderer or app change.

- **Paint order.** `draw_window` validated the update region at
  its end, after Direct Manipulation servicing, the GPUI frame callback, present
  and IME updates. A frame requested during that span could be consumed by the
  worker, which invalidated the window before the paint finished; the tail
  validation then erased that invalidation and the consumed flag left nothing to
  redo it. `acknowledge_paint_then` now validates the current paint first and then
  draws. The normal and the deferred re-entrant paths both use it; the minimized
  path has no callback and is unchanged.
- **Per-worker stop.** The worker's stop is a manual-reset event
  per worker (`VSyncStop`), waited on next to the shared frame wake and the
  device-removed event. A detach followed by a reattach can no longer strand the
  outgoing worker when its successor consumes the shared wake. Stop no longer
  signals the shared wake; a stopping worker still passes on a wake it consumed.

Regressions (native HWNDs; each fails with the previous code):

- `platform::tests::frame_requested_during_paint_survives_the_paint_validation`:
  inside `acknowledge_paint_then`, a follow-up request is consumed by a worker
  pass on another thread; the window must stay invalidated after the paint, for
  a paint and a nested (re-entrant) paint. Fails with validation moved after the
  draw (the previous order).
- `platform::tests::parked_worker_delivers_a_frame_requested_during_a_paint`:
  the production `VSyncWorker::run` is parked; a paint requests the next frame,
  the worker invalidates during the paint, and the follow-up paint must arrive,
  then the worker parks again. Fails with the previous order.
- `platform::tests::outgoing_vsync_worker_keeps_its_stop_when_a_successor_takes_the_wake`:
  stop and wake are signaled while the old worker is between waits, the successor
  consumes the wake, and the old worker's next wait must return stopped. Fails
  without the stop handle in the wait.

Removal criterion, in addition to the above: an upstream replacement for this
patch must also retain redraw demand raised during a paint, keep
Direct Manipulation touchpad gestures and their inertia updating while the
worker would otherwise park, and recover from device loss while parked
(re-registering the device-removed notification and retrying the forced redraw
until it presents).

## Eased mouse-wheel scrolling

Windows reports a wheel notch as `ScrollDelta::Lines` (3 lines × 20 px = 60 px),
which both `List` and div/`uniform_list` scrollers applied in one frame, so long
lists jumped. `src/elements/wheel_ease.rs` (new) spreads each notch
over a few frames with an exponential ease-out (τ = 40 ms: 95 % after 120 ms,
settled by ~170 ms; the last sub-pixel remainder is applied exactly). One step
uses at most two 60 Hz frames of elapsed time and moves at most 120 px per axis,
so a backlog queued during a stalled frame resumes the ease instead of jumping.
Further notches in the same direction add to the pending distance; a notch in the
opposite direction replaces it, so the list turns at once.

- Eased: whole-line `Lines` deltas when `App::reduce_motion()` is false.
  Precise `Pixels` deltas (touchpads, Direct Manipulation) and fractional
  `Lines` stay immediate and 1:1. Reduced motion keeps every delta immediate.
- No idle ticking: frames are requested with `Window::on_next_frame` only while
  distance is pending; the chain stops when it settles, when a step no longer
  moves, or when something else moved the scroller.
- Ownership: pending distance belongs to the wheel only while
  nothing else moves the scroller. Explicit requests cancel it synchronously,
  even when they resolve to the current offset:
  `ScrollHandle::{set_offset, scroll_to_item, scroll_to_top_of_item,
  scroll_to_bottom}` and the `UniformListScrollHandle::scroll_to_item*`
  setters. Div scrollers also record where each step left the offset; an offset
  found elsewhere on the next frame or notch (layout clamping at an end, a
  writer that bypasses the handle) drops the backlog. `List` re-anchors its logical offset during layout, so position
  identity is not an ownership signal there; instead `ListState::{reset,
  scroll_by, scroll_to, scroll_to_end, scroll_to_reveal_item,
  set_offset_from_scrollbar, scrollbar_drag_started}`, `set_follow_mode(Tail)`
  and an honoured autoscroll request cancel it.
  Any precise or reduced-motion scroll event cancels either. Each backlog has a
  chain id, so a frame queued before a cancel does nothing. `List` steps read
  the viewport height as laid out now, not when the notch arrived.
- State: `OngoingScroll::wheel` (shared per div scroll handle) and
  `list::StateInner::wheel`.
- Page-at-a-time wheel: with Windows set to "scroll one
  screen at a time", `SPI_GETWHEELSCROLLLINES` returns `WHEEL_PAGESCROLL`
  (`UINT_MAX`), which the base forwarded as ~4.3e9 lines per notch.
  gpui-pre-windows `src/events.rs` now sends `ScrollDelta::Pages(notches)`
  (new variant in gpui-pre `src/interactive.rs`); div and `List` scrollers
  resolve it against their own viewport with `ScrollDelta::pixel_delta_in`
  (`pixel_delta` falls back to three lines per page for consumers without a
  viewport). Page notches are eased like line notches. The eased backlog is
  clamped to three viewports per axis (at least two 120 px steps), and
  non-finite deltas add nothing, so no input can queue an unbounded run and
  subtracting a capped step always shrinks the backlog in `f32`.

Patched source files: gpui-pre `src/elements/{wheel_ease.rs (new), div.rs,
list.rs, mod.rs}`, `src/interactive.rs` (`ScrollDelta::Pages`),
gpui-pre-windows `src/events.rs` (page notches), `src/gestures.rs`,
`tests/wheel_ease.rs` (new) and its
`[[test]]` entry in `Cargo.toml`, and `VisualTestContext::simulate_frame` in
`src/app/test_context.rs` (test-support only) so app tests can run eased steps;
`src/elements/uniform_list.rs` cancels on its scroll setters. This registry import's own lib-test target does
not compile (missing test font assets and `util_macros`), so `tests/wheel_ease.rs`
compiles the module against the public API and runs its unit tests (curve and
settling, reversal, cancel on an explicit scroll):
`cargo test -p gpui-pre --test wheel_ease -j 4`. The behaviour is also checked
natively by `crates/app-gpui/tests/loading-scroll.ps1`: per-frame steps,
settling, and no frames once settled.

Known limits: a Windows precision touchpad that sends exactly whole lines is
eased too (code comment `shortcut:`). Removal: drop once upstream
GPUI animates line deltas itself.

## Title-bar hit-test hook

The redesign draws its own 48 px title bar (`appears_transparent`) and marks
drag, minimize, maximize and close areas with `window_control_area`.

Upstream answers WM_NCHITTEST from the cached hit test
of the last GPUI mouse event, not from the message's own point, so a request
over Maximize right after a move over Close returned HTCLOSE (breaks snap
layouts and drag-area entry/exit). Change, additive only:
- gpui-pre `src/platform.rs`: `PlatformWindow::on_hit_test_window_control_at`
  (callback gets a window-relative logical point; default no-op, so other
  platforms are untouched).
- gpui-pre `src/window.rs`: registers it; `Window::window_control_area_at` hit
  tests the rendered frame at that point against `window_control_hitboxes`.
- gpui-pre-windows `src/window.rs` stores it; `src/events.rs`
  `handle_hit_test_msg` decodes lParam first (ScreenToClient + scale factor, as
  WM_NCMOUSEMOVE does) and asks the point callback; the old coordinate-free
  callback is only a fallback. Resize-edge logic is unchanged.
- Test-only `Window::simulate_window_control_hit_test(position)` calls the same
  function. Regression: `view::top_bar::tests::title_bar_hit_test_regions`
  (move to Close, hit-test at Maximize → Max, and back). Native probe:
  `crates/app-gpui/tests/redesign-visuals.ps1` writes `after-move-X-at-Y`
  WM_NCHITTEST results into `nchittest-<scale>.json`.
Removal: drop once upstream hit-tests the WM_NCHITTEST point.
Rebase/removal policy above also applies.
