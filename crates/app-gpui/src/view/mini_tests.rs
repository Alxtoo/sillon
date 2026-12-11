//! P11.6b: full <-> mini switching goes through the shared model; one player window at a time.
use super::{UiCommand, UiUpdate, View, regressions::setup, settings::tests::click};
use gpui_kit::{AnyWindowHandle, Entity, TestAppContext, VisualTestContext, Window};
use std::{cell::Cell, cell::RefCell, collections::HashMap, rc::Rc};
use windows::Win32::Foundation::HWND;
use ytm_app_runtime::mini_player::Position;
use ytm_app_runtime::shortcuts::Action;

/// Records native visibility per window instead of calling Win32; an unusable window has no
/// handle, as a destroyed or never-realised native window.
struct Fake {
    main: isize,
    visible: RefCell<HashMap<isize, bool>>,
    main_unusable: Cell<bool>,
    mini_unusable: Cell<bool>,
}
fn id(h: AnyWindowHandle) -> isize {
    h.window_id().as_u64() as isize
}
impl crate::mini::Native for Fake {
    fn handle(&self, w: &Window) -> Option<(HWND, f32)> {
        let id = id(w.window_handle());
        let unusable = if id == self.main {
            &self.main_unusable
        } else {
            &self.mini_unusable
        };
        (!unusable.get()).then_some((HWND(id as *mut _), 1.))
    }
    fn reveal(&self, hwnd: HWND, _: f32, _: bool, _: Option<&Position>) {
        self.visible.borrow_mut().insert(hwnd.0 as isize, true);
    }
    fn hide(&self, hwnd: HWND) {
        self.visible.borrow_mut().insert(hwnd.0 as isize, false);
    }
}
impl Fake {
    /// Natively shown: a window this fake never touched keeps its initial (shown) state.
    fn shown(&self, h: AnyWindowHandle) -> bool {
        self.visible.borrow().get(&id(h)).copied().unwrap_or(true)
    }
}
fn install(view: &Entity<View>, cx: &mut VisualTestContext) -> Rc<Fake> {
    let main = cx.update(|_, cx| view.read(cx).main_window);
    let fake = Rc::new(Fake {
        main: id(main),
        visible: Default::default(),
        main_unusable: Cell::new(false),
        mini_unusable: Cell::new(false),
    });
    let native = fake.clone();
    cx.update(|_, cx| view.update(cx, |s, _| s.native = native));
    fake
}
fn switch(view: &Entity<View>, mini: bool, revision: u64, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::MiniPlayerMode { mini, revision }, cx)
        })
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn mini_switching_uses_the_model_and_keeps_one_player_window(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    let fake = install(&view, cx);
    let main = cx.update(|_, cx| view.read(cx).main_window);
    let windows = |cx: &mut VisualTestContext| cx.update(|_, cx| cx.windows().len());
    // The header button and the shortcut only ask the shared model; neither opens a window.
    click(cx, "player-options");
    click(cx, "options-mini");
    cx.run_until_parked();
    assert_eq!(commands.pop(), Some(UiCommand::ToggleMiniPlayer));
    cx.update(|w, cx| view.update(cx, |s, cx| s.global_shortcut(Action::Mini, true, w, cx)));
    cx.run_until_parked();
    assert_eq!(commands.pop(), Some(UiCommand::Shortcut(Action::Mini)));
    assert_eq!(windows(cx), 1);
    for (mini, revision) in [(true, 1), (true, 2), (false, 3), (false, 4), (true, 5)] {
        switch(&view, mini, revision, cx);
        // Repeated updates are idempotent: exactly one player window is shown.
        assert_eq!(windows(cx), 1 + usize::from(mini), "revision {revision}");
        cx.update(|_, cx| {
            let s = view.read(cx);
            assert_eq!(s.mini.is_some(), mini, "revision {revision}");
            assert_eq!(s.main_hidden, mini, "revision {revision}");
            assert_eq!(fake.shown(main), !mini, "native main, revision {revision}");
            if let Some(h) = s.mini {
                assert!(fake.shown(h), "native mini, revision {revision}");
            }
        });
    }
    assert_eq!(
        commands.pop(),
        None,
        "no failure reported for successful switches"
    );
}

