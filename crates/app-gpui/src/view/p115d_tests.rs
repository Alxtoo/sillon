//! P11.5d: shortcut editing and capture, Studio confirmations, extension states.
use super::{
    UiCommand, UiUpdate, View,
    regressions::{full_key, setup},
    settings::tests::{click, page, settings},
};
use gpui_kit::base::test_support::find;
use gpui_kit::{ElementId, Entity, SharedString, TestAppContext, VisualTestContext, px, size};
use ytm_app_runtime::shortcuts::{Action, Edit, Settings};
use ytm_app_runtime::vm::model::{PageKind, studio_model};

fn id(name: &str) -> ElementId {
    SharedString::from(name.to_owned()).into()
}
fn open(view: &Entity<View>, cx: &mut VisualTestContext, category: usize) {
    cx.simulate_resize(size(px(1280.), px(2600.)));
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::Settings(settings()), cx);
            s.apply(UiUpdate::Page(page(1, PageKind::Settings)), cx);
            s.settings_category = category;
            cx.notify();
        })
    });
}
fn exists(cx: &mut VisualTestContext, name: &str) -> bool {
    cx.update(|w, _| find(w, &[], &id(name)).is_some())
}
fn label(cx: &mut VisualTestContext, name: &str) -> String {
    cx.update(|w, _| {
        find(w, &[], &id(name))
            .unwrap_or_else(|| panic!("missing {name}"))
            .label()
            .unwrap_or_default()
            .to_owned()
    })
}
fn capturing(view: &Entity<View>, cx: &mut VisualTestContext) -> Option<Action> {
    cx.update(|_, cx| view.read(cx).shortcut_capture.action)
}
fn edit(commands: &super::Commands) -> Option<Edit> {
    match commands.pop() {
        Some(UiCommand::ShortcutEdit(edit)) => Some(edit),
        None => None,
        other => panic!("unexpected command {other:?}"),
    }
}
/// The runtime acknowledgement; the view never applies an edit by itself. The forwarder's
/// barrier follows the model's reply (`commands::forward`).
fn acknowledge(view: &Entity<View>, cx: &mut VisualTestContext, f: impl FnOnce(&mut Settings)) {
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            let mut next = s.shortcuts.clone();
            f(&mut next);
            s.apply(UiUpdate::Shortcuts(next, false), cx);
            s.processed(s.commands.last_seq());
            cx.notify();
        })
    });
}
/// The forwarder's barrier for every command sent so far.
fn settle(view: &Entity<View>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| view.update(cx, |s, _| s.processed(s.commands.last_seq())));
}
/// A Studio reply followed by its barrier.
fn reply(view: &Entity<View>, cx: &mut VisualTestContext, studio: studio_model::View) {
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::AudioStudio(studio), cx);
            s.processed(s.commands.last_seq());
            cx.notify();
        })
    });
}

#[gpui_kit::test]
fn shortcut_rows_send_every_typed_edit_and_wait_for_the_runtime(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 4);
    assert_eq!(label(cx, "shortcut:next"), "Next: Control+Right");
    assert_eq!(
        label(cx, "shortcut:now_playing"),
        "Open Now Playing: Unbound"
    );
    assert_eq!(label(cx, "shortcut-change:next"), "Change Next");
    assert_eq!(label(cx, "shortcut-global:next"), "Global Next");
    assert!(
        !exists(cx, "shortcut-global:home"),
        "ineligible actions have no Global control"
    );

    click(cx, id("shortcut-clear:next"));
    assert_eq!(edit(&commands), Some(Edit::Clear(Action::Next)));
    assert_eq!(
        label(cx, "shortcut:next"),
        "Next: Control+Right",
        "no guessed state before the runtime answers"
    );
    acknowledge(&view, cx, |s| s.assign(Action::Next, "", false).unwrap());
    assert_eq!(label(cx, "shortcut:next"), "Next: Unbound");

    click(cx, id("shortcut-reset:next"));
    assert_eq!(edit(&commands), Some(Edit::Reset(Action::Next)));
    assert_eq!(capturing(&view, cx), None);

    click(cx, id("shortcuts-global"));
    assert_eq!(edit(&commands), Some(Edit::GlobalEnabled(true)));
    click(cx, id("shortcut-global:mini"));
    assert_eq!(edit(&commands), Some(Edit::Global(Action::Mini, true)));
    acknowledge(&view, cx, |s| {
        s.global_enabled = true;
        s.global_actions.insert("mini".into());
    });
    cx.update(|w, _| {
        assert_eq!(
            find(w, &[], &id("shortcut-global:mini")).unwrap().checked(),
            Some(true)
        );
        assert_eq!(
            find(w, &[], &id("shortcuts-global")).unwrap().checked(),
            Some(true)
        );
        assert_eq!(
            find(w, &[], &id("shortcut-global:next")).unwrap().checked(),
            Some(false)
        );
    });
    click(cx, id("shortcut-global:mini"));
    assert_eq!(edit(&commands), Some(Edit::Global(Action::Mini, false)));
    click(cx, id("shortcuts-global"));
    assert_eq!(edit(&commands), Some(Edit::GlobalEnabled(false)));
}

#[gpui_kit::test]
fn reset_all_needs_the_second_step_exactly_as_slint(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 4);
    assert_eq!(label(cx, "shortcuts-reset-all"), "Reset all to defaults");
    assert!(!exists(cx, "shortcuts-reset-cancel"));
    click(cx, id("shortcuts-reset-all"));
    assert_eq!(edit(&commands), None, "the first step only arms");
    assert_eq!(
        label(cx, "shortcuts-reset-all"),
        "Confirm reset all shortcuts"
    );
    click(cx, id("shortcuts-reset-cancel"));
    assert_eq!(edit(&commands), None);
    assert_eq!(label(cx, "shortcuts-reset-all"), "Reset all to defaults");
    cx.update(|w, cx| assert!(view.read(cx).shortcut_reset_focus.is_focused(w)));
    click(cx, id("shortcuts-reset-all"));
    click(cx, id("shortcuts-reset-all"));
    assert_eq!(edit(&commands), Some(Edit::ResetAll));
    assert_eq!(edit(&commands), None);
    assert_eq!(label(cx, "shortcuts-reset-all"), "Reset all to defaults");
    // Leaving the section never leaves the destructive step armed.
    click(cx, id("shortcuts-reset-all"));
    click(cx, ("settings-category", 5usize));
    click(cx, ("settings-category", 4usize));
    assert_eq!(label(cx, "shortcuts-reset-all"), "Reset all to defaults");
}

#[gpui_kit::test]
fn capture_commits_cancels_and_never_leaks_or_stays_suspended(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 4);
    click(cx, id("shortcut-change:next"));
    assert_eq!(capturing(&view, cx), Some(Action::Next));
    cx.update(|w, cx| assert!(view.read(cx).shortcut_capture_focus.is_focused(w)));
    assert_eq!(
        label(cx, "shortcut-capture"),
        "Press a shortcut for Next",
        "the panel is named after its action"
    );

    // An invalid chord explains itself and keeps the panel; nothing reaches the app.
    for (key, error) in [
        ("k", "Include Control or Alt"),
        ("enter", "Reserved for the system or keyboard navigation"),
        ("ctrl--", "Unsupported key"),
        ("shift-left", "Shift+arrows are reserved for seek actions"),
    ] {
        cx.simulate_keystrokes(key);
        assert_eq!(label(cx, "shortcut-capture-error"), error, "{key}");
        assert_eq!(capturing(&view, cx), Some(Action::Next), "{key}");
        cx.update(|w, cx| assert!(view.read(cx).shortcut_capture_focus.is_focused(w)));
        assert!(!exists(cx, "shortcut-replace"), "{key}");
    }
    // Tab is keyboard navigation: it reaches Cancel inside the panel and is never a binding.
    cx.simulate_keystrokes("tab");
    cx.update(|w, _| {
        assert_eq!(
            find(w, &[], &id("shortcut-capture-cancel"))
                .unwrap()
                .focused(),
            Some(true)
        )
    });
    assert_eq!(capturing(&view, cx), Some(Action::Next));
    // A chord bound to another action is captured, not dispatched.
    cx.simulate_keystrokes("ctrl-5");
    assert_eq!(commands.pop(), None, "Go to Settings must not fire");
    assert_eq!(
        label(cx, "shortcut-capture-error"),
        "Already used by Go to Settings"
    );

    cx.simulate_keystrokes("escape");
    assert_eq!(capturing(&view, cx), None);
    assert_eq!(commands.pop(), None);
    cx.update(|w, cx| assert!(view.read(cx).shortcut_change_focus[1].is_focused(w)));
    // Dispatch is live again immediately after cancel.
    cx.simulate_keystrokes("ctrl-5");
    assert_eq!(commands.pop(), Some(UiCommand::Shortcut(Action::Settings)));

    click(cx, id("shortcut-change:next"));
    cx.simulate_keystrokes("ctrl-k");
    assert_eq!(
        edit(&commands),
        Some(Edit::Assign(Action::Next, "Ctrl+K".into(), false))
    );
    assert_eq!(commands.pop(), None);
    assert_eq!(capturing(&view, cx), None);
    assert!(!exists(cx, "shortcut-capture"));
    cx.update(|w, cx| assert!(view.read(cx).shortcut_change_focus[1].is_focused(w)));
    acknowledge(&view, cx, |s| {
        s.assign(Action::Next, "Ctrl+K", false).unwrap()
    });
    assert_eq!(label(cx, "shortcut:next"), "Next: Control+K");
    cx.update(|w, cx| view.update(cx, |s, cx| s.root_focus.focus(w, cx)));
    cx.simulate_keystrokes("ctrl-k");
    assert_eq!(commands.pop(), Some(UiCommand::Shortcut(Action::Next)));
    // A chord the Kit binds application-wide is still captured rather than run.
    click(cx, id("shortcut-change:mini"));
    cx.simulate_keystrokes("ctrl-shift-i");
    assert_eq!(
        edit(&commands),
        Some(Edit::Assign(Action::Mini, "Ctrl+Shift+I".into(), false))
    );
    // A held key repeating after the commit is not a second, live shortcut press.
    click(cx, id("shortcut-change:mini"));
    cx.simulate_event(gpui_kit::KeyDownEvent {
        keystroke: gpui_kit::Keystroke::parse("ctrl-5").unwrap(),
        is_held: true,
        prefer_character_input: false,
    });
    assert_eq!(commands.pop(), None);
    assert_eq!(capturing(&view, cx), Some(Action::Mini));
}

