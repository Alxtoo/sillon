//! A presentation-only window observes the same main view and sends through its command queue.
use crate::components::{
    IconButton, artwork, disclosure,
    slider::{Commit, Slider},
};
use crate::view::View;
use gpui_kit::assets::IconName;
use gpui_kit::base::{Disableable, Selectable, TestSupportExt};
use gpui_kit::component::{
    Sizable,
    button::{Button, ButtonVariants},
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use windows::Win32::{
    Foundation::{HWND, LPARAM, RECT, WPARAM},
    Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO,
        MONITORINFOEXW, MonitorFromWindow,
    },
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        WindowsAndMessaging::{
            GetWindowRect, IsIconic, PostMessageW, SW_HIDE, SWP_NOACTIVATE, SWP_NOSIZE,
            SWP_NOZORDER, SetWindowPos, ShowWindow, WM_CLOSE,
        },
    },
};
use windows::core::BOOL;
use ytm_app_runtime::mini_player::{Monitor, Position, placement, position_on};
use ytm_app_runtime::vm::model::UiCommand;
pub struct Mini {
    main: Entity<View>,
    _watch: Subscription,
    _moved: Subscription,
    _seek: Subscription,
    on_top: Option<bool>,
    focus: FocusHandle,
    /// Slint `TrackSlider`, in seconds; only user input commits.
    seek: Entity<Slider>,
    /// The "Mini player options" panel (Keep on top).
    options: bool,
    /// Slint `space-activates: true` (Options) and its `Switch`: these own a focused Space.
    options_focus: FocusHandle,
    on_top_focus: FocusHandle,
}
impl Mini {
    /// Slint's popup returns focus to the control that opened it: a focused Keep on top
    /// must not vanish with the panel and strand the mini's keys (P117C-R4-001).
    fn close_options(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.options = false;
        if self.on_top_focus.is_focused(w) {
            w.focus(&self.options_focus, cx);
        }
        cx.notify();
    }
}
impl Render for Mini {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let on_top = self
            .main
            .read(cx)
            .native_settings()
            .is_none_or(|s| s.mini_player_on_top);
        if self.on_top != Some(on_top)
            && let Some(hwnd) = crate::native_handle(window)
        {
            use windows::Win32::UI::WindowsAndMessaging::*;
            // SAFETY: this is our current mini window on the owning UI thread.
            let result = unsafe {
                SetWindowPos(
                    hwnd,
                    Some(if on_top { HWND_TOPMOST } else { HWND_NOTOPMOST }),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                )
            };
            self.on_top = Some(on_top);
            if result.is_err() {
                self.main.update(cx, |v, cx| {
                    v.settings_native_error(
                        "Could not keep the mini player on top. Toggle the setting to retry.",
                        cx,
                    )
                });
            }
        }
        let key = self
            .main
            .read(cx)
            .now()
            .thumbnail
            .clone()
            .map(|u| (u, crate::artwork::pixels(64., window.scale_factor())));
        self.main.update(cx, |m, cx| {
            m.artwork.pin(key.clone(), window, cx);
            m.refresh_accent(cx);
        });
        let main = self.main.read(cx);
        let failure = main.failure().map(str::to_owned);
        let now = main.now().clone();
        let t = main.tokens.clone();
        let toast = main.toast.clone();
        let target = main.mini_seek.unwrap_or(now.position);
        let (known, pending) = main.current_like();
        let like = if now.has_track {
            main.current_like_label()
        } else {
            "Like — no track playing"
        };
        let failed = failure.is_some();
        let image = key.as_ref().and_then(|(u, p)| main.artwork.image(u, *p));
        self.seek.update(cx, |s, cx| {
            s.set_disabled(failed || !now.has_track, cx);
            s.set_maximum(now.duration as f32, cx);
            s.sync(target as f32, &t, cx);
        });
        let send = |command: UiCommand| {
            move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.main
                    .update(cx, |main, cx| main.send(command.clone(), cx))
            }
        };
        let icon = |id: &'static str, icon: IconName, name: &'static str| {
            IconButton::element(id, icon, name)
                .with_size(px(28.))
                .when(failed, |b| {
                    b.disabled(true).tooltip(crate::view::DISABLED_REASON)
                })
        };
        let entity = cx.entity();
        // Slint `Text` elements are UIA text; GPUI text needs its own labelled node.
        let text = |id: &'static str, value: SharedString| {
            div()
                .id(id)
                .role(Role::Label)
                .aria_label(value.clone())
                .aria_value(value.clone())
                .child(value)
        };
        let has_image = image.is_some();
        div()
            .id("mini")
            .track_focus(&self.focus)
            // Slint `connect_mini`: the user's local bindings also work in the mini window.
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                let own_space = this.options_focus.is_focused(w) || this.on_top_focus.is_focused(w);
                this.main
                    .update(cx, |main, cx| main.mini_shortcut(e, own_space, w, cx));
            }))
            .size_full()
            .relative()
            .p(px(t.spacing[1]))
            .bg(t.background)
            .text_color(t.text)
            .font_family("Segoe UI Variable Text")
            .text_size(px(t.caption))
            .flex()
            .flex_col()
            .gap(px(t.spacing[0]))
            .child(
                div()
                    .flex()
                    .gap(px(t.spacing[1]))
                    .child(
                        artwork(image, 64., &t, false)
                            .relative()
                            // Slint's list-music placeholder until (or unless) artwork loads.
                            .when(!has_image, |d| {
                                d.flex().items_center().justify_center().child(
                                    gpui_kit::component::Icon::new(IconName::Music)
                                        .text_color(t.secondary),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                text(
                                    "mini-title",
                                    if now.has_track {
                                        now.title.clone().into()
                                    } else {
                                        "Nothing playing".into()
                                    },
                                )
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(
                                text("mini-subtitle", now.subtitle.clone().into())
                                    .truncate()
                                    .text_color(t.secondary),
                            )
                            .child(
                                div()
                                    .mt_auto()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        icon("mini-prev", IconName::SkipBack, "Previous track")
                                            .on_click(cx.listener(send(UiCommand::Previous))),
                                    )
                                    .child(
                                        icon(
                                            "mini-pause",
                                            if now.playing {
                                                IconName::Pause
                                            } else {
                                                IconName::Play
                                            },
                                            if now.playing { "Pause" } else { "Play" },
                                        )
                                        .primary()
                                        .on_click(cx.listener(send(UiCommand::TogglePause))),
                                    )
                                    .child(
                                        icon("mini-next", IconName::SkipForward, "Next track")
                                            .on_click(cx.listener(send(UiCommand::Next))),
                                    )
                                    .child(
                                        crate::components::LikeButton::element(
                                            "mini-like",
                                            known,
                                            pending,
                                            like,
                                            &t,
                                        )
                                        .with_size(px(28.))
                                        .disabled(failed || !now.has_track)
                                        .when(failed, |b| b.tooltip(crate::view::DISABLED_REASON))
                                        .on_click(cx.listener(send(UiCommand::LikeCurrent))),
                                    )
                                    .child(div().flex_1())
                                    .child(
                                        icon("mini-expand", IconName::ChevronUp, "Expand")
                                            .on_click(
                                                cx.listener(send(UiCommand::ExpandMiniPlayer)),
                                            ),
                                    )
                                    .child(disclosure(
                                        icon(
                                            "mini-options",
                                            IconName::Ellipsis,
                                            "Mini player options",
                                        )
                                        .selected(self.options)
                                        .track_focus(&self.options_focus)
                                        .on_click(
                                            cx.listener(|this, _, w, cx| {
                                                if this.options {
                                                    this.close_options(w, cx);
                                                } else {
                                                    this.options = true;
                                                    cx.notify();
                                                }
                                            }),
                                        ),
                                        self.options,
                                        move |open, w, cx| {
                                            entity.update(cx, |this, cx| {
                                                if open {
                                                    this.options = true;
                                                    cx.notify();
                                                } else {
                                                    this.close_options(w, cx);
                                                }
                                            })
                                        },
                                    )),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(t.spacing[0]))
                    .text_color(t.secondary)
                    .child(text("mini-elapsed", now.elapsed.clone().into()).w(px(40.)))
                    .child(div().flex_1().child(self.seek.clone()))
                    .child(
                        text("mini-total", now.total.clone().into())
                            .w(px(40.))
                            .text_right(),
                    ),
            )
            .when(self.options, |d| {
                d.child(
                    div()
                        .id("mini-options-panel")
                        // The panel covers the seek bar; clicks must not reach it.
                        .occlude()
                        .absolute()
                        .right(px(t.spacing[1]))
                        .bottom(px(t.spacing[1]))
                        .p(px(t.spacing[0]))
                        .bg(t.elevated)
                        .border_1()
                        .border_color(t.divider)
                        .rounded(px(t.radius[1]))
                        .child(
                            Button::new("mini-on-top")
                                .label("Keep on top")
                                .toggled(on_top)
                                .selected(on_top)
                                .disabled(failed)
                                .track_focus(&self.on_top_focus)
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    this.close_options(w, cx);
                                    this.main.update(cx, |main, cx| {
                                        main.send(UiCommand::MiniPlayerOnTop(!on_top), cx)
                                    })
                                })),
                        ),
                )
            })
            // Slint mini `toast`; a transport failure takes its place, as an alert.
            .when_some(
                failure.or((!toast.is_empty()).then_some(toast)),
                |d, text| {
                    d.child(crate::components::live::live(
                        div()
                            .id(if failed { "mini-error" } else { "mini-toast" })
                            .test_support()
                            .role(if failed { Role::Alert } else { Role::Status })
                            .aria_label(text.clone())
                            .absolute()
                            .top(px(t.spacing[1]))
                            .left(px(t.spacing[1]))
                            .right(px(t.spacing[1]))
                            .px(px(t.spacing[1]))
                            .py(px(t.spacing[0]))
                            .bg(t.elevated)
                            .border_1()
                            .border_color(t.divider)
                            .rounded(px(t.radius[1]))
                            .text_center()
                            .truncate()
                            .when(failed, |d| d.text_color(t.danger))
                            .child(text),
                        failed,
                    ))
                },
            )
    }
}