#[gpui_kit::test]
fn failed_mini_open_keeps_main_visible_and_reports_actual_mode(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    let fake = install(&view, cx);
    cx.update(|_, cx| {
        crate::mini::set_mode_with(
            view.clone(),
            true,
            7,
            |_, _| Err(anyhow::anyhow!("synthetic open failure")),
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(
        commands.pop(),
        Some(UiCommand::MiniPlayerModeFailed {
            revision: 7,
            actual: false
        })
    );
    cx.update(|_, cx| {
        assert_eq!(cx.windows().len(), 1);
        let s = view.read(cx);
        assert!(s.mini.is_none() && !s.main_hidden);
        assert!(fake.shown(s.main_window));
    });
}

/// R1-002: an unusable destination cancels the switch in either direction.
#[gpui_kit::test]
fn unusable_destination_keeps_the_source_and_reports_actual_mode(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    // Production Win32 path: GPUI test windows have no HWND, so the opened mini is unusable.
    cx.update(|_, cx| crate::mini::set_mode(view.clone(), true, 17, cx));
    cx.run_until_parked();
    assert_eq!(
        commands.pop(),
        Some(UiCommand::MiniPlayerModeFailed {
            revision: 17,
            actual: false
        }),
        "a missing destination HWND must not be acknowledged as mini mode"
    );
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.mini.is_none() && !s.main_hidden);
        assert_eq!(cx.windows().len(), 1, "the unusable mini window is removed");
    });

    // mini -> full while the main window cannot be shown: the visible mini stays.
    let fake = install(&view, cx);
    let main = cx.update(|_, cx| view.read(cx).main_window);
    switch(&view, true, 18, cx);
    let mini = cx.update(|_, cx| view.read(cx).mini).unwrap();
    fake.main_unusable.set(true);
    switch(&view, false, 19, cx);
    assert_eq!(
        commands.pop(),
        Some(UiCommand::MiniPlayerModeFailed {
            revision: 19,
            actual: true
        })
    );
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(s.mini, Some(mini));
        assert!(s.main_hidden);
        assert_eq!(cx.windows().len(), 2);
    });
    assert!(fake.shown(mini) && !fake.shown(main));

    // full -> mini while the opened mini cannot be shown: main is never hidden.
    fake.main_unusable.set(false);
    switch(&view, false, 20, cx);
    assert!(fake.shown(main));
    // The next mini window is unusable as soon as it opens.
    fake.mini_unusable.set(true);
    switch(&view, true, 21, cx);
    assert_eq!(
        commands.pop(),
        Some(UiCommand::MiniPlayerModeFailed {
            revision: 21,
            actual: false
        })
    );
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.mini.is_none() && !s.main_hidden);
        assert_eq!(cx.windows().len(), 1);
    });
    assert!(fake.shown(main));
}

/// R1-001: the user's local bindings also work in the visible mini window.
#[gpui_kit::test]
fn mini_toggle_shortcut_works_in_both_player_windows(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    install(&view, cx);
    cx.update(|_, cx| assert!(!view.read(cx).shortcuts.global_enabled));
    cx.simulate_keystrokes("ctrl-shift-m");
    assert_eq!(
        commands.pop(),
        Some(UiCommand::Shortcut(Action::Mini)),
        "full -> mini"
    );
    switch(&view, true, 1, cx);
    let handle = cx.update(|_, cx| view.read(cx).mini).unwrap();
    let mut mini = VisualTestContext::from_window(handle, cx);
    mini.simulate_keystrokes("ctrl-shift-m");
    mini.run_until_parked();
    assert_eq!(
        commands.pop(),
        Some(UiCommand::Shortcut(Action::Mini)),
        "mini -> full"
    );
    // Other mini actions use the same bindings; full-window-only actions stay inert.
    mini.simulate_keystrokes("ctrl-right");
    assert_eq!(commands.pop(), Some(UiCommand::Shortcut(Action::Next)));
    mini.simulate_keystrokes("ctrl-l");
    assert_eq!(commands.pop(), None, "Search is not a mini action");
}