#[gpui_kit::test]
fn capture_conflict_replace_and_cancel_match_slint(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 4);
    click(cx, id("shortcut-change:next"));
    cx.simulate_keystrokes("space");
    assert_eq!(commands.pop(), None, "Play/pause must not fire");
    assert_eq!(
        label(cx, "shortcut-capture-error"),
        "Already used by Play/pause"
    );
    assert_eq!(label(cx, "shortcut-replace"), "Replace Next");
    // Tab reaches the conflict buttons; Enter activates the focused one.
    cx.simulate_keystrokes("tab");
    cx.update(|w, _| {
        assert_eq!(
            find(w, &[], &id("shortcut-replace")).unwrap().focused(),
            Some(true)
        )
    });
    full_key(cx, "enter");
    assert_eq!(
        edit(&commands),
        Some(Edit::Assign(Action::Next, "Space".into(), true))
    );
    assert_eq!(edit(&commands), None);
    assert_eq!(capturing(&view, cx), None);
    cx.update(|w, cx| assert!(view.read(cx).shortcut_change_focus[1].is_focused(w)));

    click(cx, id("shortcut-change:next"));
    cx.simulate_keystrokes("space");
    click(cx, id("shortcut-capture-cancel"));
    assert_eq!(edit(&commands), None, "cancel replaces nothing");
    assert_eq!(capturing(&view, cx), None);
    cx.update(|w, cx| assert!(view.read(cx).shortcut_change_focus[1].is_focused(w)));

    // Row Reset proposes the default and opens the same conflict panel.
    acknowledge(&view, cx, |s| {
        s.assign(Action::Next, "", false).unwrap();
        s.assign(Action::Previous, "Ctrl+Right", false).unwrap();
    });
    click(cx, id("shortcut-reset:next"));
    assert_eq!(edit(&commands), None);
    assert_eq!(capturing(&view, cx), Some(Action::Next));
    assert_eq!(
        label(cx, "shortcut-capture-error"),
        "Already used by Previous"
    );
    click(cx, id("shortcut-replace"));
    assert_eq!(
        edit(&commands),
        Some(Edit::Assign(Action::Next, "Ctrl+Right".into(), true))
    );
}

#[gpui_kit::test]
fn capture_ends_on_blur_navigation_account_failure_and_hide(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 4);
    type Leave = fn(&Entity<View>, &mut VisualTestContext);
    let cases: [(&str, Leave); 9] = [
        ("blur", |v, cx| {
            cx.update(|w, cx| v.update(cx, |s, cx| s.settings_tabs[4].focus(w, cx)));
            cx.update(|w, cx| w.draw(cx).clear(cx));
        }),
        ("category", |_, cx| click(cx, ("settings-category", 3usize))),
        ("other row", |_, cx| {
            click(cx, id("shortcut-change:previous"))
        }),
        ("page", |v, cx| {
            cx.update(|_, cx| {
                v.update(cx, |s, cx| {
                    s.apply(UiUpdate::Page(page(9, PageKind::Page)), cx)
                })
            })
        }),
        ("now playing", |v, cx| {
            cx.update(|w, cx| v.update(cx, |s, cx| s.open_now(w, cx)))
        }),
        ("suspended", |v, cx| {
            cx.update(|_, cx| {
                v.update(cx, |s, cx| {
                    s.apply(UiUpdate::Shortcuts(s.shortcuts.clone(), true), cx)
                })
            })
        }),
        ("account", |v, cx| {
            cx.update(|_, cx| v.update(cx, |s, cx| s.account_changed(7, cx)))
        }),
        ("hide", |v, cx| {
            cx.update(|_, cx| v.update(cx, |s, cx| s.leave_shortcuts(cx)))
        }),
        ("failure", |v, cx| {
            cx.update(|_, cx| v.update(cx, |s, cx| s.transport_error("gone".into(), cx)))
        }),
    ];
    for (name, leave) in cases {
        // Each case starts from a clean, mounted Shortcuts section.
        cx.update(|w, cx| {
            view.update(cx, |s, cx| {
                s.now_open = false;
                s.account_blocked = false;
                s.apply(UiUpdate::Shortcuts(Settings::default(), false), cx);
                s.apply(UiUpdate::Settings(settings()), cx);
                s.page = None;
                s.apply(UiUpdate::Page(page(1, PageKind::Settings)), cx);
                s.settings_category = 4;
                s.settings_tabs[4].focus(w, cx);
                cx.notify();
            })
        });
        click(cx, id("shortcut-change:next"));
        assert_eq!(capturing(&view, cx), Some(Action::Next), "{name}");
        leave(&view, cx);
        let expected = (name == "other row").then_some(Action::Previous);
        assert_eq!(capturing(&view, cx), expected, "{name}");
        assert!(
            !cx.update(|_, cx| view.read(cx).shortcut_capture.conflict),
            "{name}"
        );
        while commands.pop().is_some() {}
        if name == "other row" {
            cx.simulate_keystrokes("escape");
        }
        // Dispatch is live again, except where the app itself is suspended or failed.
        cx.update(|w, cx| view.update(cx, |s, cx| s.global_shortcut(Action::Next, false, w, cx)));
        let expected =
            (!matches!(name, "suspended" | "failure")).then_some(UiCommand::Shortcut(Action::Next));
        assert_eq!(commands.pop(), expected, "{name}");
    }
}

#[gpui_kit::test]
fn registered_global_key_is_proposed_while_capturing(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 4);
    click(cx, id("shortcut-change:next"));
    cx.update(|w, cx| view.update(cx, |s, cx| s.global_shortcut(Action::Mute, true, w, cx)));
    assert_eq!(
        commands.pop(),
        None,
        "the hotkey's own action must not fire"
    );
    assert_eq!(
        label(cx, "shortcut-capture-error"),
        "Already used by Mute toggle"
    );
    assert_eq!(capturing(&view, cx), Some(Action::Next));
    click(cx, id("shortcut-capture-cancel"));
    // Capturing an action with its own registered key simply keeps it.
    click(cx, id("shortcut-change:mute"));
    cx.update(|w, cx| view.update(cx, |s, cx| s.global_shortcut(Action::Mute, true, w, cx)));
    assert_eq!(
        edit(&commands),
        Some(Edit::Assign(Action::Mute, "Ctrl+M".into(), false))
    );
    assert_eq!(capturing(&view, cx), None);
    cx.update(|w, cx| view.update(cx, |s, cx| s.global_shortcut(Action::Mute, false, w, cx)));
    assert_eq!(commands.pop(), Some(UiCommand::Shortcut(Action::Mute)));
}

#[gpui_kit::test]
fn global_eligibility_and_registration_failures_show_per_row(cx: &mut TestAppContext) {
    let (view, cx, _commands, _rt) = setup(cx);
    open(&view, cx, 4);
    assert!(!exists(cx, "shortcut-status:next"));
    acknowledge(&view, cx, |s| {
        s.global_enabled = true;
        s.global_actions.insert("next".into());
        s.global_actions.insert("mini".into());
    });
    assert_eq!(
        label(cx, "shortcut-status:next"),
        "Global requires at least two modifiers"
    );
    assert!(!exists(cx, "shortcut-status:mini"));
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.shortcut_registration([Action::Mini].into(), cx);
            assert!(s.settings_error.is_some());
        })
    });
    assert_eq!(label(cx, "shortcut-status:mini"), "In use by another app");
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.shortcut_registration(Default::default(), cx);
            assert_eq!(
                s.settings_error, None,
                "a resolved failure clears its banner"
            );
        })
    });
    assert!(!exists(cx, "shortcut-status:mini"));
    cx.update(|_, cx| view.update(cx, |s, cx| s.hotkeys_unavailable(cx)));
    assert_eq!(
        label(cx, "shortcut-status:mini"),
        "Global shortcuts unavailable"
    );
    assert_eq!(
        label(cx, "shortcut-status:next"),
        "Global requires at least two modifiers"
    );
    acknowledge(&view, cx, |s| s.global_enabled = false);
    assert!(!exists(cx, "shortcut-status:mini"));
}

