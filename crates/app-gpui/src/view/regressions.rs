use super::{Arc, Commands, HttpFetch, Images, Item, Mailbox, UiCommand, View};
use gpui_kit::{AppContext, Entity, VisualTestContext};
use gpui_kit::{ElementId, Modifiers, TestAppContext, base::test_support::find};
pub(super) fn setup(
    cx: &mut TestAppContext,
) -> (
    Entity<View>,
    &mut VisualTestContext,
    Arc<Commands>,
    tokio::runtime::Runtime,
) {
    cx.update(gpui_kit::init);
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (cmd, _) = Commands::new();
    let cmd = Arc::new(cmd);
    let (mail, _) = Mailbox::new();
    let mut built = None;
    let (_root, cx) = cx.add_window_view(|w, cx| {
        let view = cx.new(|cx| {
            View::new(
                cmd.clone(),
                Arc::new(mail),
                Arc::new(Images::new(HttpFetch::new(), None)),
                rt.handle().clone(),
                1.,
                Default::default(),
                w,
                cx,
            )
        });
        built = Some(view.clone());
        gpui_kit::base::Root::new(view, w, cx)
    });
    let view = built.unwrap();
    (view, cx, cmd, rt)
}
#[gpui_kit::test]
fn audit_focus_survives_pointer_row_virtualization(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.items = Arc::new(
                (0..1500)
                    .map(|i| Item {
                        id: i.to_string(),
                        label: format!("Track {i}"),
                        target: Some((i, None)),
                        ..Default::default()
                    })
                    .collect(),
            );
            cx.notify();
        })
    });
    let bounds = cx.update(|w, _| find(w, &[], &ElementId::from("track:0")).unwrap().bounds());
    cx.simulate_click(bounds.center(), Modifiers::default());
    assert!(matches!(
        commands.pop(),
        Some(UiCommand::Activate { row: 0, .. })
    ));
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.scroll.scroll_to_reveal_item(1000);
            cx.notify();
        })
    });
    cx.update(|w, _| {
        assert!(
            find(w, &[], &ElementId::from("track:0")).is_none(),
            "control: original row recycled"
        )
    });
    cx.simulate_keystrokes("down enter");
    assert!(
        matches!(commands.pop(), Some(UiCommand::Activate { row: 1, .. })),
        "focus must remain on content after pointer-focused row is recycled"
    );
}
#[gpui_kit::test]
fn audit_focus_survives_removing_album_group(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.cards = Arc::new(vec![Item {
                id: "album".into(),
                label: "Album".into(),
                card: true,
                target: Some((0, Some(0))),
                ..Default::default()
            }]);
            s.items = Arc::new(vec![Item {
                id: "track".into(),
                label: "Track".into(),
                target: Some((1, None)),
                ..Default::default()
            }]);
            s.card_focus.focus(w, cx);
            cx.notify();
        })
    });
    cx.simulate_keystrokes("enter");
    assert!(matches!(
        commands.pop(),
        Some(UiCommand::Activate { card: Some(0), .. })
    ));
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.cards = Arc::default();
            cx.notify();
        })
    });
    cx.simulate_keystrokes("tab");
    cx.update(|w, cx| {
        let s = view.read(cx);
        println!(
            "after removed album group + Tab: focused={:?}, album_group_still_focused={}",
            w.focused(cx),
            s.card_focus.is_focused(w)
        );
        assert!(
            !s.card_focus.is_focused(w),
            "Tab must leave the removed group and recover a mounted target"
        );
    });
}
#[gpui_kit::test]
fn audit_pointer_album_exposes_selected_focus(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.cards = Arc::new(
                (0..1500)
                    .map(|i| Item {
                        id: i.to_string(),
                        label: format!("Album {i}"),
                        card: true,
                        target: Some((0, Some(i))),
                        ..Default::default()
                    })
                    .collect(),
            );
            cx.notify();
        })
    });
    let bounds = cx.update(|w, _| find(w, &[], &ElementId::from("album:0")).unwrap().bounds());
    cx.simulate_click(bounds.center(), Modifiers::default());
    assert!(matches!(
        commands.pop(),
        Some(UiCommand::Activate { card: Some(0), .. })
    ));
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.scroll.scroll_to_reveal_item(100);
            cx.notify();
        })
    });
    cx.simulate_keystrokes("right enter");
    assert!(
        matches!(
            commands.pop(),
            Some(UiCommand::Activate { card: Some(1), .. })
        ),
        "album focus must survive row recycling"
    );
}