#[gpui_kit::test]
fn mini_expand_asks_the_model_to_return_to_full(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    install(&view, cx);
    switch(&view, true, 1, cx);
    let handle = cx.update(|_, cx| view.read(cx).mini).unwrap();
    let mut mini = VisualTestContext::from_window(handle, cx);
    click(&mut mini, "mini-expand");
    assert_eq!(commands.pop(), Some(UiCommand::ExpandMiniPlayer));
}

/// R2-001: Slint mini-player.slint fixed keys, right after mini opens (root focused).
#[gpui_kit::test]
fn mini_fixed_keys_match_slint(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    install(&view, cx);
    cx.update(|_, cx| {
        view.update(cx, |s, _| {
            s.now = ytm_app_runtime::vm::player::NowPlayingView {
                has_track: true,
                video_id: "synthetic-track".into(),
                position: 30.,
                duration: 180.,
                ..Default::default()
            };
        })
    });
    switch(&view, true, 1, cx);
    let handle = cx.update(|_, cx| view.read(cx).mini).unwrap();
    let mut mini = VisualTestContext::from_window(handle, cx);
    let mut observed = Vec::new();
    for key in [
        "space",
        "escape",
        "right",
        "left",
        "left",
        "shift-left",
        "alt-left",
    ] {
        mini.simulate_keystrokes(key);
        mini.run_until_parked();
        observed.push((key, commands.pop()));
        assert_eq!(commands.pop(), None, "{key} must not dispatch twice");
    }
    assert_eq!(
        observed,
        vec![
            ("space", Some(UiCommand::TogglePause)),
            ("escape", Some(UiCommand::ExpandMiniPlayer)),
            ("right", Some(UiCommand::Seek(35.))),
            ("left", Some(UiCommand::Seek(30.))),
            ("left", Some(UiCommand::Seek(25.))),
            ("shift-left", Some(UiCommand::Shortcut(Action::SeekBack))),
            ("alt-left", None),
        ]
    );
    // Seeking clamps to the track and needs one.
    let at = |position| UiUpdate::Position {
        position,
        elapsed: String::new(),
    };
    cx.update(|_, cx| view.update(cx, |s, cx| s.apply(at(178.), cx)));
    mini.simulate_keystrokes("right");
    assert_eq!(commands.pop(), Some(UiCommand::Seek(180.)));
    cx.update(|_, cx| view.update(cx, |s, _| s.now.has_track = false));
    mini.simulate_keystrokes("right");
    assert_eq!(commands.pop(), None);
}

/// R2-002: a mailbox batch applies every update in one View update; the latest request wins.
#[gpui_kit::test]
fn queued_switches_preserve_the_latest_requested_mode(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    let fake = install(&view, cx);
    let batch = |cx: &mut VisualTestContext, updates: &[(bool, u64)]| {
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                for &(mini, revision) in updates {
                    s.apply(UiUpdate::MiniPlayerMode { mini, revision }, cx);
                }
            })
        });
        cx.run_until_parked();
    };
    let state = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let s = view.read(cx);
            let mini = s.mini.is_some_and(|h| fake.shown(h));
            (
                s.main_hidden,
                mini,
                fake.shown(s.main_window),
                cx.windows().len(),
            )
        })
    };
    batch(cx, &[(true, 1), (false, 2), (true, 3)]);
    assert_eq!(state(cx), (true, true, false, 2));
    batch(cx, &[(false, 4), (true, 5), (false, 6)]);
    assert_eq!(state(cx), (false, false, true, 1));
    assert_eq!(commands.pop(), None, "no native transition failed");
}