#[gpui_kit::test]
fn stale_conflict_never_replaces_a_newer_target(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 4);
    click(cx, id("shortcut-change:next"));
    cx.simulate_keystrokes("space");
    assert!(exists(cx, "shortcut-replace"));
    // The runtime moved on: the conflicting owner changed, then disappeared.
    acknowledge(&view, cx, |s| {
        s.assign(Action::PlayPause, "", false).unwrap();
        s.assign(Action::Mute, "Space", false).unwrap();
    });
    assert_eq!(
        label(cx, "shortcut-capture-error"),
        "Already used by Mute toggle"
    );
    acknowledge(&view, cx, |s| s.assign(Action::Mute, "", false).unwrap());
    assert!(!exists(cx, "shortcut-replace"));
    assert!(!exists(cx, "shortcut-capture-error"));
    assert_eq!(capturing(&view, cx), Some(Action::Next));
    cx.simulate_keystrokes("space");
    assert_eq!(
        edit(&commands),
        Some(Edit::Assign(Action::Next, "Space".into(), false))
    );
    // Same-destination edits never touch Back/Forward bookmarks or the category.
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert!(s.history_back.is_empty() && s.history_forward.is_empty());
        assert_eq!(s.settings_category, 4);
    });
}

fn studio(names: &[&str], selected: usize, user: bool, confirm: bool) -> studio_model::View {
    studio_model::View {
        settings: Default::default(),
        names: names.iter().map(|n| n.to_string()).collect(),
        selected,
        user_selected: user,
        confirm_delete: confirm,
        status: String::new(),
    }
}

#[gpui_kit::test]
fn studio_switches_fader_navigation_and_idle_meter(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 3);
    reply(&view, cx, studio(&["Flat"], 0, false, false));
    for (width, queue_open) in [(1280., false), (900., false), (900., true), (720., false)] {
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                s.apply(UiUpdate::QueueOpen(queue_open), cx);
                cx.notify();
            })
        });
        cx.simulate_resize(size(px(width), px(820.)));
        assert_eq!(
            label(cx, "output-meter"),
            "Output level: left 0 of 28, right 0 of 28"
        );
        cx.update(|w, cx| view.read(cx).bands[8].read(cx).focus.clone().focus(w, cx));
        cx.simulate_keystrokes("tab");
        cx.update(|w, cx| {
            assert!(view.read(cx).bands[9].read(cx).focus.is_focused(w));
            let scroll = &view.read(cx).studio_band_scroll;
            let last = scroll.bounds_for_item(10).unwrap();
            assert!(
                last.right() + scroll.offset().x <= scroll.bounds().right() + px(1.),
                "width {width}, last {last:?}, viewport {:?}, offset {:?}, max {:?}",
                scroll.bounds(),
                scroll.offset(),
                scroll.max_offset()
            );
        });
        cx.simulate_keystrokes("up");
        assert_eq!(
            commands.pop(),
            Some(UiCommand::AudioStudio(studio_model::Command::Band(9, 0.5)))
        );
        click(cx, "eq-enable");
        assert_eq!(
            commands.pop(),
            Some(UiCommand::AudioStudio(studio_model::Command::Enable(true)))
        );
    }
    // A real playback frame takes the on-demand measurement path; pausing clears both rows.
    for playing in [true, false] {
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                s.now.has_track = true;
                s.now.playing = playing;
                cx.notify();
            })
        });
        let meter = label(cx, "output-meter");
        assert!(meter.starts_with("Output level"));
        if !playing {
            assert_eq!(meter, "Output level: left 0 of 28, right 0 of 28");
        }
    }
}

#[gpui_kit::test]
fn studio_reset_is_immediate_and_delete_confirmation_mirrors_runtime(cx: &mut TestAppContext) {
    use studio_model::Command;
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 3);
    // A user preset named like a button must not confuse identities.
    let names = ["Flat", "Cancel"];
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::AudioStudio(studio(&names, 1, true, false)), cx);
            cx.notify();
        })
    });
    click(cx, "eq-reset");
    assert_eq!(
        commands.pop(),
        Some(UiCommand::AudioStudio(Command::Reset)),
        "Slint resets without a confirmation"
    );
    reply(&view, cx, studio(&names, 1, true, false));
    cx.update(|_, cx| assert!(view.read(cx).popup.is_none()));

    click(cx, "preset-delete");
    assert_eq!(
        commands.pop(),
        Some(UiCommand::AudioStudio(Command::Delete))
    );
    assert!(
        !exists(cx, "preset-delete-confirm"),
        "the confirmation is the runtime's, not inferred from the click"
    );
    cx.update(|_, cx| assert!(view.read(cx).popup.is_none()));
    reply(&view, cx, studio(&names, 1, true, true));
    assert_eq!(label(cx, "preset-delete-confirm"), "Confirm delete preset");
    click(cx, "preset-delete-cancel");
    assert_eq!(
        commands.pop(),
        Some(UiCommand::AudioStudio(Command::CancelDelete)),
        "Cancel is the action, never the preset named Cancel"
    );
    assert_eq!(commands.pop(), None);
    cx.update(|w, cx| assert!(view.read(cx).preset_delete_focus.is_focused(w)));
    // The runtime cleared the pending delete when it handled Cancel; the mirror has not caught up.
    click(cx, ("preset", 1usize));
    assert_eq!(
        commands.pop(),
        Some(UiCommand::AudioStudio(Command::Select("Cancel".into())))
    );
    click(cx, "preset-delete-confirm");
    assert_eq!(
        commands.pop(),
        None,
        "a queued Studio command retires the frame's confirmation"
    );
    reply(&view, cx, studio(&names, 1, true, false));
    click(cx, "preset-delete");
    assert_eq!(
        commands.pop(),
        Some(UiCommand::AudioStudio(Command::Delete))
    );
    reply(&view, cx, studio(&names, 1, true, true));
    click(cx, "preset-delete-confirm");
    assert_eq!(
        commands.pop(),
        Some(UiCommand::AudioStudio(Command::ConfirmDelete))
    );
    // The runtime retires the confirmation; focus stays on a mounted control.
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(
                UiUpdate::AudioStudio(studio(&["Flat"], 0, false, false)),
                cx,
            );
            cx.notify();
        })
    });
    assert!(!exists(cx, "preset-delete-confirm"));
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.update(|w, cx| assert!(view.read(cx).root_focus.contains_focused(w, cx)));
}

#[gpui_kit::test]
fn studio_status_mirrors_validation_and_live_apply_failure(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 3);
    for status in [
        "",
        "Preset names need 1–40 characters",
        ytm_player::studio::FALLBACK_STATUS,
    ] {
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                let mut v = studio(&["Flat"], 0, false, false);
                v.settings.enabled = true;
                v.status = status.into();
                s.apply(UiUpdate::AudioStudio(v), cx);
                cx.notify();
            })
        });
        assert_eq!(label(cx, "studio-status"), status);
        // A failed live apply keeps the saved settings and the controls usable.
        cx.update(|w, _| {
            let enable = find(w, &[], &id("eq-enable")).unwrap();
            assert_eq!(enable.label(), Some("Equalizer"));
            assert_eq!(enable.checked(), Some(true));
            assert_ne!(enable.disabled(), Some(true));
        });
    }
    click(cx, "preset-editor");
    click(cx, "preset-save");
    assert_eq!(
        commands.pop(),
        Some(UiCommand::AudioStudio(studio_model::Command::SaveAs(
            String::new()
        ))),
        "the runtime validates the name; the view does not pre-judge it"
    );
}

fn extension(
    id: &str,
    name: &str,
    status: &str,
    enabled: bool,
    valid: bool,
) -> ytm_extensions::Row {
    ytm_extensions::Row {
        id: id.into(),
        name: name.into(),
        version: "1".into(),
        description: "Local synthetic extension".into(),
        status: status.into(),
        enabled,
        valid,
    }
}