#[gpui_kit::test]
fn audit_pointer_track_enter_activates_once(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.items = Arc::new(vec![Item {
                id: "track0".into(),
                label: "Track 0".into(),
                target: Some((0, None)),
                ..Default::default()
            }]);
            cx.notify();
        })
    });
    let bounds = cx.update(|w, _| {
        find(w, &[], &ElementId::from("track:track0"))
            .unwrap()
            .bounds()
    });
    cx.simulate_click(bounds.center(), Modifiers::default());
    assert!(matches!(
        commands.pop(),
        Some(UiCommand::Activate { row: 0, .. })
    ));
    full_key(cx, "enter");
    let mut got = Vec::new();
    while let Some(command) = commands.pop() {
        got.push(command)
    }
    println!("pointer track then Enter commands: {got:?}");
    assert_eq!(got.len(), 1, "a single Enter press must activate only once");
}
#[gpui_kit::test]
fn audit_first_tab_enters_application(cx: &mut TestAppContext) {
    let (_view, cx, _commands, _rt) = setup(cx);
    cx.simulate_keystrokes("tab");
    cx.update(|w, cx| {
        println!("first Tab focused={:?}", w.focused(cx));
        assert!(
            w.focused(cx).is_some(),
            "First Tab must enter the application's focus order without pre-focusing a handle"
        );
    });
}
#[gpui_kit::test]
fn audit_slider_drag_outside_reaches_clamped_endpoint(cx: &mut TestAppContext) {
    use crate::components::slider::Slider;
    use crate::theme::Tokens;
    use gpui_kit::{MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, point, px};
    use std::{cell::RefCell, rc::Rc};
    cx.update(gpui_kit::init);
    let (slider, cx) = cx.add_window_view(|_, cx| {
        Slider::new(
            "Seek position",
            1.,
            Tokens::resolve(&Default::default(), false),
            cx,
        )
    });
    let got = Rc::new(RefCell::new(Vec::new()));
    let observer = got.clone();
    cx.update(|w, cx| {
        cx.subscribe(&slider, move |_, c, _| observer.borrow_mut().push(c.0))
            .detach();
        w.draw(cx).clear(cx);
    });
    let b = cx.update(|w, _| {
        gpui_kit::Bounds::new(
            point(px(0.), px(0.)),
            gpui_kit::size(w.viewport_size().width, px(28.)),
        )
    });
    cx.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position: b.center(),
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    });
    for (outside, expected) in [
        (point(b.right() + px(100.), b.center().y), 100.),
        (point(b.left() - px(100.), b.center().y), 0.),
        (point(b.center().x, b.bottom() + px(100.)), 50.),
    ] {
        got.borrow_mut().clear();
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: b.center(),
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        });
        cx.simulate_event(MouseMoveEvent {
            position: outside,
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        });
        assert!(got.borrow().is_empty());
        cx.simulate_event(MouseUpEvent {
            button: MouseButton::Left,
            position: outside,
            modifiers: Modifiers::default(),
            click_count: 1,
        });
        assert_eq!(&*got.borrow(), &[expected]);
    }
}

#[gpui_kit::test]
fn audit_group_focused_keyboard_navigation_survives_recycling_control(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.items = Arc::new(
                (0..1500)
                    .map(|i| Item {
                        id: i.to_string(),
                        label: format!("Track {i}"),
                        target: Some((i, None)),
                        ..Default::default()
                    })
                    .collect(),
            );
            s.content_focus.focus(w, cx);
            cx.notify();
        })
    });
    cx.simulate_keystrokes(&format!("{}enter", "down ".repeat(1000)));
    assert!(matches!(
        commands.pop(),
        Some(UiCommand::Activate { row: 1000, .. })
    ));
}
#[gpui_kit::test]
fn audit_keyboard_can_reach_play_next(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.items = Arc::new(vec![Item {
                id: "track0".into(),
                label: "Track 0".into(),
                target: Some((0, None)),
                ..Default::default()
            }]);
            s.content_focus.focus(w, cx);
            cx.notify();
        })
    });
    full_key(cx, "ctrl-n");
    let mut got = Vec::new();
    while let Some(command) = commands.pop() {
        got.push(command);
    }
    println!("full tab traversal activation commands: {got:?}");
    assert!(
        got.iter()
            .any(|c| matches!(c,UiCommand::Menu{action,..} if action=="play-next")),
        "keyboard traversal must expose the existing Play next operation"
    );
}
#[gpui_kit::test]
fn audit_production_tab_trace(cx: &mut TestAppContext) {
    let (view, cx, _commands, _rt) = setup(cx);
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.content_focus.focus(w, cx);
            cx.notify();
        })
    });
    for i in 1..=24 {
        cx.simulate_keystrokes("tab");
        cx.update(|w, cx| {
            let s = view.read(cx);
            let labels = gpui_kit::base::test_support::snapshots(w)
                .into_iter()
                .filter(|e| e.focused() == Some(true))
                .map(|e| format!("{:?}", e.path()))
                .collect::<Vec<_>>();
            println!(
                "tab {i}: {:?} content={} seek={} volume={} snapshots={labels:?}",
                w.focused(cx),
                s.content_focus.is_focused(w),
                s.seek.read(cx).focus.is_focused(w),
                s.volume.read(cx).focus.is_focused(w)
            );
        });
    }
}