/// R2-003: Slint `failed_expand_recovers_visible_or_hidden_mini_source`.
#[gpui_kit::test]
fn failed_expand_recovers_a_hidden_mini_source(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    let fake = install(&view, cx);
    switch(&view, true, 1, cx);
    let main = cx.update(|_, cx| view.read(cx).main_window);
    let mini = cx.update(|_, cx| view.read(cx).mini).unwrap();
    // As closing mini to a working tray: both native windows are hidden.
    fake.visible.borrow_mut().insert(id(mini), false);
    fake.main_unusable.set(true);
    switch(&view, false, 2, cx);
    assert_eq!(
        commands.pop(),
        Some(UiCommand::MiniPlayerModeFailed {
            revision: 2,
            actual: true
        })
    );
    assert!(fake.shown(mini) && !fake.shown(main));
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.main_hidden && s.mini == Some(mini));
    });
}

/// R3-001: Slint mini buttons have `space-activates: false`, so Space toggles playback even
/// over a focused Expand; Enter still activates it.
#[gpui_kit::test]
fn space_over_focused_mini_button_toggles_playback(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    install(&view, cx);
    switch(&view, true, 1, cx);
    let handle = cx.update(|_, cx| view.read(cx).mini).unwrap();
    let mut mini = VisualTestContext::from_window(handle, cx);
    let expand_focused = |cx: &mut VisualTestContext| {
        cx.update(|w, _| {
            gpui_kit::base::test_support::find(w, &[], &gpui_kit::ElementId::from("mini-expand"))
                .unwrap()
                .focused()
                == Some(true)
        })
    };
    for _ in 0..4 {
        mini.update(|w, cx| w.focus_next(cx));
        mini.run_until_parked();
        if expand_focused(&mut mini) {
            break;
        }
    }
    assert!(expand_focused(&mut mini), "Expand has focus");
    super::regressions::full_key(&mut mini, "enter");
    assert_eq!(commands.pop(), Some(UiCommand::ExpandMiniPlayer));
    super::regressions::full_key(&mut mini, "space");
    assert_eq!(commands.pop(), Some(UiCommand::TogglePause));
    assert_eq!(commands.pop(), None);
}