#[gpui_kit::test]
fn extension_empty_busy_invalid_and_consent_states_mirror_runtime(cx: &mut TestAppContext) {
    use ytm_extensions::{Action as Ext, Confirmation, State};
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 7);
    let rows = vec![
        extension("ok", "Cancel", "Disabled", false, true),
        extension(
            "bad",
            "Broken",
            "Invalid manifest: missing entry",
            false,
            false,
        ),
        extension("failed", "Crashed", "Failed: exited", true, true),
    ];
    let state = |confirmation: Option<&str>| State {
        rows: rows.clone(),
        confirmation: confirmation.map(|id| Confirmation {
            id: id.into(),
            text: "Extensions are separate programs that run on your PC.".into(),
            serial: 5,
        }),
        ..Default::default()
    };
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::Extensions(state(None)), cx);
            cx.notify();
        })
    });
    // Invalid manifests cannot be enabled; the reason is on the control.
    cx.update(|w, _| {
        let bad = find(w, &[], &id("extension:bad")).unwrap();
        assert_eq!(bad.disabled(), Some(true));
        assert_ne!(
            find(w, &[], &id("extension:ok")).unwrap().disabled(),
            Some(true)
        );
    });
    click(cx, id("extension:bad"));
    assert_eq!(commands.pop(), None);
    assert!(exists(cx, "extension-error:failed"));
    assert!(!exists(cx, "extension-error:ok"));

    click(cx, id("extension:ok"));
    assert_eq!(
        commands.pop(),
        Some(UiCommand::Extension(Ext::Toggle("ok".into(), true)))
    );
    // With that toggle unanswered, another extension action is still sent (no dropped click).
    click(cx, id("extensions-rescan"));
    assert_eq!(commands.pop(), Some(UiCommand::Extension(Ext::Rescan)));
    // Busy host: the runtime re-publishes the unchanged rows and a toast; nothing is guessed.
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::Extensions(state(None)), cx);
            s.apply(
                UiUpdate::Toast(Some("Extensions are busy. Try again.".into())),
                cx,
            );
            cx.notify();
        })
    });
    cx.update(|w, cx| {
        assert_eq!(
            find(w, &[], &id("extension:ok")).unwrap().checked(),
            Some(false)
        );
        assert_eq!(view.read(cx).status, "Extensions are busy. Try again.");
        assert!(find(w, &[], &id("extension-confirm")).is_none());
    });

    // Consent for an extension named "Cancel": the two actions stay distinct.
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::Extensions(state(Some("ok"))), cx);
            cx.notify();
        })
    });
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.update(|w, cx| assert!(view.read(cx).extension_consent_focus.is_focused(w)));
    click(cx, id("extension-cancel"));
    assert_eq!(commands.pop(), Some(UiCommand::Extension(Ext::Cancel)));
    // Nothing is held app-side: with Cancel still in flight, Confirm is sent at once and carries
    // the identity of the consent shown; the host grants nothing if it no longer matches.
    click(cx, id("extension-confirm"));
    assert_eq!(commands.pop(), Some(UiCommand::Extension(Ext::Confirm(5))));
    assert_eq!(commands.pop(), None);
    // Retired consent leaves focus on a mounted control.
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::Extensions(state(None)), cx);
            cx.notify();
        })
    });
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.update(|w, cx| {
        assert!(find(w, &[], &id("extension-confirm")).is_none());
        assert!(view.read(cx).root_focus.contains_focused(w, cx));
    });
}

// Audit r1 regressions (P115D-R1-001..004): a click delivered through a frame that was rendered
// before the state it refers to changed. The raw events hit the old frame; nothing is redrawn.
fn stale_click(
    w: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
    position: gpui_kit::Point<gpui_kit::Pixels>,
) {
    w.dispatch_event(
        gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
            button: gpui_kit::MouseButton::Left,
            position,
            modifiers: Default::default(),
            click_count: 1,
            first_mouse: false,
        }),
        cx,
    );
    w.dispatch_event(
        gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
            button: gpui_kit::MouseButton::Left,
            position,
            modifiers: Default::default(),
            click_count: 1,
        }),
        cx,
    );
}
fn center(w: &mut gpui_kit::Window, name: &str) -> gpui_kit::Point<gpui_kit::Pixels> {
    find(w, &[], &id(name))
        .unwrap_or_else(|| panic!("missing {name}"))
        .bounds()
        .center()
}

#[gpui_kit::test]
fn r1_001_retired_change_must_not_rearm_capture(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 4);
    cx.update(|w, cx| {
        let position = center(w, "shortcut-change:next");
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::Page(page(2, PageKind::Page)), cx)
        });
        stale_click(w, cx, position);
        assert_eq!(
            view.read(cx).shortcut_capture.action,
            None,
            "not even until the next frame"
        );
    });
    for _ in 0..2 {
        cx.update(|w, cx| w.draw(cx).clear(cx));
    }
    assert_eq!(
        capturing(&view, cx),
        None,
        "late Change must not arm capture off the Shortcuts page"
    );
    cx.simulate_keystrokes("ctrl-5");
    assert_eq!(commands.pop(), Some(UiCommand::Shortcut(Action::Settings)));
}

#[gpui_kit::test]
fn r1_001_capture_never_survives_a_frame_off_the_shortcuts_section(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 4);
    type Elsewhere = fn(&mut View);
    let cases: [(&str, Elsewhere); 3] = [
        ("other category", |s| s.settings_category = 3),
        ("other page", |s| s.page = Some(page(1, PageKind::Page))),
        ("now playing", |s| s.now_open = true),
    ];
    for (name, elsewhere) in cases {
        // Force the state no code path should produce; the top-level render still reconciles it.
        cx.update(|w, cx| {
            view.update(cx, |s, cx| {
                elsewhere(s);
                s.shortcut_capture.action = Some(Action::Next);
                s.shortcut_reset_confirm = true;
                s.shortcut_capture_focus.focus(w, cx);
                cx.notify();
            })
        });
        cx.update(|w, cx| w.draw(cx).clear(cx));
        assert_eq!(capturing(&view, cx), None, "{name}");
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                assert!(!s.shortcut_reset_confirm, "{name}");
                s.now_open = false;
                s.page = Some(page(1, PageKind::Settings));
                s.settings_category = 4;
                cx.notify();
            })
        });
        cx.update(|w, cx| w.draw(cx).clear(cx));
    }
    assert_eq!(commands.pop(), None);
    // The section still works after all of that.
    click(cx, id("shortcut-change:next"));
    assert_eq!(capturing(&view, cx), Some(Action::Next));
}

#[gpui_kit::test]
fn r1_001_leftover_capture_off_section_intercepts_nothing_before_render(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 4);
    click(cx, id("shortcut-change:next"));
    assert_eq!(capturing(&view, cx), Some(Action::Next));
    cx.update(|w, cx| {
        // A section change that skipped `leave_shortcuts`; no frame has been drawn since.
        view.update(cx, |s, _| s.settings_category = 3);
        assert!(!view.read(cx).capturing(), "dispatch is not suspended");
        w.dispatch_event(
            gpui_kit::PlatformInput::KeyDown(gpui_kit::KeyDownEvent {
                keystroke: gpui_kit::Keystroke::parse("ctrl-5").unwrap(),
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        );
    });
    assert_eq!(
        commands.pop(),
        Some(UiCommand::Shortcut(Action::Settings)),
        "the chord runs its action instead of being captured"
    );
    cx.update(|w, cx| w.draw(cx).clear(cx));
    assert_eq!(capturing(&view, cx), None);
}

#[gpui_kit::test]
fn r1_003_replace_must_not_remove_new_conflict_owner(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 4);
    click(cx, id("shortcut-change:next"));
    cx.simulate_keystrokes("space");
    assert_eq!(
        label(cx, "shortcut-capture-error"),
        "Already used by Play/pause"
    );
    cx.update(|w, cx| {
        let position = center(w, "shortcut-replace");
        view.update(cx, |s, cx| {
            let mut next = s.shortcuts.clone();
            next.assign(Action::PlayPause, "", false).unwrap();
            next.assign(Action::Mute, "Space", false).unwrap();
            s.apply(UiUpdate::Shortcuts(next, false), cx);
        });
        stale_click(w, cx, position);
    });
    assert_eq!(
        commands.pop(),
        None,
        "the old Play/pause confirmation must not unbind Mute"
    );
    // The refreshed panel names the new owner and its own Replace works.
    assert_eq!(
        label(cx, "shortcut-capture-error"),
        "Already used by Mute toggle"
    );
    click(cx, id("shortcut-replace"));
    assert_eq!(
        edit(&commands),
        Some(Edit::Assign(Action::Next, "Space".into(), true))
    );
}

#[gpui_kit::test]
fn r1_002_studio_retired_confirm_must_send_nothing(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 3);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(
                UiUpdate::AudioStudio(studio(&["Flat", "A"], 1, true, true)),
                cx,
            );
            cx.notify();
        })
    });
    cx.update(|w, cx| {
        let position = center(w, "preset-delete-confirm");
        view.update(cx, |s, cx| {
            s.apply(
                UiUpdate::AudioStudio(studio(&["Flat", "A"], 1, true, false)),
                cx,
            )
        });
        stale_click(w, cx, position);
    });
    assert_eq!(commands.pop(), None);
}

