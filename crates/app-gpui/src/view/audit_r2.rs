//! P114D-R2-001 audit probes: keyboard focus survives extension consent removal.
use super::regressions::setup;
use super::{PageView, UiCommand, UiUpdate};
use gpui_kit::{
    EntityInputHandler, Focusable, KeyDownEvent, KeyUpEvent, Keystroke, TestAppContext,
};
use ytm_app_runtime::shortcuts::Action;
use ytm_app_runtime::vm::model::{PageKind, SettingsView};
fn settings() -> SettingsView {
    SettingsView {
        signed_in: false,
        account_text: "Not signed in.".into(),
        devices: vec!["Default".into()],
        device_index: 0,
        media_controls: false,
        tray: false,
        close_to_tray: false,
        mini_player_on_top: true,
        discord_enabled: false,
        discord_when_paused: 0,
        discord_text: "Not configured".into(),
        lastfm_enabled: false,
        lastfm_text: "Not configured".into(),
        lastfm_action: "",
        widget_server: false,
        widget_server_text: String::new(),
        control_pipe: false,
        control_pipe_text: String::new(),
        normalization: true,
        listening_history: false,
        library_index_text: String::new(),
        library_index_enabled: false,
        history_text: String::new(),
        history_available: false,
        history_confirm_delete: false,
        shuffle_mode: Default::default(),
        discovery_has_signals: false,
        volume: 1.,
    }
}
fn page(visit: u64, kind: PageKind) -> PageView {
    PageView {
        visit,
        generation: visit,
        update_in_place: false,
        ready: true,
        kind,
        title: "Settings".into(),
        provisional_title: String::new(),
        status: String::new(),
        status_kind: "",
        show_heading: true,
        chips: vec![],
        chip_index: 0,
        rows: vec![],
        liked: Default::default(),
        pinned: Default::default(),
        removable: false,
        playing: None,
    }
}
fn consent() -> ytm_extensions::State {
    ytm_extensions::State {
        rows: vec![ytm_extensions::Row {
            id: "audit".into(),
            name: "Audit".into(),
            version: "1".into(),
            description: "Local fake".into(),
            status: "Disabled".into(),
            enabled: false,
            valid: true,
        }],
        confirmation: Some(ytm_extensions::Confirmation {
            id: "audit".into(),
            text: "Program trust and capabilities".into(),
            serial: 1,
        }),
        ..Default::default()
    }
}
#[gpui_kit::test]
fn audit_r2_keyboard_survives_confirmed_extension_consent(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::Settings(settings()), cx);
            s.apply(UiUpdate::Page(page(1, PageKind::Settings)), cx);
            s.settings_category = 7;
            s.apply(UiUpdate::Extensions(consent()), cx);
        })
    });
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.update(|w, cx| assert!(view.read(cx).extension_consent_focus.is_focused(w)));
    let key = Keystroke::parse("enter").unwrap();
    cx.simulate_event(KeyDownEvent {
        keystroke: key.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(KeyUpEvent { keystroke: key });
    assert_eq!(
        commands.pop(),
        Some(UiCommand::Extension(ytm_extensions::Action::Confirm(1)))
    );
    assert_eq!(commands.pop(), None);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            let mut state = consent();
            state.confirmation = None;
            state.rows[0].enabled = true;
            state.rows[0].status = "Running".into();
            s.apply(UiUpdate::Extensions(state), cx)
        })
    });
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.update(|w, cx| {
        assert!(
            !view.read(cx).extension_consent_focus.is_focused(w),
            "retired Confirm handle must not keep focus (P114D-R2-001)"
        );
        assert!(
            gpui_kit::base::test_support::find(w, &[], &"extension-confirm".into()).is_none(),
            "Confirm was removed from the live layout"
        );
    });
    cx.simulate_keystrokes("ctrl-1");
    assert_eq!(
        commands.pop(),
        Some(UiCommand::Shortcut(Action::Home)),
        "navigation works after consent is retired"
    );
    assert_eq!(commands.pop(), None);
}
#[gpui_kit::test]
fn audit_r2_now_playing_ime_and_committed_editor_guard(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.open_now(w, cx);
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
            s.studio_open = true;
            s.preset_editor_open = true;
            s.preset_name.focus_handle(cx).focus(w, cx);
            s.preset_name.update(cx, |i, cx| {
                i.replace_and_mark_text_in_range(None, "\u{306b}", Some(1..1), w, cx)
            });
        })
    });
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.update(|w, cx| {
        let s = view.read(cx);
        let input = s.preset_name.focus_handle(cx);
        assert!(s.root_focus.contains(&input, w) && input.is_focused(w));
    });
    cx.simulate_keystrokes("ctrl-5 ctrl-right");
    assert_eq!(commands.pop(), None);
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            assert!(s.now_open);
            s.preset_name.update(cx, |i, cx| i.unmark_text(w, cx));
        })
    });
    cx.simulate_keystrokes("ctrl-5 ctrl-right");
    assert_eq!(commands.pop(), None);
    cx.update(|w, cx| view.update(cx, |s, cx| s.now_focus.focus(w, cx)));
    cx.simulate_keystrokes("ctrl-5");
    assert_eq!(commands.pop(), Some(UiCommand::Shortcut(Action::Settings)));
    assert_eq!(commands.pop(), None);
    cx.update(|_, cx| assert!(!view.read(cx).now_open));
}
#[gpui_kit::test]
fn audit_r2_global_confirmation_and_account_suspension_guard(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::Settings(settings()), cx);
            s.apply(UiUpdate::Page(page(1, PageKind::Settings)), cx);
            s.settings_category = 7;
            s.apply(UiUpdate::Extensions(consent()), cx);
        })
    });
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.global_shortcut(Action::PlayPause, false, w, cx);
        })
    });
    assert_eq!(commands.pop(), None);
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::Extensions(Default::default()), cx);
            s.apply(UiUpdate::Shortcuts(Default::default(), true), cx);
            s.account_changed(2, cx);
            s.global_shortcut(Action::PlayPause, false, w, cx);
        })
    });
    assert_eq!(
        commands.pop(),
        None,
        "account suspension fences native actions"
    );
}
#[gpui_kit::test]
fn audit_r2_tab_recovers_after_consent_removed(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::Settings(settings()), cx);
            s.apply(UiUpdate::Page(page(1, PageKind::Settings)), cx);
            s.settings_category = 7;
            s.apply(UiUpdate::Extensions(consent()), cx);
        })
    });
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            let mut state = consent();
            state.confirmation = None;
            s.apply(UiUpdate::Extensions(state), cx);
        })
    });
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.simulate_keystrokes("tab");
    cx.update(|w, cx| {
        assert!(
            !view.read(cx).extension_consent_focus.is_focused(w),
            "Tab must reach a mounted focus owner after consent disappears"
        )
    });
    assert_eq!(commands.pop(), None);
}
#[gpui_kit::test]
fn audit_r2_mounted_category_focus_positive_control(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::Settings(settings()), cx);
            s.apply(UiUpdate::Page(page(1, PageKind::Settings)), cx);
            s.settings_category = 7;
            s.settings_tabs[7].focus(w, cx);
        })
    });
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.simulate_keystrokes("ctrl-1");
    assert_eq!(commands.pop(), Some(UiCommand::Shortcut(Action::Home)));
    assert_eq!(commands.pop(), None);
}
/// P114D-R4-001: the consent unmount restores focus to the Settings tab, and the
/// Settings page unmounts before that restore repaints. The second frame has an
/// empty focus path again, so GPUI sends no second `on_focus_lost`.
#[gpui_kit::test]
fn p116e_successive_same_frame_unmounts_keep_keyboard_focus(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::Settings(settings()), cx);
            s.apply(UiUpdate::Page(page(1, PageKind::Settings)), cx);
            s.settings_category = 7;
            s.apply(UiUpdate::Extensions(consent()), cx);
        })
    });
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.update(|w, cx| assert!(view.read(cx).extension_consent_focus.is_focused(w)));
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            let mut state = consent();
            state.confirmation = None;
            s.apply(UiUpdate::Extensions(state), cx);
        });
        // First unmount: on_focus_lost restores to a Settings owner inside this draw.
        w.draw(cx).clear(cx);
        assert!(view.read(cx).settings_tabs[7].is_focused(w));
        // Second unmount lands before the restored owner is ever painted.
        view.update(cx, |s, cx| s.account_changed(2, cx));
    });
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.update(|w, cx| {
        let s = view.read(cx);
        let focused = w.focused(cx).expect("a focus owner after both unmounts");
        assert!(
            s.root_focus.contains(&focused, w),
            "focus must be on a mounted owner after the second unmount"
        );
    });
    cx.simulate_keystrokes("ctrl-1");
    assert_eq!(commands.pop(), Some(UiCommand::Shortcut(Action::Home)));
    assert_eq!(commands.pop(), None);
}