/// P117C-R3-002: Slint Options has `space-activates: true` and Keep on top is a `Switch`, so
/// a focused one owns Space (no `TogglePause`); Enter keeps working; elsewhere Space toggles.
#[gpui_kit::test]
fn space_over_focused_mini_options_opens_the_panel(cx: &mut TestAppContext) {
    use gpui_kit::base::test_support::find;
    let (view, cx, commands, _rt) = setup(cx);
    install(&view, cx);
    switch(&view, true, 1, cx);
    let handle = cx.update(|_, cx| view.read(cx).mini).unwrap();
    let mut mini = VisualTestContext::from_window(handle, cx);
    mini.run_until_parked();
    let focused = |cx: &mut VisualTestContext, id: &'static str| {
        cx.update(|w, _| find(w, &[], &id.into()).is_some_and(|n| n.focused() == Some(true)))
    };
    let open = |cx: &mut VisualTestContext| {
        cx.update(|w, _| find(w, &[], &"mini-on-top".into()).is_some())
    };
    let tab_to = |cx: &mut VisualTestContext, id: &'static str| {
        for _ in 0..10 {
            if focused(cx, id) {
                return;
            }
            super::regressions::full_key(cx, "tab");
            cx.run_until_parked();
        }
        assert!(focused(cx, id), "Tab reaches {id}");
    };
    let press = |cx: &mut VisualTestContext, key: &str| {
        super::regressions::full_key(cx, key);
        cx.run_until_parked();
    };
    tab_to(&mut mini, "mini-options");
    press(&mut mini, "enter");
    assert!(open(&mut mini), "Enter opens");
    press(&mut mini, "enter");
    assert!(!open(&mut mini), "Enter closes");
    press(&mut mini, "space");
    assert!(open(&mut mini), "Space opens");
    assert_eq!(commands.pop(), None);
    press(&mut mini, "space");
    assert!(!open(&mut mini), "Space closes");
    assert_eq!(commands.pop(), None);
    // Slint `Switch`: Space on the focused Keep on top toggles it (and closes the panel).
    press(&mut mini, "space");
    tab_to(&mut mini, "mini-on-top");
    press(&mut mini, "space");
    assert_eq!(commands.pop(), Some(UiCommand::MiniPlayerOnTop(false)));
    assert_eq!(commands.pop(), None);
    assert!(!open(&mut mini));
    // P117C-R4-001: as Slint's popup, focus returns to Options, so real keys keep working:
    // Tab moves on, plain Space elsewhere toggles playback, Escape expands.
    assert!(
        focused(&mut mini, "mini-options"),
        "focus returns to Options"
    );
    tab_to(&mut mini, "mini-pause");
    press(&mut mini, "space");
    assert_eq!(commands.pop(), Some(UiCommand::TogglePause));
    assert_eq!(commands.pop(), None);
    // Enter on the focused Keep on top also returns focus.
    tab_to(&mut mini, "mini-options");
    press(&mut mini, "enter");
    tab_to(&mut mini, "mini-on-top");
    press(&mut mini, "enter");
    assert_eq!(commands.pop(), Some(UiCommand::MiniPlayerOnTop(false)));
    assert!(!open(&mut mini));
    assert!(
        focused(&mut mini, "mini-options"),
        "Enter dismissal returns focus"
    );
    // P117C-R5-001: a click on Options while Keep on top has focus closes the same way.
    press(&mut mini, "space");
    tab_to(&mut mini, "mini-on-top");
    click(&mut mini, "mini-options");
    mini.run_until_parked();
    assert!(!open(&mut mini));
    assert!(
        focused(&mut mini, "mini-options"),
        "Options click returns focus"
    );
    assert_eq!(commands.pop(), None);
    tab_to(&mut mini, "mini-pause");
    press(&mut mini, "space");
    assert_eq!(commands.pop(), Some(UiCommand::TogglePause));
    press(&mut mini, "escape");
    assert_eq!(commands.pop(), Some(UiCommand::ExpandMiniPlayer));
    assert_eq!(commands.pop(), None);
}

/// R3-002: a same-track metadata update keeps the pending mini seek, as Slint's in-out
/// mini `position`; a real position update resynchronises it.
#[gpui_kit::test]
fn metadata_update_preserves_pending_mini_seek(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    install(&view, cx);
    let mut now = ytm_app_runtime::vm::player::NowPlayingView {
        has_track: true,
        video_id: "synthetic-track".into(),
        position: 30.,
        duration: 180.,
        ..Default::default()
    };
    cx.update(|_, cx| view.update(cx, |s, cx| s.apply(UiUpdate::Now(now.clone()), cx)));
    switch(&view, true, 1, cx);
    let handle = cx.update(|_, cx| view.read(cx).mini).unwrap();
    let mut mini = VisualTestContext::from_window(handle, cx);
    mini.simulate_keystrokes("right");
    assert_eq!(commands.pop(), Some(UiCommand::Seek(35.)));
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::Toast(Some("Unrelated notification".into())), cx)
        })
    });
    mini.simulate_keystrokes("right");
    assert_eq!(commands.pop(), Some(UiCommand::Seek(40.)));
    now.liked = true;
    cx.update(|_, cx| view.update(cx, |s, cx| s.apply(UiUpdate::Now(now.clone()), cx)));
    mini.simulate_keystrokes("left");
    assert_eq!(commands.pop(), Some(UiCommand::Seek(35.)));
    // A real position update (even unchanged) resyncs, as do track changes.
    let at = UiUpdate::Position {
        position: 30.,
        elapsed: String::new(),
    };
    cx.update(|_, cx| view.update(cx, |s, cx| s.apply(at, cx)));
    mini.simulate_keystrokes("left");
    assert_eq!(commands.pop(), Some(UiCommand::Seek(25.)));
    now.video_id = "other-track".into();
    now.position = 25.;
    cx.update(|_, cx| view.update(cx, |s, cx| s.apply(UiUpdate::Now(now), cx)));
    mini.simulate_keystrokes("right");
    assert_eq!(commands.pop(), Some(UiCommand::Seek(30.)));
    assert_eq!(commands.pop(), None);
}