/// Native show/hide of the player windows; tests substitute one that records visibility
/// instead of calling Win32 (GPUI test windows have no HWND).
pub(crate) trait Native {
    /// The window's handle and scale; `None` means it cannot be shown.
    fn handle(&self, window: &Window) -> Option<(HWND, f32)>;
    /// Shows the window, first placing it from the saved mini geometry when `place`.
    fn reveal(&self, hwnd: HWND, scale: f32, place: bool, saved: Option<&Position>);
    fn hide(&self, hwnd: HWND);
}

pub(crate) struct Win32;
impl Native for Win32 {
    fn handle(&self, window: &Window) -> Option<(HWND, f32)> {
        crate::native_handle(window).map(|hwnd| (hwnd, window.scale_factor()))
    }
    fn reveal(&self, hwnd: HWND, scale: f32, place: bool, saved: Option<&Position>) {
        if place {
            place_native(hwnd, scale, saved);
        }
        crate::reveal(hwnd);
    }
    fn hide(&self, hwnd: HWND) {
        // SAFETY: our live player window, on the UI thread with no App borrow held.
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

/// Apply the model's `MiniPlayerMode` like Slint `shell::mini::set_mode`: exactly one player
/// window is visible, repeats are idempotent, the source stays visible until the destination
/// is shown, and any failure reports the actual mode back to the model.
pub fn set_mode(main: Entity<View>, mini: bool, revision: u64, cx: &mut App) {
    set_mode_with(main, mini, revision, open, cx)
}

pub(crate) fn set_mode_with(
    main: Entity<View>,
    mini: bool,
    revision: u64,
    open: impl FnOnce(Entity<View>, &mut App) -> anyhow::Result<AnyWindowHandle> + 'static,
    cx: &mut App,
) {
    let native = main.read(cx).native.clone();
    main.update(cx, |s, _| s.mini_revision = revision);
    // Native show/move can dispatch window messages synchronously, so they run without the
    // App borrow. The destination is shown before the source is hidden or removed.
    cx.spawn(async move |cx| {
        let usable = |h: AnyWindowHandle, cx: &mut AsyncApp| {
            h.update(cx, |_, w, _| native.handle(w)).ok().flatten()
        };
        // Queued requests resolve against the windows live when they run: only the latest
        // revision switches, so an earlier one cannot remove a later request's mini window.
        let Some((target, mini_window, main_window, saved)) = cx.update(|cx| {
            if main.read(cx).mini_revision != revision {
                return None;
            }
            let s = main.read(cx);
            let (live, main_window) = (s.mini, s.main_window);
            // Read before opening: the new window's bounds observer may capture its origin.
            let saved = s.mini_position.clone();
            let live = live.filter(|h| h.update(cx, |_, _, _| ()).is_ok());
            let target = if mini {
                live.map_or_else(|| open(main.clone(), cx), Ok)
                    .inspect_err(|error| tracing::warn!(%error, "could not open the mini player"))
                    .ok()
            } else {
                if let Some(handle) = live {
                    let _ = handle.update(cx, |_, w, cx| capture(&main, w, cx));
                }
                None
            };
            // Recorded before the reveal; `main_hidden` waits for it.
            let mini_window = target.or(live);
            main.update(cx, |s, _| s.mini = mini_window);
            Some((target, mini_window, main_window, saved))
        }) else {
            return;
        };
        let actual = if let Some((hwnd, scale)) = target.and_then(|h| usable(h, cx)) {
            native.reveal(hwnd, scale, true, saved.as_ref());
            if let Some((hwnd, _)) = usable(main_window, cx) {
                native.hide(hwnd);
            }
            true
        } else if let Some((hwnd, scale)) = usable(main_window, cx) {
            native.reveal(hwnd, scale, false, None);
            false
        } else if let Some((hwnd, scale)) = mini_window.and_then(|h| usable(h, cx)) {
            // Slint `restore_window`: main cannot be shown, so restore the live mini even when
            // it was hidden to the tray.
            native.reveal(hwnd, scale, false, None);
            true
        } else {
            false
        };
        if !actual && let Some(handle) = mini_window {
            let _ = handle.update(cx, |_, w, _| w.remove_window());
        }
        if actual != mini {
            tracing::warn!(actual, "could not switch player window");
        }
        cx.update(|cx| {
            main.update(cx, |s, cx| {
                s.mini = mini_window.filter(|_| actual);
                s.main_hidden = actual;
                if actual != mini {
                    s.send(UiCommand::MiniPlayerModeFailed { revision, actual }, cx);
                }
                cx.notify();
            })
        });
    })
    .detach();
}

/// The player window a tray or second-launch reveal shows: mini while mini mode is active.
pub fn current(main: &Entity<View>, cx: &App) -> AnyWindowHandle {
    let s = main.read(cx);
    s.mini.filter(|_| s.main_hidden).unwrap_or(s.main_window)
}

/// Shared runtime placement (saved monitor, else the primary work-area corner) for the
/// observed physical outer size at the window's current scale.
fn origin(
    saved: Option<&Position>,
    monitors: &[Monitor],
    outer: (i32, i32),
    scale: f32,
) -> Option<(i32, i32)> {
    let scale = f64::from(scale);
    let size = (f64::from(outer.0) / scale, f64::from(outer.1) / scale);
    placement(saved, monitors, size).map(|(x, y)| (x.round() as i32, y.round() as i32))
}

fn place_native(hwnd: HWND, scale: f32, saved: Option<&Position>) {
    let mut r = RECT::default();
    // SAFETY: our live mini window on the UI thread; the rect outlives the call.
    if unsafe { GetWindowRect(hwnd, &mut r) }.is_err() {
        return;
    }
    let outer = (r.right - r.left, r.bottom - r.top);
    if let Some((x, y)) = origin(saved, &monitors(), outer, scale) {
        // SAFETY: as above; size and z-order (keep-on-top) stay unchanged.
        let moved = unsafe {
            SetWindowPos(
                hwnd,
                None,
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
        if moved.is_err() {
            tracing::warn!("could not place the mini player");
        }
    }
}

/// Uses winit's monitor identity (`szDevice`) so Slint and GPUI share saved geometry.
fn monitor(handle: HMONITOR) -> Option<Monitor> {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    let (mut dpi, mut unused) = (0, 0);
    // SAFETY: a live monitor handle; `info` is a correctly sized MONITORINFOEXW.
    unsafe {
        if !GetMonitorInfoW(handle, (&raw mut info).cast::<MONITORINFO>()).as_bool()
            || GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi, &mut unused).is_err()
        {
            return None;
        }
    }
    let name = &info.szDevice;
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    let work = info.monitorInfo.rcWork;
    Some(Monitor {
        name: String::from_utf16_lossy(&name[..end]),
        x: f64::from(work.left),
        y: f64::from(work.top),
        width: f64::from(work.right - work.left),
        height: f64::from(work.bottom - work.top),
        scale: f64::from(dpi) / 96.,
        primary: info.monitorInfo.dwFlags & 1 != 0,
    })
}

fn monitors() -> Vec<Monitor> {
    unsafe extern "system" fn each(handle: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the Vec below, borrowed for the synchronous enumeration.
        unsafe { (*(data.0 as *mut Vec<Monitor>)).extend(monitor(handle)) };
        true.into()
    }
    let mut list = Vec::new();
    // SAFETY: the callback only runs during this call, while `list` is alive.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&raw mut list as isize));
    }
    list
}

/// Persist the mini origin (logical, relative to its current monitor) when it changed.
fn capture(main: &Entity<View>, window: &Window, cx: &mut App) {
    let Some(hwnd) = crate::native_handle(window) else {
        return;
    };
    let mut r = RECT::default();
    // SAFETY: our live mini window on the UI thread; the rect outlives the call.
    let current = unsafe {
        if IsIconic(hwnd).as_bool() || GetWindowRect(hwnd, &mut r).is_err() {
            return;
        }
        monitor(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST))
    };
    let Some(position) = current.map(|m| position_on(&m, f64::from(r.left), f64::from(r.top)))
    else {
        return;
    };
    main.update(cx, |s, cx| {
        if s.mini_position.as_ref() != Some(&position) {
            s.mini_position = Some(position.clone());
            s.send(UiCommand::MiniPlayerPosition(position), cx);
        }
    });
}

/// The mini's presents feed the same startup guard as the main window's (P117C-R1-002).
pub(crate) fn present_observer(main: &View) -> impl FnMut(PresentOutcome) + use<> {
    let presents = main.startup.clone();
    move |outcome| {
        tracing::debug!(?outcome, "mini present outcome");
        if let Some(presents) = &presents {
            presents.observe(&outcome);
        }
    }
}

fn open(main: Entity<View>, cx: &mut App) -> anyhow::Result<AnyWindowHandle> {
    let main_window = main.read(cx).main_window;
    let (handle, _) = open_window(
        WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some("Mini player".into()),
                ..Default::default()
            }),
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(360.), px(120.)),
                cx,
            ))),
            ..Default::default()
        },
        cx,
        |window, cx| {
            window.on_present(present_observer(main.read(cx)));
            let closing = main.clone();
            window.on_window_should_close(cx, move |w, cx| {
                capture(&closing, w, cx);
                // Slint parity: closing either player window is the app close (quit, or hide
                // to the tray), so hide mini and route the request through the main window.
                let mini = w.window_handle();
                cx.spawn(async move |cx| {
                    for (handle, close) in [(mini, false), (main_window, true)] {
                        let Ok(Some(hwnd)) = handle.update(cx, |_, w, _| crate::native_handle(w))
                        else {
                            continue;
                        };
                        // SAFETY: our live windows, on the UI thread with no App borrow held.
                        unsafe {
                            if close {
                                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                            } else {
                                let _ = ShowWindow(hwnd, SW_HIDE);
                            }
                        }
                    }
                })
                .detach();
                false
            });
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            let tokens = main.read(cx).tokens.clone();
            cx.new(|cx: &mut Context<Mini>| {
                let seek = cx.new(|cx| Slider::new("Playback position", 5., tokens, cx));
                cx.on_release(|this, cx| this.main.update(cx, |m, _| m.artwork.unpin()))
                    .detach();
                Mini {
                    on_top: None,
                    focus,
                    _watch: cx.observe(&main, |_, _, cx| cx.notify()),
                    _moved: cx
                        .observe_window_bounds(window, |this, w, cx| capture(&this.main, w, cx)),
                    // Slint mini `seek-to` writes the in-out `position` the arrow keys step from.
                    _seek: cx.subscribe(&seek, |this, _, Commit(value), cx| {
                        let value = f64::from(*value);
                        this.main.update(cx, |m, cx| {
                            if m.try_send(UiCommand::Seek(value), cx) {
                                m.mini_seek = Some(value);
                            }
                        })
                    }),
                    seek,
                    options: false,
                    options_focus: cx.focus_handle(),
                    on_top_focus: cx.focus_handle(),
                    main,
                }
            })
        },
    )?;
    Ok(handle)
}