pub(super) fn full_key(cx: &mut VisualTestContext, key: &str) {
    let keystroke =
        cx.update(|_, cx| gpui_kit::Keystroke::parse_with_os(key, cx.platform_info().os).unwrap());
    cx.simulate_event(gpui_kit::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(gpui_kit::KeyUpEvent { keystroke });
}

#[gpui_kit::test]
fn queue_escape_restores_mounted_focus(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.queue_open = true;
            s.queue_focus.focus(w, cx);
            cx.notify();
        })
    });
    full_key(cx, "escape");
    assert_eq!(commands.pop(), Some(UiCommand::ToggleQueue));
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.apply(super::UiUpdate::QueueOpen(false), cx);
            assert!(s.content_focus.is_focused(w));
        })
    });
    full_key(cx, "tab");
    cx.update(|w, cx| assert!(w.focused(cx).is_some()));
}

#[gpui_kit::test]
fn narrow_client_wraps_cards_and_fits_large_text(cx: &mut TestAppContext) {
    let (view, cx, _, _rt) = setup(cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(884.), gpui_kit::px(768.)));
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.cards = Arc::new(
                (0..6)
                    .map(|i| Item {
                        id: i.to_string(),
                        label: format!("Album {i}"),
                        card: true,
                        target: Some((0, Some(i))),
                        ..Default::default()
                    })
                    .collect(),
            );
            let appearance = super::AppearanceSettings {
                text_scale: 120,
                ..Default::default()
            };
            s.apply(super::UiUpdate::Appearance((&appearance).into()), cx);
        })
    });
    cx.update(|w, cx| {
        let columns = view.read(cx).card_columns;
        assert_eq!(columns, 3);
        let first = find(w, &[], &ElementId::from("album:0")).unwrap().bounds();
        let second = find(w, &[], &ElementId::from("album:1")).unwrap().bounds();
        // The first card of the second row.
        let third = find(w, &[], &ElementId::from("album:3")).unwrap().bounds();
        assert_eq!(first.top(), second.top());
        assert!(third.top() > first.top());
        assert!(second.right() <= w.viewport_size().width);
        assert!(view.read(cx).tokens.body > 14.);
    });
}