/// P11.7c GAP-002: Slint mini controls, names, seek and Keep on top.
#[gpui_kit::test]
fn mini_controls_match_slint(cx: &mut TestAppContext) {
    use gpui_kit::base::test_support::find;
    let (view, cx, commands, _rt) = setup(cx);
    install(&view, cx);
    let now = ytm_app_runtime::vm::player::NowPlayingView {
        has_track: true,
        video_id: "synthetic-track".into(),
        title: "Synthetic title".into(),
        subtitle: "Synthetic artist".into(),
        playing: true,
        position: 30.,
        duration: 180.,
        elapsed: "0:30".into(),
        total: "3:00".into(),
        ..Default::default()
    };
    cx.update(|_, cx| view.update(cx, |s, cx| s.apply(UiUpdate::Now(now), cx)));
    switch(&view, true, 1, cx);
    let handle = cx.update(|_, cx| view.read(cx).mini).unwrap();
    let mut mini = VisualTestContext::from_window(handle, cx);
    mini.run_until_parked();
    let label = |mini: &mut VisualTestContext, id: &'static str| {
        mini.update(|w, _| find(w, &[], &id.into()).map(|n| n.label().map(str::to_owned)))
    };
    for (id, name, command) in [
        ("mini-prev", "Previous track", UiCommand::Previous),
        ("mini-pause", "Pause", UiCommand::TogglePause),
        ("mini-next", "Next track", UiCommand::Next),
        ("mini-like", "Like / unlike", UiCommand::LikeCurrent),
        ("mini-expand", "Expand", UiCommand::ExpandMiniPlayer),
    ] {
        assert_eq!(label(&mut mini, id), Some(Some(name.into())), "{id}");
        click(&mut mini, id);
        assert_eq!(commands.pop(), Some(command), "{id}");
    }
    // Position updates move the slider but never seek.
    let range = mini.update(|w, _| {
        let n = find(w, &[], &"range".into()).unwrap();
        assert_eq!(n.label(), Some("Playback position"));
        n.bounds()
    });
    for position in [31., 32., 33.] {
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                s.apply(
                    UiUpdate::Position {
                        position,
                        elapsed: String::new(),
                    },
                    cx,
                )
            })
        });
        mini.run_until_parked();
    }
    assert_eq!(commands.pop(), None);
    // Keyboard on the focused slider commits in seconds; arrows then step from it.
    mini.simulate_click(range.center(), gpui_kit::Modifiers::default());
    let clicked = commands.pop();
    assert!(matches!(clicked, Some(UiCommand::Seek(_))), "{clicked:?}");
    super::regressions::full_key(&mut mini, "end");
    assert_eq!(commands.pop(), Some(UiCommand::Seek(180.)));
    super::regressions::full_key(&mut mini, "left");
    assert_eq!(commands.pop(), Some(UiCommand::Seek(175.)));
    // Keep on top lives in the options panel and follows the saved setting.
    assert!(label(&mut mini, "mini-on-top").is_none());
    click(&mut mini, "mini-options");
    mini.run_until_parked();
    mini.update(|w, _| {
        let n = find(w, &[], &"mini-options".into()).unwrap();
        assert_eq!(n.label(), Some("Mini player options"));
        assert_eq!(n.expanded(), Some(true));
    });
    assert_eq!(
        label(&mut mini, "mini-on-top"),
        Some(Some("Keep on top".into()))
    );
    click(&mut mini, "mini-on-top");
    assert_eq!(commands.pop(), Some(UiCommand::MiniPlayerOnTop(false)));
    mini.run_until_parked();
    assert!(label(&mut mini, "mini-on-top").is_none());
    // Runtime toasts show over the mini window until the runtime clears them.
    for text in [Some("Added to liked songs"), None] {
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                s.apply(UiUpdate::Toast(text.map(Into::into)), cx)
            })
        });
        mini.run_until_parked();
        assert_eq!(
            label(&mut mini, "mini-toast"),
            text.map(|t| Some(t.to_owned()))
        );
    }
    assert_eq!(commands.pop(), None);
}

