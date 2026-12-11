use super::*;
use crate::components::popup::{Dismiss, Popup};
use gpui_kit::component::Sizable;

/// Custom window chrome (redesign r2): one 48 px strip replaces the Windows caption.
pub(super) const TITLE_BAR: f32 = 48.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Chrome {
    Minimize,
    Maximize,
    Close,
}

/// Same native paths as the caption buttons: minimize, maximize/restore, and `WM_CLOSE` (so
/// close-to-tray and Alt+F4 stay one path).
fn chrome(command: Chrome, w: &mut Window) {
    use windows::Win32::{
        Foundation::{LPARAM, WPARAM},
        UI::WindowsAndMessaging::{
            PostMessageW, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, ShowWindowAsync, WM_CLOSE,
        },
    };
    let Some(hwnd) = crate::native_handle(w) else {
        return;
    };
    // SAFETY: our own live window, on the UI thread.
    unsafe {
        let _ = match command {
            Chrome::Minimize => ShowWindowAsync(hwnd, SW_MINIMIZE).ok(),
            Chrome::Maximize if w.is_maximized() => ShowWindowAsync(hwnd, SW_RESTORE).ok(),
            Chrome::Maximize => ShowWindowAsync(hwnd, SW_MAXIMIZE).ok(),
            Chrome::Close => PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)),
        };
    }
}