/// The view the runtime publishes (`studio_model::State::view`) with `selected` pending delete.
fn pending_delete(selected: &str) -> studio_model::View {
    let mut settings = ytm_player::studio::StudioSettings::default();
    settings.save_as("A").unwrap();
    settings.save_as("B").unwrap();
    settings.select(selected);
    assert_eq!(settings.selected_preset, selected);
    let names: Vec<_> = settings.presets().into_iter().map(|p| p.name).collect();
    studio_model::View {
        selected: names.iter().position(|n| n == selected).unwrap(),
        names,
        settings,
        user_selected: true,
        confirm_delete: true,
        status: String::new(),
    }
}

#[gpui_kit::test]
fn r1_002_studio_confirm_must_not_delete_new_target(cx: &mut TestAppContext) {
    use studio_model::Command;
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 3);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::AudioStudio(pending_delete("A")), cx);
            cx.notify();
        })
    });
    cx.update(|w, cx| {
        let position = center(w, "preset-delete-confirm");
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::AudioStudio(pending_delete("B")), cx)
        });
        stale_click(w, cx, position);
    });
    // The runtime's ConfirmDelete is unqualified and would delete B, so nothing may be sent.
    assert_eq!(
        commands.pop(),
        None,
        "old A confirmation must not reach the runtime while B is pending"
    );
    // The row rendered for B confirms B.
    click(cx, "preset-delete-confirm");
    assert_eq!(
        commands.pop(),
        Some(UiCommand::AudioStudio(Command::ConfirmDelete))
    );
    // Rename and Delete act on the runtime's selected preset: a retired frame's button is inert.
    for name in ["preset-rename", "preset-delete"] {
        cx.update(|w, cx| {
            let position = center(w, name);
            view.update(cx, |s, cx| {
                s.apply(UiUpdate::AudioStudio(pending_delete("A")), cx)
            });
            stale_click(w, cx, position);
        });
        assert_eq!(commands.pop(), None, "{name}");
        cx.update(|w, cx| w.draw(cx).clear(cx));
    }
}

#[gpui_kit::test]
fn r1_004_reset_all_must_retire_on_newer_settings(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 4);
    click(cx, id("shortcuts-reset-all"));
    assert_eq!(commands.pop(), None);
    cx.update(|w, cx| {
        let position = center(w, "shortcuts-reset-all");
        view.update(cx, |s, cx| {
            let mut next = s.shortcuts.clone();
            next.assign(Action::Next, "F7", false).unwrap();
            s.apply(UiUpdate::Shortcuts(next, false), cx);
        });
        stale_click(w, cx, position);
    });
    assert_eq!(
        commands.pop(),
        None,
        "old confirmation must not reset newer shortcut state"
    );
    // The newer settings disarmed it: the next frame shows the first step again.
    assert_eq!(label(cx, "shortcuts-reset-all"), "Reset all to defaults");
    assert!(!exists(cx, "shortcuts-reset-cancel"));
    click(cx, id("shortcuts-reset-all"));
    assert_eq!(commands.pop(), None);
    click(cx, id("shortcuts-reset-all"));
    assert_eq!(edit(&commands), Some(Edit::ResetAll));
}

#[gpui_kit::test]
fn r1_004_first_reset_callback_cannot_confirm_same_frame(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 4);
    cx.update(|w, cx| {
        let position = center(w, "shortcuts-reset-all");
        stale_click(w, cx, position);
        assert!(view.read(cx).shortcut_reset_confirm);
        stale_click(w, cx, position);
    });
    assert_eq!(
        commands.pop(),
        None,
        "a callback rendered as first step cannot execute the destructive second step"
    );
    // Still armed by the one real first step; the rendered Confirm step then confirms.
    assert_eq!(
        label(cx, "shortcuts-reset-all"),
        "Confirm reset all shortcuts"
    );
    click(cx, id("shortcuts-reset-all"));
    assert_eq!(edit(&commands), Some(Edit::ResetAll));
}

#[gpui_kit::test]
fn variant_stale_extension_confirm_never_enables_a_newer_consent(cx: &mut TestAppContext) {
    use ytm_extensions::{Action as Ext, Confirmation, State};
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 7);
    let state = |confirmation: Option<&str>| State {
        rows: vec![
            extension("a", "A", "Disabled", false, true),
            extension("b", "B", "Disabled", false, true),
        ],
        confirmation: confirmation.map(|id| Confirmation {
            id: id.into(),
            text: format!("Consent for {id}"),
            serial: if id == "a" { 1 } else { 2 },
        }),
        ..Default::default()
    };
    for newer in [Some("b"), None] {
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                s.apply(UiUpdate::Extensions(state(Some("a"))), cx);
                cx.notify();
            })
        });
        cx.update(|w, cx| w.draw(cx).clear(cx));
        cx.update(|w, cx| {
            let position = center(w, "extension-confirm");
            view.update(cx, |s, cx| s.apply(UiUpdate::Extensions(state(newer)), cx));
            stale_click(w, cx, position);
        });
        assert_eq!(
            commands.pop(),
            None,
            "consent shown for a, runtime now at {newer:?}"
        );
    }
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::Extensions(state(Some("b"))), cx);
            cx.notify();
        })
    });
    click(cx, id("extension-confirm"));
    assert_eq!(commands.pop(), Some(UiCommand::Extension(Ext::Confirm(2))));
}

/// P115D-R1-005 product check: 900 physical px at 168 DPI is ~514 logical px, where the horizontal
/// category strip clips Shortcuts and Extensions. Both stay reachable by pointer and by keyboard.
#[gpui_kit::test]
fn r1_005_narrow_175_percent_strip_reaches_shortcuts_and_extensions(cx: &mut TestAppContext) {
    let (view, cx, _commands, _rt) = setup(cx);
    cx.simulate_resize(size(px(514.), px(800.)));
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::Settings(settings()), cx);
            s.apply(UiUpdate::Page(page(1, PageKind::Settings)), cx);
            cx.notify();
        })
    });
    cx.update(|w, cx| w.draw(cx).clear(cx));
    let bounds = |cx: &mut VisualTestContext, name: ElementId| {
        cx.update(|w, _| find(w, &[], &name).unwrap().bounds())
    };
    let viewport = cx.update(|_, cx| view.read(cx).settings_category_scroll.bounds());
    let inside = |b: gpui_kit::Bounds<gpui_kit::Pixels>| {
        b.left() >= viewport.left() && b.right() <= viewport.right()
    };
    let over_strip = gpui_kit::point(
        px(300.),
        bounds(cx, ("settings-category", 0usize).into()).center().y,
    );
    assert!(
        !inside(bounds(cx, ("settings-category", 4usize).into())),
        "clipped at first"
    );
    // Pointer: a plain wheel over the strip scrolls it sideways until the tab can be clicked.
    for (target, name) in [(4usize, "Shortcuts"), (7, "Extensions")] {
        let mut steps = 0;
        while !inside(bounds(cx, ("settings-category", target).into())) {
            steps += 1;
            assert!(steps < 40, "tab {target} never scrolled into view");
            cx.simulate_event(gpui_kit::ScrollEvent {
                position: over_strip,
                delta: gpui_kit::ScrollDelta::Pixels(gpui_kit::point(px(0.), -px(40.))),
                ..Default::default()
            });
            cx.update(|w, cx| w.draw(cx).clear(cx));
        }
        let at = bounds(cx, ("settings-category", target).into()).center();
        cx.update(|w, cx| stale_click(w, cx, at));
        cx.update(|w, cx| w.draw(cx).clear(cx));
        assert_eq!(cx.update(|_, cx| view.read(cx).settings_category), target);
        assert_eq!(label(cx, "settings-panel"), format!("Settings: {name}"));
    }
    // Keyboard: the selected tab is the tab stop; arrows move and reveal.
    cx.simulate_keystrokes("home");
    cx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(inside(bounds(cx, ("settings-category", 0usize).into())));
    for (keys, target) in [
        ("right right right right", 4usize),
        ("right right right", 7),
    ] {
        cx.simulate_keystrokes(keys);
        cx.update(|w, cx| w.draw(cx).clear(cx));
        assert_eq!(cx.update(|_, cx| view.read(cx).settings_category), target);
        cx.update(|w, cx| assert!(view.read(cx).settings_tabs[target].is_focused(w)));
        let tab = bounds(cx, ("settings-category", target).into());
        assert!(inside(tab), "{target}: {tab:?}");
    }
}

// Audit r2 regressions (P115D-R1-002 queued, P115D-R2-001..003). Several clicks reach one rendered
// frame before the runtime answers. The ports keep the auditor's assertions; where the auditor
// applied the commands to a runtime through test helpers inside `crates/app-runtime`, the port
// asserts the exact command list the UI emits.