fn signed_out(view: &Entity<View>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(
                super::UiUpdate::Banner(Some(ytm_app_runtime::vm::messages::BannerView {
                    text: "You're signed out.".into(),
                    action: Some(ytm_app_runtime::vm::messages::BannerAction::SignIn),
                })),
                cx,
            )
        })
    });
}
#[gpui_kit::test]
fn r3_terminal_failure_clears_stale_loading_and_keeps_one_recovery_step(cx: &mut TestAppContext) {
    let (view, cx, _commands, _rt) = setup(cx);
    let loading = |status: &str| ytm_app_runtime::vm::model::PageView {
        generation: 1,
        visit: 1,
        update_in_place: false,
        ready: false,
        kind: ytm_app_runtime::vm::model::PageKind::Page,
        title: "Search".into(),
        provisional_title: String::new(),
        status: status.into(),
        status_kind: "",
        show_heading: true,
        chips: vec![],
        chip_index: 0,
        rows: vec![],
        liked: Default::default(),
        pinned: Default::default(),
        removable: false,
        playing: None,
    };
    let painted = |cx: &mut VisualTestContext, needle: &str| {
        cx.update(|w, _| {
            gpui_kit::base::test_support::texts(w)
                .iter()
                .any(|t| t.visible() && t.text().contains(needle))
        })
    };
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(super::UiUpdate::Page(loading("Loading…")), cx)
        })
    });
    assert!(painted(cx, "Loading"), "precondition: progress is shown");
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.transport_error("Mailbox limit exceeded".into(), cx);
            // A page drained after the failure must not restore pending progress.
            let mut late = loading("Loading…");
            late.generation = 2;
            s.apply(super::UiUpdate::Page(late), cx)
        })
    });
    assert!(
        !painted(cx, "Loading"),
        "terminal failure must not claim loading"
    );
    // One recovery direction; internal diagnostics stay in the log.
    assert!(painted(cx, "Close and reopen the app"));
    assert!(!painted(cx, "smaller page"));
    assert!(!painted(cx, "Mailbox limit exceeded"));
    // Later feedback is still shown.
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(super::UiUpdate::Toast(Some("Later toast".into())), cx)
        })
    });
    assert!(painted(cx, "Later toast"));
}
fn rendered_notice(cx: &mut VisualTestContext, id: &str, expected: &str) {
    cx.update(|w, _| {
        let node = find(w, &[], &ElementId::from(id.to_owned())).expect("rendered semantic node");
        assert!(node.visible());
        assert!(node.label().unwrap().contains(expected));
        assert!(
            gpui_kit::base::test_support::texts(w)
                .iter()
                .any(|t| t.visible() && t.text().contains(expected)),
            "painted feedback text: {expected}"
        );
    });
}
#[gpui_kit::test]
fn r2_signed_out_transport_failure_is_rendered_and_disables_controls(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    signed_out(&view, cx);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.filter.label = "Filter songs in this playlist";
            s.transport_error("Mailbox limit exceeded".into(), cx)
        })
    });
    rendered_notice(cx, "transport-error", "stopped receiving updates");
    rendered_notice(cx, "transport-error", "Close and reopen the app");
    rendered_notice(cx, "account-notice", "You're signed out.");
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(super::UiUpdate::Toast(Some("Later toast".into())), cx)
        })
    });
    rendered_notice(cx, "transport-error", "Close and reopen the app");
    for id in [
        "home",
        "library",
        "retry",
        "signin",
        "pause",
        "next",
        "prev",
        "player-volume",
        "player-options",
        "player-eq",
        "queue",
        "failed-search",
        "failed-filter",
    ] {
        let bounds = cx.update(|w, _| {
            let node = find(w, &[], &id.into()).unwrap();
            assert_eq!(node.disabled(), Some(true), "{id}");
            assert!(
                node.description().unwrap().contains("reopen the app"),
                "{id}"
            );
            node.bounds()
        });
        cx.simulate_click(bounds.center(), Modifiers::default());
    }
    cx.update(|w, _| {
        // Seek and the inline volume slider.
        let ranges = gpui_kit::base::test_support::find_all(w, &[], &"range".into());
        assert_eq!(ranges.len(), 2);
        for node in ranges {
            assert_eq!(node.disabled(), Some(true));
            assert!(node.description().unwrap().contains("reopen"));
        }
    });
    cx.update(|w, cx| view.read(cx).seek.read(cx).focus.clone().focus(w, cx));
    cx.simulate_keystrokes("right end");
    assert_eq!(commands.pop(), None);
}
#[gpui_kit::test]
fn r2_signed_out_backlog_rejection_is_rendered(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    signed_out(&view, cx);
    for _ in 0..crate::commands::MAX_COMMANDS {
        commands.send(UiCommand::Next).unwrap();
    }
    cx.update(|_, cx| view.update(cx, |s, cx| s.send(UiCommand::Previous, cx)));
    rendered_notice(
        cx,
        "action-status",
        "Command backlog full; action was not accepted. Wait and retry.",
    );
    rendered_notice(cx, "account-notice", "You're signed out.");
    cx.update(|w, _| assert_ne!(find(w, &[], &"home".into()).unwrap().disabled(), Some(true)));
}
#[gpui_kit::test]
fn r2_signed_out_toast_is_rendered(cx: &mut TestAppContext) {
    let (view, cx, _, _rt) = setup(cx);
    signed_out(&view, cx);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(super::UiUpdate::Toast(Some("Queued next".into())), cx)
        })
    });
    rendered_notice(cx, "action-status", "Queued next");
    rendered_notice(cx, "account-notice", "You're signed out.");
}
#[gpui_kit::test]
fn r2_signed_out_message_is_rendered(cx: &mut TestAppContext) {
    let (view, cx, _, _rt) = setup(cx);
    signed_out(&view, cx);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(
                super::UiUpdate::Dialog(ytm_app_runtime::vm::model::DialogView::Message(
                    "Action failed".into(),
                )),
                cx,
            )
        })
    });
    rendered_notice(cx, "action-status", "Action failed");
}
#[gpui_kit::test]
fn r2_account_actions_follow_settings(cx: &mut TestAppContext) {
    let (view, cx, _, _rt) = setup(cx);
    signed_out(&view, cx);
    for signed_in in [false, true, false] {
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                s.apply(
                    super::UiUpdate::Settings(ytm_app_runtime::vm::model::SettingsView {
                        signed_in,
                        account_text: String::new(),
                        devices: vec![],
                        device_index: 0,
                        media_controls: false,
                        tray: false,
                        close_to_tray: false,
                        mini_player_on_top: false,
                        discord_enabled: false,
                        discord_when_paused: 0,
                        discord_text: String::new(),
                        lastfm_enabled: false,
                        lastfm_text: String::new(),
                        lastfm_action: "",
                        widget_server: false,
                        widget_server_text: String::new(),
                        control_pipe: false,
                        control_pipe_text: String::new(),
                        normalization: false,
                        listening_history: false,
                        library_index_text: String::new(),
                        library_index_enabled: false,
                        history_text: String::new(),
                        history_available: false,
                        history_confirm_delete: false,
                        shuffle_mode: Default::default(),
                        discovery_has_signals: false,
                        volume: 1.,
                    }),
                    cx,
                )
            })
        });
        cx.update(|w, _| {
            // Signed in: the title-bar avatar opens the account menu. Signed out: a Sign in pill.
            assert_eq!(find(w, &[], &"signin".into()).is_some(), !signed_in);
            assert_eq!(find(w, &[], &"account".into()).is_some(), signed_in);
            assert!(find(w, &[], &"signout".into()).is_none());
            assert_eq!(
                find(w, &[], &if signed_in { "account" } else { "signin" }.into())
                    .unwrap()
                    .label(),
                Some(if signed_in { "Account" } else { "Sign in" })
            );
        });
    }
}

