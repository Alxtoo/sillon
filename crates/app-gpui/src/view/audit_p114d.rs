use super::{UiCommand, regressions::setup};
use gpui_kit::{Focusable, TestAppContext};
use ytm_app_runtime::shortcuts::Action;

#[gpui_kit::test]
fn audit_p114d_settings_shortcut_reaches_main_and_now_playing(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    cx.update(|w, cx| view.update(cx, |s, cx| s.root_focus.focus(w, cx)));
    cx.simulate_keystrokes("ctrl-5");
    assert_eq!(
        commands.pop(),
        Some(UiCommand::Shortcut(Action::Settings)),
        "positive control: saved binding works in main view"
    );
    cx.update(|w, cx| view.update(cx, |s, cx| s.open_now(w, cx)));
    cx.simulate_keystrokes("ctrl-5");
    assert_eq!(
        commands.pop(),
        Some(UiCommand::Shortcut(Action::Settings)),
        "the same saved Settings shortcut must work in Now Playing"
    );
    cx.update(|_, cx| {
        assert!(
            !view.read(cx).now_open,
            "navigation destination is uncovered"
        )
    });
    assert_eq!(commands.pop(), None);
}

#[gpui_kit::test]
fn audit_p114d_global_shortcut_does_not_dispatch_while_editor_has_focus(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    cx.update(|w, cx| view.update(cx, |s, cx| s.search.focus_handle(cx).focus(w, cx)));
    cx.update(|w, cx| {
        assert!(
            view.read(cx).search.focus_handle(cx).is_focused(w),
            "real GPUI editor owns focus"
        )
    });
    let crate::native::Action::Shortcut(action) =
        crate::native::audit_p114d_fire_global(Action::PlayPause)
    else {
        panic!("shortcut expected")
    };
    cx.update(|w, cx| view.update(cx, |s, cx| s.global_shortcut(action, true, w, cx)));
    assert_eq!(
        commands.pop(),
        None,
        "registered native shortcut must honor the active editor guard"
    );
}

#[gpui_kit::test]
fn audit_p114d_global_shortcut_without_editor_is_allowed(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    cx.update(|w, cx| view.update(cx, |s, cx| s.root_focus.focus(w, cx)));
    let crate::native::Action::Shortcut(action) =
        crate::native::audit_p114d_fire_global(Action::PlayPause)
    else {
        panic!("shortcut expected")
    };
    cx.update(|w, cx| view.update(cx, |s, cx| s.global_shortcut(action, true, w, cx)));
    assert_eq!(commands.pop(), Some(UiCommand::Shortcut(Action::PlayPause)));
    assert_eq!(commands.pop(), None, "global message dispatches once");
}

#[gpui_kit::test]
fn audit_p114d_global_background_editor_is_allowed_but_suspension_and_failure_are_not(
    cx: &mut TestAppContext,
) {
    let (view, cx, commands, _rt) = setup(cx);
    cx.update(|w, cx| view.update(cx, |s, cx| s.search.focus_handle(cx).focus(w, cx)));
    cx.deactivate_window();
    cx.update(|w, cx| {
        assert!(!w.is_window_active());
        view.update(cx, |s, cx| {
            s.global_shortcut(Action::PlayPause, w.is_window_active(), w, cx)
        });
    });
    assert_eq!(commands.pop(), Some(UiCommand::Shortcut(Action::PlayPause)));
    assert_eq!(commands.pop(), None);
    for failed in [false, true] {
        cx.update(|w, cx| {
            view.update(cx, |s, cx| {
                s.shortcuts_suspended = !failed;
                s.failed = failed.then(|| "synthetic failure".into());
                s.global_shortcut(Action::PlayPause, w.is_window_active(), w, cx);
            })
        });
        assert_eq!(commands.pop(), None);
    }
}

#[gpui_kit::test]
fn audit_p114d_now_playback_editor_and_modal_guards(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    cx.update(|w, cx| view.update(cx, |s, cx| s.open_now(w, cx)));
    for key in ["space", "ctrl-right", "ctrl-left", "ctrl-m"] {
        cx.simulate_keystrokes(key);
        assert!(matches!(commands.pop(), Some(UiCommand::Shortcut(_))));
        assert_eq!(commands.pop(), None);
        cx.update(|_, cx| assert!(view.read(cx).now_open));
    }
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
            s.studio_open = true;
            s.preset_editor_open = true;
            s.preset_name.focus_handle(cx).focus(w, cx);
            cx.notify();
        })
    });
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.update(|w, cx| {
        let s = view.read(cx);
        let input = s.preset_name.focus_handle(cx);
        assert!(s.root_focus.contains(&input, w) && input.is_focused(w));
    });
    cx.simulate_keystrokes("ctrl-5");
    assert_eq!(commands.pop(), None);
    cx.update(|w, cx| {
        view.update(cx, |s, cx| {
            s.popup(
                "Guard",
                &["Cancel"],
                true,
                vec![None],
                s.now_focus.clone(),
                w,
                cx,
            );
            s.global_shortcut(Action::PlayPause, w.is_window_active(), w, cx);
        })
    });
    assert_eq!(commands.pop(), None);
    cx.simulate_keystrokes("ctrl-5");
    assert_eq!(commands.pop(), None);
}