/// Mini mode with a track whose artwork is `url`; returns the mini context, its 64 px size and
/// the artwork runtime. That runtime is never driven, so requests stay pending and no
/// completion wakes the deterministic test executor from another thread.
fn mini_with_art(
    view: &Entity<View>,
    url: &str,
    cx: &mut VisualTestContext,
) -> (VisualTestContext, u32, tokio::runtime::Runtime) {
    install(view, cx);
    let idle = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let images = std::sync::Arc::new(ytm_app_runtime::images::Images::new(
        ytm_app_runtime::images::HttpFetch::new(),
        None,
    ));
    let (artwork, _) = crate::artwork::Artwork::new(images, idle.handle().clone());
    cx.update(|_, cx| view.update(cx, |s, _| s.artwork = artwork));
    let now = ytm_app_runtime::vm::player::NowPlayingView {
        has_track: true,
        video_id: "synthetic-track".into(),
        title: "Synthetic title".into(),
        thumbnail: Some(url.into()),
        duration: 180.,
        ..Default::default()
    };
    cx.update(|_, cx| view.update(cx, |s, cx| s.apply(UiUpdate::Now(now), cx)));
    switch(view, true, 1, cx);
    let handle = cx.update(|_, cx| view.read(cx).mini).unwrap();
    let mut mini = VisualTestContext::from_window(handle, cx);
    mini.run_until_parked();
    let px = mini.update(|w, _| crate::artwork::pixels(64., w.scale_factor()));
    (mini, px, idle)
}

/// Applies `change`, then paints only the mini window and reads the view before effects flush:
/// GPUI's test platform would otherwise also paint the main window, which is hidden in mini
/// mode and paints nothing natively.
fn mini_frame_only<R>(
    mini: &mut VisualTestContext,
    view: &Entity<View>,
    change: impl FnOnce(&mut View, &mut gpui_kit::Context<View>),
    read: impl FnOnce(&View) -> R,
) -> R {
    mini.update(|w, cx| {
        view.update(cx, change);
        w.draw(cx).clear(cx);
        read(view.read(cx))
    })
}

#[gpui_kit::test]
fn mini_artwork_is_fetched_again_after_a_new_visit_or_account_change(cx: &mut TestAppContext) {
    // P117C-R1-001: `Artwork::clear` must not leave the unchanged mini pin unloaded.
    let (view, cx, _commands, _rt) = setup(cx);
    let url = "invalid:mini-art";
    let (mut mini, px, _idle) = mini_with_art(&view, url, cx);
    assert!(mini.update(|_, cx| view.read(cx).artwork.has(url, px)));
    // A new visit clears every entry; the same track's mini artwork is requested again.
    let has = mini_frame_only(
        &mut mini,
        &view,
        |s, cx| {
            let page =
                super::settings::tests::page(9, ytm_app_runtime::vm::model::PageKind::Settings);
            s.apply(UiUpdate::Page(page), cx);
            assert!(!s.artwork.has(url, px));
        },
        |s| s.artwork.has(url, px),
    );
    assert!(has, "new visit");
    // An account change and the same track again, delivered before the next paint.
    let now = mini.update(|_, cx| view.read(cx).now().clone());
    let has = mini_frame_only(
        &mut mini,
        &view,
        |s, cx| {
            s.account_changed(2, cx);
            s.playback_ready(2);
            s.apply(UiUpdate::Now(now), cx);
            assert!(!s.artwork.has(url, px));
        },
        |s| s.artwork.has(url, px),
    );
    assert!(has, "account change");
}