#[gpui_kit::test]
fn now_playing_escape_returns_expand_and_reuses_seek(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    let bounds = cx.update(|w, _| find(w, &[], &ElementId::from("expand")).unwrap().bounds());
    cx.simulate_click(bounds.center(), Modifiers::default());
    cx.update(|w, cx| {
        assert!(view.read(cx).now_open);
        view.read(cx).seek.read(cx).focus.clone().focus(w, cx);
    });
    cx.simulate_keystrokes("right");
    assert!(matches!(commands.pop(), Some(UiCommand::Seek(_))));
    assert!(commands.pop().is_none());
    cx.simulate_keystrokes("escape");
    cx.update(|w, cx| {
        assert!(!view.read(cx).now_open);
        assert!(view.read(cx).expand_focus.is_focused(w));
    });
}
#[gpui_kit::test]
fn menu_keyboard_activation_escape_restore_and_outside_dismiss(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.apply(
                super::UiUpdate::Page(super::search_actions::tests::page(1, 1, &["Song"])),
                cx,
            );
            s.content_focus.focus(w, cx);
            cx.notify();
        })
    });
    while let Some(command) = commands.pop() {
        assert!(matches!(command, UiCommand::NearEnd(_)));
    }
    cx.simulate_keystrokes("shift-f10 down");
    full_key(cx, "enter");
    assert!(matches!(commands.pop(),Some(UiCommand::Menu { action,.. }) if action=="play-next"));
    assert!(commands.pop().is_none());
    cx.update(|w, cx| {
        assert!(view.read(cx).popup.is_none());
        assert!(view.read(cx).content_focus.is_focused(w));
    });
    cx.simulate_keystrokes("shift-f10 escape");
    cx.update(|_, cx| assert!(view.read(cx).popup.is_none()));
    cx.simulate_keystrokes("shift-f10");
    cx.simulate_click(
        gpui_kit::point(gpui_kit::px(2.), gpui_kit::px(2.)),
        Modifiers::default(),
    );
    cx.update(|_, cx| assert!(view.read(cx).popup.is_none()));
}
#[gpui_kit::test]
fn studio_sync_never_commits_keyboard_half_db_and_dialog_traps(cx: &mut TestAppContext) {
    use ytm_app_runtime::vm::model::{UiUpdate, studio_model};
    let (view, cx, commands, _rt) = setup(cx);
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.apply(
                UiUpdate::AudioStudio(studio_model::View {
                    settings: Default::default(),
                    names: vec!["Flat".into()],
                    selected: 0,
                    user_selected: false,
                    confirm_delete: false,
                    status: String::new(),
                }),
                cx,
            );
            s.open_now(w, cx);
            s.studio_open = true;
        })
    });
    assert!(commands.pop().is_none());
    cx.update(|w, cx| view.read(cx).preamp.read(cx).focus.clone().focus(w, cx));
    cx.simulate_keystrokes("left");
    assert_eq!(
        commands.pop(),
        Some(UiCommand::AudioStudio(studio_model::Command::Preamp(-0.5)))
    );
    assert!(commands.pop().is_none());
    // P11.5d: Reset is immediate, as in Slint; the modal trap is covered by the menu tests.
    let bounds = cx.update(|w, _| find(w, &[], &ElementId::from("eq-reset")).unwrap().bounds());
    cx.simulate_click(bounds.center(), Modifiers::default());
    assert_eq!(
        commands.pop(),
        Some(UiCommand::AudioStudio(studio_model::Command::Reset))
    );
    cx.update(|_, cx| assert!(view.read(cx).popup.is_none()));
}