impl View {
    pub(super) fn top_bar(
        &mut self,
        failed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let width = f32::from(window.viewport_size().width);
        // Below this the back/forward pair folds into the navigation menu.
        let compact = width < 1100.;
        let control_gap = 6.;
        let tokens = &self.tokens;

        let mut navigation = div()
            .id("desktop-navigation")
            .role(Role::Navigation)
            .aria_label("Main")
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap_1()
            .ml(px(if compact { 2. } else { 10. }));
        for (id, label) in [
            ("home", "Home"),
            ("library", "Library"),
            ("dj", "Smart DJ"),
            ("stats", "Stats"),
        ] {
            let active = self.nav == id;
            let (hover, pressed, focus) = (tokens.hover, tokens.pressed, tokens.focus);
            navigation = navigation.child(
                gpui_kit::base::Button::new(id)
                    .accessibility_label(label)
                    .when(active, |b| b.aria_description("Current page"))
                    .when(failed, |b| b.aria_description(DISABLED_REASON))
                    .disabled(failed)
                    .occlude()
                    .h(px(32.))
                    .px(px(if width < 980. { 8. } else { 12. }))
                    .rounded_full()
                    .border_2()
                    .border_color(transparent_black())
                    .whitespace_nowrap()
                    .text_size(px(tokens.body))
                    .font_weight(FontWeight::MEDIUM)
                    .when(active, |b| b.bg(crate::theme::SOFT_HOVER.opacity(0.66)))
                    .text_color(if failed {
                        tokens.disabled
                    } else if active {
                        tokens.text
                    } else {
                        tokens.secondary
                    })
                    .when(!failed, |b| {
                        b.cursor_pointer()
                            .hover(move |style| style.bg(hover))
                            .active(move |style| style.bg(pressed))
                            .focus_visible(move |style| style.border_color(focus))
                    })
                    .child(label)
                    .on_click(
                        cx.listener(move |s, _, _, cx| s.send(UiCommand::NavKey(id.into()), cx)),
                    ),
            );
        }
        let settings_active = self.nav == "settings";
        div()
            .id("title-bar")
            .h(px(TITLE_BAR))
            .w_full()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(control_gap))
            .pl(px(14.))
            .border_b_1()
            .border_color(tokens.surface)
            // Empty space drags the window; double-click maximizes (HTCAPTION).
            .window_control_area(WindowControlArea::Drag)
            .child(
                // Decorative mark, not announced.
                div()
                    .size(px(22.))
                    .mr(px(8.))
                    .flex_shrink_0()
                    .rounded_full()
                    .border_2()
                    .border_color(tokens.accent)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().size(px(6.)).rounded_full().bg(tokens.accent)),
            )
            .child(self.top_bar_history(compact, failed, control_gap, window, cx))
            .child(navigation)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .justify_center()
                    .px(px(8.))
                    .child(self.search_field(window, cx)),
            )
            .child(
                IconButton::element("retry", IconName::RefreshCw, "Refresh")
                    .size(px(32.))
                    .occlude()
                    .when(failed, |b| b.disabled(true).tooltip(DISABLED_REASON))
                    .on_click(cx.listener(|s, _, _, cx| s.send(UiCommand::Retry, cx))),
            )
            .child(
                IconButton::element("settings", IconName::Settings, "Settings")
                    .size(px(32.))
                    .occlude()
                    .selected(settings_active)
                    .when(settings_active, |b| {
                        b.bg(crate::theme::SOFT_HOVER.opacity(0.66))
                            .text_color(tokens.text)
                            .tooltip("Settings — current page")
                    })
                    .when(failed, |b| b.disabled(true).tooltip(DISABLED_REASON))
                    .on_click(
                        cx.listener(|s, _, _, cx| s.send(UiCommand::NavKey("settings".into()), cx)),
                    ),
            )
            .child(self.account_control(failed, window, cx))
            .child(
                div()
                    .w(px(1.))
                    .h(px(20.))
                    .flex_shrink_0()
                    .bg(tokens.divider),
            )
            .child(self.window_controls(window))
    }

    fn account_control(
        &self,
        failed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = &self.tokens;
        if !self.signed_in {
            return Button::element("signin", "Sign in")
                .primary()
                .occlude()
                .h(px(30.))
                .mx(px(4.))
                .mr(px(10.))
                .when(failed, |b| b.disabled(true).tooltip(DISABLED_REASON))
                .on_click(cx.listener(|s, _, _, cx| s.send(UiCommand::SignIn, cx)))
                .into_any_element();
        }
        let opener = window
            .use_keyed_state("account-menu-focus", cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let open = self
            .popup
            .as_ref()
            .is_some_and(|p| p.read(cx).restore == opener);
        let (accent, on_accent, background) = (t.accent, t.on_accent, t.background);
        let focus = t.focus;
        let this = cx.entity().downgrade();
        let expand = opener.clone();
        crate::components::disclosure(
            gpui_kit::base::Button::new("account")
                .track_focus(&opener)
                .accessibility_label("Account")
                .aria_description("Signed in to YouTube Music")
                .disabled(failed)
                .when(failed, |b| b.aria_description(DISABLED_REASON))
                .occlude()
                .size(px(30.))
                .ml(px(4.))
                .mr(px(10.))
                .flex_shrink_0()
                .rounded_full()
                .bg(accent)
                .text_color(on_accent)
                .border_2()
                .border_color(if open { background } else { accent })
                .focus_visible(move |s| s.border_color(focus))
                .child(gpui_kit::component::Icon::new(IconName::User).with_size(px(16.)))
                .on_click(
                    cx.listener(move |s, _, w, cx| s.open_account_menu(opener.clone(), w, cx)),
                ),
            open,
            move |expanded, w, cx| {
                if expanded {
                    let _ = this.update(cx, |s, cx| s.open_account_menu(expand.clone(), w, cx));
                }
            },
        )
        .into_any_element()
    }

    fn open_account_menu(&mut self, opener: FocusHandle, w: &mut Window, cx: &mut Context<Self>) {
        if self.failed.is_some() || self.popup.is_some() {
            return;
        }
        let (width, title_right) = (f32::from(w.viewport_size().width), 150.);
        self.popup(
            "Account",
            &["Account settings", "Sign out"],
            false,
            vec![None, Some(UiCommand::SignOut)],
            opener,
            w,
            cx,
        );
        let popup = self.popup.clone().unwrap();
        popup.update(cx, |p, _| {
            p.subtitle = "Signed in to YouTube Music".into();
            p.anchor = Some(point(px(width - title_right - 260.), px(TITLE_BAR + 4.)));
        });
        // "Account settings" opens Settings on its Account category.
        self.popup_subscription = Some(cx.subscribe(&popup, |s, _, Dismiss(choice), cx| {
            match choice {
                Some(0) => {
                    s.leave_shortcuts(cx);
                    s.settings_category = 0;
                    s.settings_scroll.set_offset(point(px(0.), px(0.)));
                    s.send(UiCommand::NavKey("settings".into()), cx);
                }
                Some(1) => s.send(UiCommand::SignOut, cx),
                _ => {}
            }
            s.popup = None;
            s.popup_subscription = None;
            cx.notify();
        }));
    }

    fn window_controls(&self, window: &Window) -> Div {
        let t = &self.tokens;
        let maximized = window.is_maximized();
        let mut controls = div().flex().flex_shrink_0().h_full();
        for (id, icon, label, area, command) in [
            (
                "window-minimize",
                IconName::WindowMinimize,
                "Minimize",
                WindowControlArea::Min,
                Chrome::Minimize,
            ),
            (
                "window-maximize",
                if maximized {
                    IconName::WindowRestore
                } else {
                    IconName::WindowMaximize
                },
                if maximized { "Restore" } else { "Maximize" },
                WindowControlArea::Max,
                Chrome::Maximize,
            ),
            (
                "window-close",
                IconName::WindowClose,
                "Close",
                WindowControlArea::Close,
                Chrome::Close,
            ),
        ] {
            let close = command == Chrome::Close;
            let (hover, pressed) = if close {
                (rgb(0xc42b1c).into(), rgb(0xb22a1b).into())
            } else {
                (t.hover, t.pressed)
            };
            let focus = t.focus;
            controls = controls.child(
                gpui_kit::base::Button::new(id)
                    .accessibility_label(label)
                    // Not a Tab stop, as with the system caption buttons; UIA Invoke still works.
                    .tab_stop(false)
                    .occlude()
                    .window_control_area(area)
                    .w(px(46.))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_2()
                    .border_color(transparent_black())
                    .text_color(t.secondary)
                    .hover(move |s| {
                        let s = s.bg(hover);
                        if close {
                            s.text_color(gpui_kit::white())
                        } else {
                            s
                        }
                    })
                    .active(move |s| s.bg(pressed))
                    .focus_visible(move |s| s.border_color(focus))
                    .child(gpui_kit::component::Icon::new(icon).with_size(px(16.)))
                    .on_click(move |_, w, _| chrome(command, w)),
            );
        }
        controls
    }

    fn top_bar_history(
        &self,
        compact: bool,
        failed: bool,
        gap: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut controls = div().flex().flex_shrink_0().gap(px(gap));
        if !compact {
            for (id, icon, label, available, command) in [
                (
                    "back",
                    IconName::ChevronLeft,
                    if self.back {
                        "Back"
                    } else {
                        "Back — no previous page"
                    },
                    self.back,
                    UiCommand::Back,
                ),
                (
                    "forward",
                    IconName::ChevronRight,
                    if self.forward {
                        "Forward"
                    } else {
                        "Forward — no next page"
                    },
                    self.forward,
                    UiCommand::Forward,
                ),
            ] {
                controls = controls.child(
                    IconButton::element(id, icon, label)
                        .size(px(32.))
                        .occlude()
                        .disabled(!available)
                        .when(failed, |b| b.disabled(true).tooltip(DISABLED_REASON))
                        .on_click(cx.listener(move |s, _, _, cx| s.send(command.clone(), cx))),
                );
            }
        }
        let opener = window
            .use_keyed_state("top-bar-menu-focus", cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let (icon, label) = if compact {
            (IconName::Ellipsis, "Navigation options")
        } else {
            (IconName::List, "Pinned playlists")
        };
        let has_options = !self.pinned.is_empty() || compact && (self.back || self.forward);
        if !has_options {
            return controls;
        }
        controls.child(
            IconButton::element("top-bar-menu", icon, label)
                .size(px(32.))
                .occlude()
                .track_focus(&opener)
                .when(failed, |b| b.disabled(true).tooltip(DISABLED_REASON))
                .on_click(cx.listener(move |s, _, w, cx| {
                    s.open_top_bar_menu(compact, label, opener.clone(), w, cx)
                })),
        )
    }

    fn open_top_bar_menu(
        &mut self,
        compact: bool,
        title: &str,
        opener: FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.failed.is_some() || self.popup.is_some() {
            return;
        }
        let mut history = Vec::new();
        if compact && self.back {
            history.push(("Back", UiCommand::Back));
        }
        if compact && self.forward {
            history.push(("Forward", UiCommand::Forward));
        }
        let labels: Vec<_> = history
            .iter()
            .map(|(label, _)| *label)
            .chain(self.pinned.iter().map(|pin| pin.title.as_str()))
            .collect();
        if labels.is_empty() {
            return;
        }
        let mut tokens = self.tokens.clone();
        tokens.control = 40.;
        let popup = cx.new(|cx| Popup::new(title, &labels, false, opener, tokens, window, cx));
        let pins: Vec<_> = self.pinned.iter().map(|pin| pin.id.clone()).collect();
        self.menu_target = None;
        self.pending_focus = false;
        self.popup_subscription = Some(cx.subscribe(&popup, move |s, _, Dismiss(choice), cx| {
            if let Some(i) = choice {
                match history.get(*i).map(|(_, command)| command) {
                    Some(UiCommand::Back) if s.back => s.send(UiCommand::Back, cx),
                    Some(UiCommand::Forward) if s.forward => s.send(UiCommand::Forward, cx),
                    None => {
                        // Pins can be reordered while the menu is open.
                        if let Some(id) = pins.get(*i - history.len())
                            && let Some(index) = s.pinned.iter().position(|pin| pin.id == *id)
                        {
                            s.send(UiCommand::OpenPinned(index), cx);
                        }
                    }
                    _ => {}
                }
            }
            s.popup = None;
            s.popup_subscription = None;
            cx.notify();
        }));
        self.popup = Some(popup);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::{regressions::setup, settings::tests::click},
        *,
    };
    use core::prelude::v1::test;
    use gpui_kit::base::test_support::find;
    use gpui_kit::{Modifiers, VisualTestContext};
    use ytm_app_runtime::{appearance::AppearanceView, settings::Density};

    #[gpui_kit::test]
    fn top_bar_controls_fit_at_minimum_width_with_scaled_text(cx: &mut TestAppContext) {
        let (view, cx, _, _rt) = setup(cx);
        cx.simulate_resize(size(px(900.), px(600.)));
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                let appearance = AppearanceSettings {
                    text_scale: 120,
                    density: Density::Compact,
                    ..Default::default()
                };
                s.apply(UiUpdate::Appearance(AppearanceView::from(&appearance)), cx);
                s.back = true;
            });
        });
        cx.update(|w, _| {
            // Left to right without overlap, every control inside the 48 px strip.
            let mut right = px(0.);
            for id in [
                "top-bar-menu",
                "home",
                "library",
                "dj",
                "stats",
                "search-field",
                "retry",
                "settings",
                "signin",
                "window-minimize",
                "window-maximize",
                "window-close",
            ] {
                let bounds = find(w, &[], &id.into())
                    .unwrap_or_else(|| panic!("missing {id}"))
                    .bounds();
                assert!(
                    bounds.left() >= right && bounds.right() <= px(900.),
                    "{id}: {bounds:?}"
                );
                assert!(
                    bounds.size.height >= px(30.) && bounds.bottom() <= px(TITLE_BAR),
                    "{id}: {bounds:?}"
                );
                right = bounds.right();
            }
            let close = find(w, &[], &"window-close".into()).unwrap();
            assert_eq!(close.label(), Some("Close"));
            // Full strip height above the 1 px hairline.
            assert_eq!(close.bounds().size, size(px(46.), px(TITLE_BAR - 1.)));
            assert_eq!(close.bounds().right(), px(900.));
        });
    }

    /// Where Windows asks "what is under the cursor" (WM_NCHITTEST): empty strip → caption
    /// (drag, double-click maximize, Alt+Space), caption buttons → their HT codes (snap
    /// layouts need HTMAXBUTTON), interactive controls → client.
    #[gpui_kit::test]
    fn title_bar_hit_test_regions(cx: &mut TestAppContext) {
        let (_view, cx, _, _rt) = setup(cx);
        cx.simulate_resize(size(px(1280.), px(800.)));
        // WM_NCHITTEST carries its own point and can arrive before GPUI sees a mouse move there.
        let at = |cx: &mut VisualTestContext, position: Point<Pixels>| {
            cx.update(|w, _| w.simulate_window_control_hit_test(position))
        };
        let center = |cx: &mut VisualTestContext, id: &'static str| {
            cx.update(|w, _| find(w, &[], &id.into()).unwrap().bounds().center())
        };
        let search = cx.update(|w, _| find(w, &[], &"search-field".into()).unwrap().bounds());
        // Empty strip between the search field and the window buttons.
        assert_eq!(
            at(cx, point(search.right() + px(8.), px(24.))),
            Some(WindowControlArea::Drag)
        );
        for (id, area) in [
            ("window-minimize", Some(WindowControlArea::Min)),
            ("window-maximize", Some(WindowControlArea::Max)),
            ("window-close", Some(WindowControlArea::Close)),
            ("home", None),
            ("search-field", None),
            ("settings", None),
            ("signin", None),
        ] {
            let position = center(cx, id);
            assert_eq!(at(cx, position), area, "{id}");
        }
        // Content below the strip is never caption.
        assert_eq!(at(cx, point(px(640.), px(TITLE_BAR + 40.))), None);
        // The last mouse position must not leak into a hit test elsewhere (snap layouts on Max).
        let (close, max) = (center(cx, "window-close"), center(cx, "window-maximize"));
        cx.simulate_mouse_move(close, None, Modifiers::default());
        assert_eq!(at(cx, max), Some(WindowControlArea::Max));
        assert_eq!(at(cx, close), Some(WindowControlArea::Close));
        cx.simulate_mouse_move(max, None, Modifiers::default());
        assert_eq!(at(cx, close), Some(WindowControlArea::Close));
        assert_eq!(at(cx, point(px(640.), px(TITLE_BAR + 40.))), None);
    }

    #[gpui_kit::test]
    fn account_menu_signed_in_and_sign_in_pill_signed_out(cx: &mut TestAppContext) {
        let (view, cx, commands, _rt) = setup(cx);
        cx.simulate_resize(size(px(1280.), px(800.)));
        cx.update(|w, _| {
            let pill = find(w, &[], &"signin".into()).unwrap();
            assert_eq!(pill.label(), Some("Sign in"));
            assert!(find(w, &[], &"account".into()).is_none());
        });
        click(cx, "signin");
        assert_eq!(commands.pop(), Some(UiCommand::SignIn));
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                s.signed_in = true;
                cx.notify();
            })
        });
        cx.update(|w, _| {
            assert!(find(w, &[], &"signin".into()).is_none());
            let avatar = find(w, &[], &"account".into()).unwrap();
            assert_eq!(avatar.label(), Some("Account"));
            assert_eq!(avatar.expanded(), Some(false));
        });
        let open = |cx: &mut VisualTestContext| {
            click(cx, "account");
            cx.update(|w, cx| {
                let popup = view.read(cx).popup.clone().expect("account menu");
                assert_eq!(popup.read(cx).subtitle, "Signed in to YouTube Music");
                assert_eq!(
                    find(w, &[], &("popup-choice", 0usize).into())
                        .unwrap()
                        .label(),
                    Some("Account settings")
                );
                assert_eq!(
                    find(w, &[], &("popup-choice", 1usize).into())
                        .unwrap()
                        .label(),
                    Some("Sign out")
                );
            });
        };
        open(cx);
        click(cx, ("popup-choice", 1usize));
        assert_eq!(commands.pop(), Some(UiCommand::SignOut));
        assert_eq!(commands.pop(), None);
        cx.update(|_, cx| {
            view.update(cx, |s, _| s.settings_category = 4);
        });
        open(cx);
        click(cx, ("popup-choice", 0usize));
        assert_eq!(commands.pop(), Some(UiCommand::NavKey("settings".into())));
        assert_eq!(commands.pop(), None);
        cx.update(|_, cx| {
            let s = view.read(cx);
            assert!(s.popup.is_none());
            assert_eq!(
                s.settings_category, 0,
                "Account settings opens the Account section"
            );
        });
    }

    /// VR-R1-003: the header divider is a surface child too; End/Up/Down in an overflowing menu
    /// must keep the focused row inside the visible surface.
    #[gpui_kit::test]
    fn keyboard_focus_stays_visible_in_an_overflowing_menu(cx: &mut TestAppContext) {
        use super::super::regressions::full_key;
        let (view, cx, _, _rt) = setup(cx);
        cx.simulate_resize(size(px(1120.), px(620.)));
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                s.pinned = (1..=50)
                    .map(|i| ytm_app_runtime::settings::Pinned {
                        id: format!("pin{i}"),
                        title: format!("Audit pin {i}"),
                        thumbnail: None,
                    })
                    .collect();
                cx.notify();
            })
        });
        click(cx, "top-bar-menu");
        let visible = |cx: &mut VisualTestContext, i: usize| {
            cx.update(|w, _| {
                let surface = find(w, &[], &"popup-surface".into()).unwrap().bounds();
                let row = find(w, &[], &("popup-choice", i).into()).unwrap().bounds();
                assert!(
                    row.top() >= surface.top() && row.bottom() <= surface.bottom(),
                    "choice {i} {row:?} outside {surface:?}"
                );
            })
        };
        full_key(cx, "end");
        visible(cx, 49);
        full_key(cx, "up");
        visible(cx, 48);
        full_key(cx, "home");
        visible(cx, 0);
        full_key(cx, "up");
        visible(cx, 49);
        full_key(cx, "down");
        visible(cx, 0);
    }
}