#[gpui_kit::test]
fn mini_accent_follows_the_track_artwork(cx: &mut TestAppContext) {
    // P117C-R1-004: From artwork resolves the accent from the mini's own 64 px variant,
    // without a main-window frame.
    let (view, cx, _commands, _rt) = setup(cx);
    cx.update(|_, cx| {
        view.update(cx, |s, _| {
            s.appearance.accent_source = ytm_app_runtime::settings::AccentSource::Artwork
        })
    });
    let (mut mini, px, _idle) = mini_with_art(&view, "invalid:cover-a", cx);
    let expected = |s: &View, rgb: Option<u32>| {
        crate::theme::Tokens::with_artwork(
            &s.appearance,
            ytm_app_runtime::appearance::system_reduced_motion(),
            rgb,
        )
        .accent
    };
    for (url, rgb) in [
        ("invalid:cover-a", Some(0x1f_a0_3c)),
        ("invalid:cover-b", Some(0xc0_30_80)),
        ("invalid:cover-c", None),
    ] {
        let (accent, want, fallback) = mini_frame_only(
            &mut mini,
            &view,
            |s, cx| {
                let mut now = s.now().clone();
                now.thumbnail = Some(url.into());
                s.apply(UiUpdate::Now(now), cx);
                // Only the mini variant completes: the hidden main window fetches nothing.
                s.artwork.seed_accent(url, px, rgb);
            },
            |s| (s.tokens.accent, expected(s, rgb), expected(s, None)),
        );
        assert_eq!(accent, want, "{url}");
        assert_eq!(rgb.is_none(), want == fallback, "{url}");
    }
}

#[gpui_kit::test]
fn mini_presents_feed_the_startup_guard(cx: &mut TestAppContext) {
    // P117C-R1-002: both player windows report to one guard.
    use crate::guard::{Clear, Presents, StartupGuard};
    use gpui_kit::PresentOutcome::{Failed, Presented, Skipped};
    let (view, cx, _commands, _rt) = setup(cx);
    for mini_only in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let guard = std::sync::Arc::new(std::sync::Mutex::new(
            StartupGuard::create(dir.path()).unwrap(),
        ));
        let (first, timer) = async_channel::bounded(1);
        let main = Presents {
            guard: guard.clone(),
            first,
        };
        cx.update(|_, cx| view.update(cx, |s, _| s.startup = Some(main.clone())));
        let mut mini = cx.update(|_, cx| crate::mini::present_observer(view.read(cx)));
        if mini_only {
            // Main hidden before its first frame; only mini presents. The clear timer starts.
            main.observe(&Skipped);
            mini(Presented);
            assert!(timer.try_recv().is_ok());
            assert_eq!(
                guard.lock().unwrap().settle_on_exit().unwrap(),
                Clear::Cleared
            );
            assert!(!dir.path().join("gpu_starting").exists());
        } else {
            // Main presents, mini fails within the interval, then an early close.
            main.observe(&Presented);
            mini(Failed("synthetic mini failure".into()));
            assert_eq!(
                guard.lock().unwrap().settle_on_exit().unwrap(),
                Clear::Failed
            );
            drop(guard);
            assert!(StartupGuard::create(dir.path()).is_err());
        }
    }
}