#[gpui_kit::test]
fn studio_ime_escape_preserves_preedit_and_panel(cx: &mut TestAppContext) {
    use gpui_kit::{EntityInputHandler, Focusable};
    let (view, cx, _commands, _rt) = setup(cx);
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.open_now(w, cx);
            s.studio_open = true;
            let input = s.preset_name.clone();
            s.preset_editor_open = true;
            input.focus_handle(cx).focus(w, cx);
            input.update(cx, |i, cx| {
                i.replace_and_mark_text_in_range(None, "に", Some(1..1), w, cx)
            });
        })
    });
    // Supply Studio settings so the input is mounted.
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(
                super::UiUpdate::AudioStudio(ytm_app_runtime::vm::model::studio_model::View {
                    settings: Default::default(),
                    names: vec![],
                    selected: 0,
                    user_selected: false,
                    confirm_delete: false,
                    status: String::new(),
                }),
                cx,
            );
        })
    });
    cx.simulate_keystrokes("escape");
    cx.update(|_, cx| {
        assert!(view.read(cx).now_open);
        assert_eq!(view.read(cx).preset_name.read(cx).value().as_ref(), "に");
    });
}

#[gpui_kit::test]
fn failure_or_account_change_dismisses_menu_and_retains_keyboard_entry(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    for failure in [false, true] {
        cx.update(|w, cx| {
            view.update(cx, |s, cx| {
                s.apply(
                    super::UiUpdate::Page(super::search_actions::tests::page(1, 1, &["Song"])),
                    cx,
                );
                s.content_focus.focus(w, cx);
                cx.notify();
            })
        });
        while let Some(command) = commands.pop() {
            assert!(matches!(command, UiCommand::NearEnd(_)));
        }
        cx.simulate_keystrokes("shift-f10");
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                assert!(s.popup.is_some());
                if failure {
                    s.transport_error("synthetic failure".into(), cx);
                } else {
                    s.account_changed(1, cx);
                }
            })
        });
        cx.update(|w, cx| {
            assert!(view.read(cx).popup.is_none());
            assert!(w.focused(cx).is_some());
        });
        cx.simulate_keystrokes("tab");
        cx.update(|w, cx| assert!(view.read(cx).root_focus.contains_focused(w, cx)));
        assert!(commands.pop().is_none());
    }
}

fn open_studio(view: &Entity<View>, cx: &mut VisualTestContext) {
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.apply(
                super::UiUpdate::AudioStudio(ytm_app_runtime::vm::model::studio_model::View {
                    settings: Default::default(),
                    names: vec![],
                    selected: 0,
                    user_selected: false,
                    confirm_delete: false,
                    status: String::new(),
                }),
                cx,
            );
            s.now.duration = 100.;
            s.open_now(w, cx);
            s.studio_open = true;
            s.preset_editor_open = true;
        })
    });
}

#[gpui_kit::test]
fn fix1_unmount_restores_slider_and_input_focus_for_every_exit(cx: &mut TestAppContext) {
    use gpui_kit::Focusable;
    let (view, cx, _commands, _rt) = setup(cx);
    for input in [false, true] {
        for exit in ["studio", "collapse", "escape", "account", "failure"] {
            cx.update(|_, cx| view.update(cx, |s, _| s.failed = None));
            open_studio(&view, cx);
            cx.update(|w, cx| {
                let s = view.read(cx);
                if input {
                    s.preset_name.focus_handle(cx).focus(w, cx);
                } else {
                    s.preamp.read(cx).focus.clone().focus(w, cx);
                }
            });
            match exit {
                "studio" | "collapse" => {
                    let b =
                        cx.update(|w, _| find(w, &[], &ElementId::from(exit)).unwrap().bounds());
                    cx.simulate_click(b.center(), Modifiers::default());
                }
                "escape" => cx.simulate_keystrokes("escape"),
                _ => cx.update(|_, cx| {
                    view.update(cx, |s, cx| {
                        if exit == "account" {
                            s.account_changed(1, cx);
                        } else {
                            s.transport_error("probe".into(), cx);
                        }
                    })
                }),
            }
            cx.update(|w, cx| {
                let s = view.read(cx);
                assert!(!s.studio_open, "{exit}");
                assert!(
                    if s.now_open {
                        s.now_focus.contains_focused(w, cx)
                    } else {
                        s.root_focus.contains_focused(w, cx)
                    },
                    "{exit}, input={input}"
                );
            });
            cx.simulate_keystrokes("tab escape");
            cx.update(|w, cx| {
                assert!(!view.read(cx).now_open);
                assert!(view.read(cx).root_focus.contains_focused(w, cx));
            });
        }
    }
}