/// The runtime's Studio preset semantics (`AppModel::studio_command`) for the commands these
/// tests replay: every command but ConfirmDelete clears the pending delete.
fn replay_studio(view: &studio_model::View, commands: &[UiCommand]) -> Vec<String> {
    let (mut s, mut pending) = (
        view.settings.clone(),
        view.confirm_delete
            .then(|| view.settings.selected_preset.clone()),
    );
    for command in commands {
        let UiCommand::AudioStudio(command) = command else {
            panic!("unexpected {command:?}")
        };
        if *command != studio_model::Command::ConfirmDelete {
            pending = None;
        }
        match command {
            studio_model::Command::Select(name) => {
                s.select(name);
            }
            studio_model::Command::Delete => {
                if s.user_presets.iter().any(|p| p.name == s.selected_preset) {
                    pending = Some(s.selected_preset.clone());
                }
            }
            studio_model::Command::ConfirmDelete => {
                if pending.take().as_ref() == Some(&s.selected_preset) {
                    s.delete_selected();
                }
            }
            other => panic!("not replayed: {other:?}"),
        }
    }
    s.user_presets.into_iter().map(|p| p.name).collect()
}
fn drain(commands: &super::Commands) -> Vec<UiCommand> {
    std::iter::from_fn(|| commands.pop()).collect()
}

#[gpui_kit::test]
fn r2_queued_studio_selection_must_retire_old_delete_and_confirm(cx: &mut TestAppContext) {
    use studio_model::Command;
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 3);
    let older = pending_delete("A");
    let b = older.names.iter().position(|n| n == "B").unwrap();
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::AudioStudio(older.clone()), cx);
            cx.notify();
        })
    });
    cx.update(|w, cx| {
        let select_b = find(w, &[], &ElementId::from(("preset", b)))
            .unwrap()
            .bounds()
            .center();
        let delete_a = center(w, "preset-delete");
        let confirm_a = center(w, "preset-delete-confirm");
        stale_click(w, cx, select_b);
        // Runtime commands are queued. No mirrored response/layout has arrived yet.
        stale_click(w, cx, delete_a);
        stale_click(w, cx, confirm_a);
    });
    let queued = drain(&commands);
    assert_eq!(
        queued,
        [UiCommand::AudioStudio(Command::Select("B".into()))],
        "old A Delete/Confirm frame must not follow the queued selection"
    );
    let remaining = replay_studio(&older, &queued);
    assert!(
        remaining.iter().any(|name| name == "B"),
        "old A Delete/Confirm frame deleted B while its update was still queued"
    );
    // No re-arming on the stale mirror: a redraw still shows A pending, and stays inert.
    cx.update(|w, cx| w.draw(cx).clear(cx));
    for name in ["preset-rename", "preset-delete", "preset-delete-confirm"] {
        click(cx, name);
        assert_eq!(commands.pop(), None, "{name} on the redrawn stale frame");
    }
    // An unrelated settings push still showing A pending is no proof either.
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::AudioStudio(pending_delete("A")), cx);
            cx.notify();
        })
    });
    click(cx, "preset-delete-confirm");
    assert_eq!(commands.pop(), None, "observation without the barrier");
    // The runtime's answer and the barrier: B selected, nothing pending. B can now be deleted.
    let mut answered = pending_delete("B");
    answered.confirm_delete = false;
    reply(&view, cx, answered);
    assert!(!exists(cx, "preset-delete-confirm"));
    click(cx, "preset-delete");
    assert_eq!(
        commands.pop(),
        Some(UiCommand::AudioStudio(Command::Delete))
    );
    reply(&view, cx, pending_delete("B"));
    click(cx, "preset-delete-confirm");
    assert_eq!(
        commands.pop(),
        Some(UiCommand::AudioStudio(Command::ConfirmDelete))
    );
}

#[gpui_kit::test]
fn r2_studio_command_error_still_rearms_after_the_barrier(cx: &mut TestAppContext) {
    use studio_model::Command;
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 3);
    reply(&view, cx, pending_delete("A"));
    // A rejected rename leaves the runtime state as it was (status only, or no change at all);
    // the barrier still arrives, so the confirmation is usable again rather than inert forever.
    click(cx, "preset-rename");
    assert!(matches!(
        commands.pop(),
        Some(UiCommand::AudioStudio(Command::Rename(_)))
    ));
    click(cx, "preset-delete-confirm");
    assert_eq!(commands.pop(), None, "unproved rename");
    settle(&view, cx);
    click(cx, "preset-delete-confirm");
    assert_eq!(
        commands.pop(),
        Some(UiCommand::AudioStudio(Command::ConfirmDelete)),
        "the barrier re-arms without any new observation"
    );
}

struct NoopExtensionBackend;
impl ytm_extensions::protocol::Backend for NoopExtensionBackend {
    fn command(
        &self,
        _: ytm_extensions::protocol::Command,
    ) -> ytm_extensions::protocol::Job<'_, Result<(), ()>> {
        Box::pin(async { Err(()) })
    }
}
async fn extension_state(
    host: &ytm_extensions::Host,
    predicate: impl Fn(&ytm_extensions::State) -> bool,
) -> ytm_extensions::State {
    let mut receiver = host.state();
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let state = receiver.borrow().clone();
            if predicate(&state) {
                return state;
            }
            receiver.changed().await.unwrap();
        }
    })
    .await
    .expect("synthetic extension host state")
}

#[gpui_kit::test]
fn r2_queued_extension_toggle_must_retire_old_consent(cx: &mut TestAppContext) {
    use ytm_extensions::{Action as Ext, Host};
    let (view, cx, commands, rt) = setup(cx);
    // Two local synthetic manifests. Host readiness stays false: no extension process can start.
    let root = tempfile::tempdir().unwrap();
    for (id, name) in [("audit-a", "A"), ("audit-b", "B")] {
        let dir = root.path().join(id);
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(
            dir.join("extension.toml"),
            format!(
                "id = '{id}'\nname = '{name}'\nversion = '1'\napi_version = 1\nnode = 'fake.mjs'\ncapabilities = []\n"
            ),
        )
        .unwrap();
        std::fs::write(dir.join("fake.mjs"), "// Never executed.\n").unwrap();
    }
    let host = {
        let _guard = rt.enter();
        Host::start(
            root.path().to_owned(),
            root.path().join("node-never-run.exe"),
            Default::default(),
            std::sync::Arc::new(NoopExtensionBackend),
            false,
        )
    };
    rt.block_on(extension_state(&host, |s| {
        s.rows.len() == 2 && s.rows.iter().all(|r| r.valid)
    }));
    assert!(host.action(Ext::Toggle("audit-a".into(), true)));
    let older = rt.block_on(extension_state(&host, |s| {
        s.confirmation.as_ref().is_some_and(|c| c.id == "audit-a")
    }));
    open(&view, cx, 7);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::Extensions(older.clone()), cx);
            cx.notify();
        })
    });
    cx.update(|w, cx| {
        let enable_b = center(w, "extension:audit-b");
        let confirm_a = center(w, "extension-confirm");
        stale_click(w, cx, enable_b);
        // Host replies are deliberately not delivered to the view before this old-frame click.
        stale_click(w, cx, confirm_a);
    });
    // No app-side hold any more: the old frame's Confirm is sent, but it carries A's identity.
    let a = older.confirmation.as_ref().unwrap().serial;
    let queued = drain(&commands);
    assert_eq!(
        queued,
        [
            UiCommand::Extension(Ext::Toggle("audit-b".into(), true)),
            UiCommand::Extension(Ext::Confirm(a)),
        ]
    );
    for command in queued {
        let UiCommand::Extension(action) = command else {
            unreachable!()
        };
        assert!(host.action(action));
    }
    // A re-request of B queued behind them (FIFO) proves the host processed both.
    let first_b = rt.block_on(extension_state(&host, |s| {
        s.confirmation.as_ref().is_some_and(|c| c.id == "audit-b")
    }));
    let first_b = first_b.confirmation.unwrap().serial;
    assert!(host.action(Ext::Toggle("audit-b".into(), true)));
    let state = rt.block_on(extension_state(&host, |s| {
        s.confirmation
            .as_ref()
            .is_some_and(|c| c.id == "audit-b" && c.serial != first_b)
    }));
    let enabled_b = state.preferences.get("audit-b").is_some_and(|c| c.enabled);
    // The stale A frame redrawn before the host's answer: its Confirm still names A.
    cx.update(|w, cx| w.draw(cx).clear(cx));
    click(cx, id("extension-confirm"));
    let stale = commands.pop();
    assert_eq!(stale, Some(UiCommand::Extension(Ext::Confirm(a))));
    assert!(host.action(Ext::Confirm(a)));
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::Extensions(state.clone()), cx);
            cx.notify();
        })
    });
    let b = state.confirmation.as_ref().unwrap().serial;
    click(cx, id("extension-confirm"));
    assert_eq!(commands.pop(), Some(UiCommand::Extension(Ext::Confirm(b))));
    assert!(host.action(Ext::Confirm(b)));
    let granted = rt.block_on(extension_state(&host, |s| s.confirmation.is_none()));
    rt.block_on(host.finish());
    assert!(
        !enabled_b,
        "old A consent granted enable permission to B while its reply was queued"
    );
    assert!(
        granted
            .preferences
            .get("audit-b")
            .is_some_and(|c| c.enabled)
    );
    assert!(
        !granted
            .preferences
            .get("audit-a")
            .is_some_and(|c| c.enabled)
    );
}