#[cfg(test)]
mod tests {
    use super::{Monitor, Position, origin, position_on};
    fn monitor(name: &str, x: f64, width: f64, height: f64, scale: f64, primary: bool) -> Monitor {
        Monitor {
            name: name.into(),
            x,
            y: 0.,
            width,
            height,
            scale,
            primary,
        }
    }

    #[test]
    fn missing_saved_monitor_uses_the_shared_primary_fallback() {
        // 22 Nov packaged test: 96-DPI 2560x1392 primary work area and a 416x219 outer size.
        // GPUI centred the window at (1072,587); the shared fallback is (2128,1157).
        let monitors = [
            monitor(r"\\.\DISPLAY1", 0., 2560., 1392., 1., true),
            monitor(r"\\.\DISPLAY2", 2560., 3840., 2088., 1.75, false),
        ];
        let saved = Position {
            x: 40.,
            y: 40.,
            monitor: r"\\.\DISPLAY9".into(),
        };
        assert_eq!(
            origin(Some(&saved), &monitors, (416, 219), 1.),
            Some((2128, 1157))
        );
        // Observed at 1.75 (opened on the high-DPI monitor), the logical size is the same.
        assert_eq!(
            origin(Some(&saved), &monitors, (728, 383), 1.75),
            origin(None, &monitors, (416, 219), 1.)
        );
    }

    #[test]
    fn mixed_dpi_capture_restores_on_the_high_dpi_monitor() {
        let monitors = [
            monitor("primary", 0., 2560., 1392., 1., true),
            monitor("high", 2560., 3840., 2088., 1.75, false),
        ];
        let saved = position_on(&monitors[1], 3000., 500.);
        assert_eq!(saved.monitor, "high");
        // Observed while the window still sits on the 96-DPI primary, the origin is restored.
        assert_eq!(
            origin(Some(&saved), &monitors, (416, 219), 1.),
            Some((3000, 500))
        );
    }
}