#[gpui_kit::test]
fn fix1_now_and_studio_paint_named_feedback_and_metadata(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1280.), gpui_kit::px(1100.)));
    open_studio(&view, cx);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.now.has_track = true;
            s.now.title = "Test title".into();
            s.now.subtitle = "Test artist".into();
            s.now.album = "Test album".into();
            s.studio.as_mut().unwrap().status = "Invalid preset name".into();
            cx.notify();
        })
    });
    for (id, text) in [
        ("now-title", "Test title"),
        ("now-artist", "Test artist"),
        ("now-album", "Test album"),
        ("studio-status", "Invalid preset name"),
    ] {
        rendered_notice(cx, id, text);
        if id.starts_with("now-") {
            cx.update(|w, _| {
                assert_eq!(
                    find(w, &[], &ElementId::from(id)).unwrap().value(),
                    Some(text)
                )
            });
        }
    }
    for studio in [false, true] {
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                s.studio_open = studio;
                cx.notify();
            })
        });
        for _ in 0..crate::commands::MAX_COMMANDS {
            commands.send(UiCommand::Next).unwrap();
        }
        cx.update(|_, cx| view.update(cx, |s, cx| s.send(UiCommand::Previous, cx)));
        rendered_notice(cx, "action-status", "Command backlog full");
        while commands.pop().is_some() {}
        for update in [
            super::UiUpdate::Dialog(ytm_app_runtime::vm::model::DialogView::Message(
                "Runtime message".into(),
            )),
            super::UiUpdate::Toast(Some("Runtime toast".into())),
        ] {
            cx.update(|_, cx| view.update(cx, |s, cx| s.apply(update, cx)));
            rendered_notice(cx, "action-status", "Runtime");
        }
    }
}

#[gpui_kit::test]
fn fix1_held_endpoints_leave_room_for_transport(cx: &mut TestAppContext) {
    use ytm_app_runtime::vm::model::studio_model::Command as Studio;
    let (view, cx, commands, _rt) = setup(cx);
    open_studio(&view, cx);
    for slider in 0..13 {
        cx.update(|w, cx| {
            let s = view.read(cx);
            let control = match slider {
                0 => &s.preamp,
                1..=10 => &s.bands[slider - 1],
                11 => &s.volume,
                _ => &s.seek,
            };
            control.read(cx).focus.clone().focus(w, cx);
        });
        for _ in 0..160 {
            cx.simulate_keystrokes("end");
        }
        commands
            .send(UiCommand::Next)
            .expect("transport must still fit");
        let expected = match slider {
            0 => UiCommand::AudioStudio(Studio::Preamp(6.)),
            1..=10 => UiCommand::AudioStudio(Studio::Band(slider - 1, 12.)),
            11 => UiCommand::SetVolume {
                level: Some(100.),
                muted: Some(false),
            },
            _ => UiCommand::Seek(100.),
        };
        assert_eq!(commands.pop(), Some(expected));
        assert_eq!(commands.pop(), Some(UiCommand::Next));
        assert!(commands.pop().is_none());
    }
}

#[gpui_kit::test]
fn fix1_menu_anchors_to_row_and_fits_viewport(cx: &mut TestAppContext) {
    let (view, cx, _commands, _rt) = setup(cx);
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.apply(
                super::UiUpdate::Page(super::search_actions::tests::page(1, 1, &["Song"])),
                cx,
            );
            s.content_focus.focus(w, cx);
            cx.notify();
        })
    });
    cx.simulate_keystrokes("shift-f10");
    cx.update(|w, cx| {
        let row = view.read(cx).row_bounds.borrow()[&0];
        let b = find(w, &[], &ElementId::from("popup-surface"))
            .unwrap()
            .bounds();
        assert_eq!(b.origin.x, row.origin.x);
        assert!(
            (f32::from(b.origin.y - row.bottom())).abs() <= 1.,
            "native pixel rounding only"
        );
    });
    cx.update(|w, cx| {
        view.read(cx).popup.clone().unwrap().update(cx, |p, cx| {
            p.anchor = Some(gpui_kit::point(
                w.viewport_size().width,
                w.viewport_size().height,
            ));
            cx.notify();
        })
    });
    cx.update(|w, _| {
        let b = find(w, &[], &ElementId::from("popup-surface"))
            .unwrap()
            .bounds();
        assert!(b.origin.x >= gpui_kit::px(0.) && b.origin.y >= gpui_kit::px(0.));
        assert!(
            b.right() <= w.viewport_size().width && b.bottom() <= w.viewport_size().height,
            "{b:?} {:?}",
            w.viewport_size()
        );
    });
    cx.simulate_keystrokes("escape");
}