/// P115D-R3-001, the auditor's reproduction with the real host and real GPUI callbacks: an old
/// "run without app permissions" consent, clicked after invalid→valid manifest churn and a re-read
/// that added `read.queue`, must not grant `read.queue`. Host readiness stays false throughout.
#[gpui_kit::test]
fn r3_001_old_no_permission_confirm_never_grants_unshown_read_queue(cx: &mut TestAppContext) {
    use ytm_extensions::{Action as Ext, Host, manifest::Capability};
    let (view, cx, commands, rt) = setup(cx);
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("audit-a");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(
        dir.join("fake.mjs"),
        "// Never executed; readiness false.
",
    )
    .unwrap();
    let manifest = |caps: &str| {
        format!(
            "id='audit-a'
name='A'
version='1'
api_version=1
node='fake.mjs'
capabilities=[{caps}]
"
        )
    };
    std::fs::write(dir.join("extension.toml"), manifest("")).unwrap();
    let host = {
        let _guard = rt.enter();
        Host::start(
            root.path().to_owned(),
            root.path().join("never-run.exe"),
            Default::default(),
            std::sync::Arc::new(NoopExtensionBackend),
            false,
        )
    };
    let wait = |predicate: &dyn Fn(&ytm_extensions::State) -> bool| {
        rt.block_on(extension_state(&host, predicate))
    };
    let show = |cx: &mut VisualTestContext, state: ytm_extensions::State| {
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                s.apply(UiUpdate::Extensions(state), cx);
                cx.notify();
            })
        })
    };
    let initial = wait(&|s| s.rows.len() == 1 && s.rows[0].valid);
    open(&view, cx, 7);
    show(cx, initial);
    cx.update(|w, cx| {
        let scan = center(w, "extensions-rescan");
        let enable = center(w, "extension:audit-a");
        stale_click(w, cx, scan);
        stale_click(w, cx, scan);
        stale_click(w, cx, enable);
    });
    assert_eq!(
        drain(&commands),
        [
            UiCommand::Extension(Ext::Rescan),
            UiCommand::Extension(Ext::Rescan),
            UiCommand::Extension(Ext::Toggle("audit-a".into(), true)),
        ]
    );
    // The host takes that stream with an invalid, then a valid no-permission manifest.
    std::fs::write(dir.join("extension.toml"), "invalid synthetic manifest").unwrap();
    assert!(host.action(Ext::Rescan));
    let invalid = wait(&|s| s.rows.len() == 1 && !s.rows[0].valid);
    std::fs::write(dir.join("extension.toml"), manifest("")).unwrap();
    assert!(host.action(Ext::Rescan));
    let valid = wait(&|s| s.rows[0].valid && s.confirmation.is_none());
    assert!(host.action(Ext::Toggle("audit-a".into(), true)));
    let low = wait(&|s| s.confirmation.is_some());
    assert!(
        low.confirmation
            .as_ref()
            .unwrap()
            .text
            .contains("run without app permissions")
    );
    // Delayed snapshots arrive; the old frame queues another scan and enable meanwhile.
    cx.update(|w, cx| {
        let scan = center(w, "extensions-rescan");
        let enable = center(w, "extension:audit-a");
        view.update(cx, |s, cx| s.apply(UiUpdate::Extensions(invalid), cx));
        stale_click(w, cx, scan);
        stale_click(w, cx, enable);
    });
    assert_eq!(
        drain(&commands),
        [
            UiCommand::Extension(Ext::Rescan),
            UiCommand::Extension(Ext::Toggle("audit-a".into(), true)),
        ]
    );
    show(cx, valid);
    show(cx, low.clone());
    // The host re-reads `read.queue` and re-requests consent; that snapshot is withheld.
    std::fs::write(dir.join("extension.toml"), manifest("'read.queue'")).unwrap();
    assert!(host.action(Ext::Rescan));
    wait(&|s| s.confirmation.is_none());
    assert!(host.action(Ext::Toggle("audit-a".into(), true)));
    let high = wait(&|s| {
        s.confirmation
            .as_ref()
            .is_some_and(|c| c.text.contains("read the queue"))
    });
    click(cx, id("extension-confirm"));
    let low_serial = low.confirmation.as_ref().unwrap().serial;
    assert_eq!(
        commands.pop(),
        Some(UiCommand::Extension(Ext::Confirm(low_serial)))
    );
    assert!(host.action(Ext::Confirm(low_serial)));
    // A re-request queued behind it (FIFO) proves the host processed the old Confirm.
    let high_serial = high.confirmation.as_ref().unwrap().serial;
    assert!(host.action(Ext::Toggle("audit-a".into(), true)));
    let after = wait(&|s| {
        s.confirmation
            .as_ref()
            .is_some_and(|c| c.serial != high_serial)
    });
    assert!(
        !after.preferences.get("audit-a").is_some_and(|p| p.enabled),
        "old no-permission consent granted ReadQueue"
    );
    // Shown the read.queue disclosure, the user can grant exactly that.
    show(cx, after.clone());
    click(cx, id("extension-confirm"));
    let shown = after.confirmation.as_ref().unwrap().serial;
    assert_eq!(
        commands.pop(),
        Some(UiCommand::Extension(Ext::Confirm(shown)))
    );
    assert!(host.action(Ext::Confirm(shown)));
    let granted = wait(&|s| s.confirmation.is_none());
    rt.block_on(host.finish());
    assert_eq!(
        granted.preferences["audit-a"].capabilities,
        [Capability::ReadQueue].into()
    );
    assert!(granted.preferences["audit-a"].enabled);
}

#[gpui_kit::test]
fn r2_retired_capture_cancel_must_not_cancel_replacement(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 4);
    click(cx, id("shortcut-change:next"));
    cx.update(|w, cx| {
        let old_cancel = center(w, "shortcut-capture-cancel");
        let new_change = center(w, "shortcut-change:previous");
        stale_click(w, cx, new_change);
        assert_eq!(
            view.read(cx).shortcut_capture.action,
            Some(Action::Previous)
        );
        stale_click(w, cx, old_cancel);
        assert_eq!(
            view.read(cx).shortcut_capture.action,
            Some(Action::Previous),
            "old Next Cancel must not cancel the newer Previous panel"
        );
    });
    assert_eq!(commands.pop(), None);
    // The replacement's own Cancel works and restores focus to its Change button.
    click(cx, id("shortcut-capture-cancel"));
    assert_eq!(capturing(&view, cx), None);
    cx.update(|w, cx| assert!(view.read(cx).shortcut_change_focus[2].is_focused(w)));
}

#[gpui_kit::test]
fn r2_unrelated_extension_update_must_not_drop_studio_confirm(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 3);
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::AudioStudio(pending_delete("A")), cx);
            cx.notify();
        })
    });
    cx.update(|w, cx| {
        let confirm_a = center(w, "preset-delete-confirm");
        view.update(cx, |s, cx| {
            // An unrelated host-status observation; Studio target and pending state are unchanged.
            s.apply(
                UiUpdate::Extensions(ytm_extensions::State {
                    rows: vec![extension("background", "Background", "Running", true, true)],
                    ..Default::default()
                }),
                cx,
            );
        });
        assert!(view.read(cx).studio.as_ref().unwrap().confirm_delete);
        assert_eq!(
            view.read(cx)
                .studio
                .as_ref()
                .unwrap()
                .settings
                .selected_preset,
            "A"
        );
        stale_click(w, cx, confirm_a);
    });
    assert_eq!(
        commands.pop(),
        Some(UiCommand::AudioStudio(studio_model::Command::ConfirmDelete)),
        "unrelated extension observation must not discard a current Studio confirmation"
    );
}

#[gpui_kit::test]
fn r2_surfaces_never_drop_each_others_clicks(cx: &mut TestAppContext) {
    use ytm_extensions::{Action as Ext, Confirmation, State};
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 4);
    click(cx, id("shortcut-change:next"));
    cx.simulate_keystrokes("space");
    // Unrelated observations, including the identical Shortcuts every settings push repeats.
    cx.update(|w, cx| {
        let replace = center(w, "shortcut-replace");
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::AudioStudio(pending_delete("A")), cx);
            s.apply(UiUpdate::Extensions(Default::default()), cx);
            s.apply(UiUpdate::Shortcuts(s.shortcuts.clone(), false), cx);
            s.apply(UiUpdate::Settings(settings()), cx);
        });
        stale_click(w, cx, replace);
    });
    assert_eq!(
        edit(&commands),
        Some(Edit::Assign(Action::Next, "Space".into(), true))
    );
    // Extension consent survives a shortcut barrier and an unrelated status row.
    let shown = State {
        rows: vec![extension("a", "A", "Disabled", false, true)],
        confirmation: Some(Confirmation {
            id: "a".into(),
            text: "Consent for a".into(),
            serial: 1,
        }),
        ..Default::default()
    };
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.settings_category = 7;
            s.apply(UiUpdate::Extensions(shown.clone()), cx);
            cx.notify();
        })
    });
    cx.update(|w, cx| {
        let confirm = center(w, "extension-confirm");
        view.update(cx, |s, cx| {
            let mut status = shown.clone();
            status
                .rows
                .push(extension("bg", "Bg", "Running", true, true));
            s.apply(UiUpdate::Extensions(status), cx);
            s.processed(s.commands.last_seq());
        });
        stale_click(w, cx, confirm);
    });
    assert_eq!(commands.pop(), Some(UiCommand::Extension(Ext::Confirm(1))));
}