/// Redesign r2: track rows carry no "…" or add-to-queue buttons. The menu opens from a right
/// click, Shift+F10 or the Menu key, and the row is 44 px with the 32 px artwork.
#[gpui_kit::test]
fn track_rows_have_no_menu_buttons_and_open_the_menu_from_keys_or_right_click(
    cx: &mut TestAppContext,
) {
    use gpui_kit::{MouseButton, MouseDownEvent, MouseUpEvent};
    let (view, cx, _, _rt) = setup(cx);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(
                super::UiUpdate::Page(super::search_actions::tests::page(1, 1, &["Song", "Other"])),
                cx,
            )
        })
    });
    cx.update(|w, cx| {
        for id in ["track-menu", "play-next"] {
            assert!(find(w, &[], &(id, 0usize).into()).is_none(), "{id}");
            assert!(find(w, &[], &id.into()).is_none(), "{id}");
        }
        let first = format!("track:{}", view.read(cx).items[0].id);
        let row = find(w, &[], &ElementId::from(first.clone())).expect(&first);
        assert!(
            row.description()
                .is_some_and(|d| d.contains("Shift+F10") && d.contains("Menu key")),
            "{:?}",
            row.description()
        );
        assert_eq!(
            view.read(cx).row_bounds.borrow()[&0].size.height,
            gpui_kit::px(44.)
        );
    });
    let close = |cx: &mut VisualTestContext| {
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| assert!(view.read(cx).popup.is_none()));
    };
    for keys in ["shift-f10", "menu"] {
        cx.update(|w, cx| view.update(cx, |s, cx| s.content_focus.focus(w, cx)));
        cx.simulate_keystrokes(keys);
        cx.update(|_, cx| assert!(view.read(cx).popup.is_some(), "{keys}"));
        close(cx);
    }
    let position = cx.update(|_, cx| view.read(cx).row_bounds.borrow()[&1].center());
    cx.simulate_event(MouseDownEvent {
        button: MouseButton::Right,
        position,
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    });
    cx.simulate_event(MouseUpEvent {
        button: MouseButton::Right,
        position,
        modifiers: Modifiers::default(),
        click_count: 1,
    });
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.popup.is_some(), "right click opens the row menu");
        assert_eq!(s.selected, 1, "the menu belongs to the clicked row");
    });
    close(cx);
}
#[gpui_kit::test]
fn real_mute_shows_on_the_volume_controls_and_the_slider_unmutes(cx: &mut TestAppContext) {
    use ytm_app_runtime::vm::player::NowPlayingView;
    let (view, cx, commands, _rt) = setup(cx);
    let set_muted = |cx: &mut VisualTestContext, muted: bool| {
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                s.apply(
                    super::UiUpdate::Now(NowPlayingView {
                        volume: 40.,
                        muted,
                        ..Default::default()
                    }),
                    cx,
                )
            })
        });
        cx.run_until_parked();
    };
    let shown = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.update(|w, _| {
            let button = find(w, &[], &"player-volume".into())
                .unwrap()
                .label()
                .unwrap()
                .to_string();
            let notes = gpui_kit::base::test_support::find_all(w, &[], &"range".into())
                .iter()
                .filter(|n| n.description().is_some_and(|d| d.contains("Muted")))
                .count();
            (button, notes)
        })
    };
    set_muted(cx, true);
    assert_eq!(shown(cx), ("Unmute".into(), 1));
    cx.update(|w, cx| view.read(cx).volume.read(cx).focus.clone().focus(w, cx));
    // Each step is one command the model resolves in order: set the level, and unmute
    // whatever mute is applied by then, reported or not (re-synced to the reported 40).
    let step = UiCommand::SetVolume {
        level: Some(41.),
        muted: Some(false),
    };
    cx.simulate_keystrokes("right");
    assert_eq!(commands.pop(), Some(step.clone()));
    assert_eq!(commands.pop(), None);
    set_muted(cx, false);
    assert_eq!(shown(cx), ("Mute".into(), 0));
    cx.simulate_keystrokes("right");
    assert_eq!(commands.pop(), Some(step));
    assert_eq!(commands.pop(), None);
    // A level of 0 is not a mute: the button still offers (and sends) the real mute.
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(
                super::UiUpdate::Now(NowPlayingView {
                    volume: 0.,
                    ..Default::default()
                }),
                cx,
            )
        })
    });
    assert_eq!(shown(cx), ("Mute".into(), 0));
}