#[gpui_kit::test]
fn r2_shortcut_edit_retires_replace_until_the_barrier(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 4);
    click(cx, id("shortcut-change:next"));
    cx.simulate_keystrokes("space");
    cx.update(|w, cx| {
        let replace = center(w, "shortcut-replace");
        // Any shortcut edit may move the conflict's owner: Replace is inert until it is handled.
        // (Sent directly: clicking another row would also blur, and so end, the capture.)
        view.update(cx, |s, cx| {
            s.send(
                UiCommand::ShortcutEdit(Edit::Global(Action::Mini, true)),
                cx,
            )
        });
        stale_click(w, cx, replace);
    });
    assert_eq!(edit(&commands), Some(Edit::Global(Action::Mini, true)));
    assert_eq!(edit(&commands), None, "same frame");
    cx.update(|w, cx| w.draw(cx).clear(cx));
    click(cx, id("shortcut-replace"));
    assert_eq!(edit(&commands), None, "redrawn on the unchanged mirror");
    settle(&view, cx);
    click(cx, id("shortcut-replace"));
    assert_eq!(
        edit(&commands),
        Some(Edit::Assign(Action::Next, "Space".into(), true))
    );
}

#[gpui_kit::test]
/// P115D-R3-001: with the host-issued consent identity there is no app-side hold. No extension
/// click is dropped while another extension action is unanswered, and Confirm always names the
/// consent the mirror shows (the host grants nothing if that is no longer the one pending).
fn r3_001_extension_actions_are_never_held_and_confirm_names_the_consent_shown(
    cx: &mut TestAppContext,
) {
    use ytm_extensions::{Action as Ext, Confirmation, State};
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 7);
    let state = |confirmation: Option<(&str, u64)>| State {
        rows: vec![
            extension("a", "A", "Disabled", false, true),
            extension("b", "B", "Disabled", false, true),
        ],
        confirmation: confirmation.map(|(id, serial)| Confirmation {
            id: id.into(),
            text: format!("Consent for {id}"),
            serial,
        }),
        ..Default::default()
    };
    let observe = |cx: &mut VisualTestContext, next: State| {
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                s.apply(UiUpdate::Extensions(next), cx);
                cx.notify();
            })
        })
    };
    let ext = |action: Ext| Some(UiCommand::Extension(action));
    observe(cx, state(None));
    // No host answer between these clicks: each one is sent.
    click(cx, id("extension:a"));
    assert_eq!(commands.pop(), ext(Ext::Toggle("a".into(), true)));
    click(cx, id("extension:b"));
    assert_eq!(commands.pop(), ext(Ext::Toggle("b".into(), true)));
    click(cx, id("extensions-rescan"));
    assert_eq!(commands.pop(), ext(Ext::Rescan));
    observe(cx, state(Some(("a", 1))));
    click(cx, id("extension-confirm"));
    assert_eq!(commands.pop(), ext(Ext::Confirm(1)));
    click(cx, id("extension-cancel"));
    assert_eq!(commands.pop(), ext(Ext::Cancel));
    click(cx, id("extension-confirm"));
    assert_eq!(commands.pop(), ext(Ext::Confirm(1)), "mirror still shows a");
    // The host replaced the consent, or re-issued the same text: Confirm follows the mirror.
    for (shown, serial) in [("b", 2), ("b", 3)] {
        observe(cx, state(Some((shown, serial))));
        click(cx, id("extension-confirm"));
        assert_eq!(commands.pop(), ext(Ext::Confirm(serial)));
    }
    // Busy host: the runtime republishes the rows and a toast; controls stay usable.
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.apply(UiUpdate::Extensions(state(None)), cx);
            s.apply(
                UiUpdate::Toast(Some("Extensions are busy. Try again.".into())),
                cx,
            );
            cx.notify();
        })
    });
    click(cx, id("extension:a"));
    assert_eq!(commands.pop(), ext(Ext::Toggle("a".into(), true)));
    assert_eq!(commands.pop(), None);
}

#[gpui_kit::test]
fn r2_save_as_saves_only_the_curve_shown(cx: &mut TestAppContext) {
    use studio_model::Command;
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 3);
    let mut shown = pending_delete("A");
    shown.confirm_delete = false;
    shown.settings.bands[0] = 6.;
    reply(&view, cx, shown.clone());
    click(cx, "preset-editor");
    cx.update(|w, cx| {
        let reset = center(w, "eq-reset");
        let save = center(w, "preset-save");
        stale_click(w, cx, reset);
        stale_click(w, cx, save);
    });
    assert_eq!(
        drain(&commands),
        [UiCommand::AudioStudio(Command::Reset)],
        "Save as must not save the Flat curve the queued Reset selects"
    );
    // The stale mirror still shows the old curve until the barrier; then Save as saves Flat.
    cx.update(|w, cx| w.draw(cx).clear(cx));
    click(cx, "preset-save");
    assert_eq!(commands.pop(), None);
    reply(&view, cx, studio(&["Flat", "A", "B"], 0, false, false));
    click(cx, "preset-save");
    assert!(matches!(
        commands.pop(),
        Some(UiCommand::AudioStudio(Command::SaveAs(_)))
    ));
}

// ---- Audit r3 (P115D-R3-002): an outgoing shortcut edit retires an armed Reset all.

#[gpui_kit::test]
fn r3_002_queued_shortcut_edit_retires_reset_all_confirmation(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 4);
    click(cx, id("shortcuts-reset-all"));
    assert_eq!(
        label(cx, "shortcuts-reset-all"),
        "Confirm reset all shortcuts"
    );
    cx.update(|w, cx| {
        let clear = center(w, "shortcut-clear:previous");
        let confirm = center(w, "shortcuts-reset-all");
        stale_click(w, cx, clear);
        stale_click(w, cx, confirm);
    });
    assert_eq!(edit(&commands), Some(Edit::Clear(Action::Previous)));
    assert_eq!(edit(&commands), None, "the edit retired the old Confirm");
    // Disarmed: the next frame offers the first step again.
    assert_eq!(label(cx, "shortcuts-reset-all"), "Reset all to defaults");
}

#[gpui_kit::test]
fn r3_002_reset_all_stays_inert_until_the_edit_is_processed(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    open(&view, cx, 4);
    click(cx, id("shortcuts-reset-all"));
    click(cx, id("shortcut-clear:previous"));
    assert_eq!(edit(&commands), Some(Edit::Clear(Action::Previous)));
    cx.update(|w, cx| w.draw(cx).clear(cx));
    // Re-arming is allowed, confirming is not, while the edit is unprocessed.
    click(cx, id("shortcuts-reset-all"));
    click(cx, id("shortcuts-reset-all"));
    assert_eq!(edit(&commands), None, "unprocessed edit: no reset");
    // Ordinary use once processed: two steps reset.
    settle(&view, cx);
    click(cx, id("shortcuts-reset-all"));
    assert_eq!(edit(&commands), None);
    click(cx, id("shortcuts-reset-all"));
    assert_eq!(edit(&commands), Some(Edit::ResetAll));
}

/// Runs a GPUI test body, as `#[gpui_kit::test]` does, on a thread with the 1 MiB stack that
/// Windows gives the executable's main thread (debug frames are unoptimized and large).
fn on_main_thread_stack(body: fn(&mut TestAppContext)) {
    std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(move || {
            gpui_kit::run_test_once(
                0,
                Box::new(move |dispatcher| {
                    let mut cx = TestAppContext::build(dispatcher.clone(), None);
                    body(&mut cx);
                    cx.run_until_parked();
                    cx.update(|cx| {
                        cx.background_executor().forbid_parking();
                        cx.quit();
                    });
                    cx.run_until_parked();
                    drop(cx);
                    dispatcher.drain_tasks();
                }),
            )
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn p116d_every_heavy_page_renders_within_the_main_thread_stack() {
    on_main_thread_stack(|cx| {
        let (view, cx, _commands, _rt) = setup(cx);
        for category in 0..9 {
            open(&view, cx, category);
            cx.run_until_parked();
        }
        open(&view, cx, 4);
        click(cx, id("shortcut-change:next"));
        assert_eq!(capturing(&view, cx), Some(Action::Next));
        assert!(exists(cx, "shortcut-capture"));
        for kind in [PageKind::SmartEditor, PageKind::SmartDj] {
            cx.update(|_, cx| {
                view.update(cx, |s, cx| {
                    s.apply(UiUpdate::Page(page(2, kind)), cx);
                    cx.notify();
                })
            });
            cx.run_until_parked();
        }
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                s.now_open = true;
                cx.notify();
            })
        });
        cx.run_until_parked();
    });
}
