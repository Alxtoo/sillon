//! Permanent P114D-R3 audit probes and lifecycle regressions.
use super::{UiCommand, UiUpdate, View, regressions::setup};
use gpui_kit::{
    Entity, Focusable, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, TestAppContext,
    VisualTestContext, base::test_support::find,
};
use ytm_app_runtime::{
    shortcuts::Action,
    vm::model::{DialogView, PageKind, PageView, SettingsView},
};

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
        title: "Audit".into(),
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
fn consent(id: &str) -> ytm_extensions::State {
    ytm_extensions::State {
        rows: vec![ytm_extensions::Row {
            id: id.into(),
            name: id.into(),
            version: "1".into(),
            description: "Local fake".into(),
            status: "Disabled".into(),
            enabled: false,
            valid: true,
        }],
        confirmation: Some(ytm_extensions::Confirmation {
            id: id.into(),
            text: format!("Trust {id}; read queue"),
            serial: 1,
        }),
        ..Default::default()
    }
}
fn draw(cx: &mut VisualTestContext) {
    cx.update(|w, cx| w.draw(cx).clear(cx));
    cx.update(|w, cx| w.draw(cx).clear(cx));
}
fn seed(v: &Entity<View>, cx: &mut VisualTestContext, category: usize, with_consent: bool) {
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            s.apply(UiUpdate::Settings(settings()), cx);
            s.apply(UiUpdate::Page(page(1, PageKind::Settings)), cx);
            s.settings_category = category;
            if with_consent {
                s.apply(UiUpdate::Extensions(consent("audit-a")), cx);
            }
        })
    });
    draw(cx);
}
fn key(cx: &mut VisualTestContext, text: &'static str) {
    let keystroke = Keystroke::parse(text).unwrap();
    cx.simulate_event(KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(KeyUpEvent { keystroke });
}
fn tab_cycle(cx: &mut VisualTestContext) {
    let before = cx.update(|w, cx| w.focused(cx).expect("starting focus"));
    key(cx, "tab");
    cx.update(|w, cx| {
        assert_ne!(
            w.focused(cx).as_ref(),
            Some(&before),
            "Tab must leave its current owner"
        )
    });
    let after_tab = cx.update(|w, cx| w.focused(cx).expect("Tab destination"));
    key(cx, "shift-tab");
    cx.update(|w, cx| {
        assert_ne!(
            w.focused(cx).as_ref(),
            Some(&after_tab),
            "Shift+Tab must reach another mounted owner"
        )
    });
}
fn clear(v: &Entity<View>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            let mut state = consent("audit-a");
            state.confirmation = None;
            state.rows[0].enabled = true;
            state.rows[0].status = "Running".into();
            s.apply(UiUpdate::Extensions(state), cx);
        })
    });
    draw(cx);
}
#[gpui_kit::test]
fn audit_r3_confirm_cancel_and_runtime_refresh(cx: &mut TestAppContext) {
    for action in ["confirm", "cancel", "refresh"] {
        let (v, cx, cmd, _rt) = setup(cx);
        seed(&v, cx, 7, true);
        cx.update(|w, cx| assert!(v.read(cx).extension_consent_focus.is_focused(w)));
        if action == "cancel" {
            key(cx, "tab");
            cx.update(|w, _| {
                assert_eq!(
                    find(w, &[], &"extension-cancel".into()).unwrap().focused(),
                    Some(true)
                )
            });
        }
        if action != "refresh" {
            key(cx, "enter");
            assert_eq!(
                cmd.pop(),
                Some(UiCommand::Extension(if action == "confirm" {
                    ytm_extensions::Action::Confirm(1)
                } else {
                    ytm_extensions::Action::Cancel
                }))
            );
            assert_eq!(cmd.pop(), None);
        }
        clear(&v, cx);
        cx.update(|w, cx| {
            assert!(
                !v.read(cx).extension_consent_focus.is_focused(w),
                "{action}"
            );
            assert!(find(w, &[], &"extension-confirm".into()).is_none());
        });
        tab_cycle(cx);
        key(cx, "ctrl-1");
        assert_eq!(
            cmd.pop(),
            Some(UiCommand::Shortcut(Action::Home)),
            "{action}"
        );
        assert_eq!(cmd.pop(), None);
        println!("PASS consent removal {action}");
    }
}
#[gpui_kit::test]
fn audit_r3_replacement_keeps_mounted_consent_then_releases(cx: &mut TestAppContext) {
    let (v, cx, cmd, _rt) = setup(cx);
    seed(&v, cx, 7, true);
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            s.apply(UiUpdate::Extensions(consent("audit-b")), cx)
        })
    });
    draw(cx);
    cx.update(|w, cx| {
        assert!(v.read(cx).extension_consent_focus.is_focused(w));
        assert_eq!(
            v.read(cx).extensions.confirmation.as_ref().unwrap().id,
            "audit-b"
        );
        assert!(find(w, &[], &"extension-confirm".into()).is_some());
    });
    tab_cycle(cx);
    key(cx, "ctrl-1");
    assert_eq!(cmd.pop(), None, "visible consent guard remains active");
    clear(&v, cx);
    tab_cycle(cx);
    key(cx, "ctrl-1");
    assert_eq!(cmd.pop(), Some(UiCommand::Shortcut(Action::Home)));
    assert_eq!(cmd.pop(), None);
}
#[gpui_kit::test]
fn audit_r3_category_switch_retires_focus_and_allows_shortcuts(cx: &mut TestAppContext) {
    let (v, cx, cmd, _rt) = setup(cx);
    seed(&v, cx, 7, true);
    let b = cx.update(|w, _| {
        find(w, &[], &("settings-category", 1usize).into())
            .unwrap()
            .bounds()
    });
    cx.simulate_click(b.center(), Modifiers::default());
    draw(cx);
    cx.update(|w, cx| {
        assert!(v.read(cx).settings_tabs[1].is_focused(w));
        assert!(find(w, &[], &"extension-confirm".into()).is_none());
    });
    tab_cycle(cx);
    key(cx, "ctrl-1");
    assert_eq!(
        cmd.pop(),
        Some(UiCommand::Shortcut(Action::Home)),
        "hidden consent must not suppress ordinary saved navigation"
    );
    assert_eq!(cmd.pop(), None);
}
#[gpui_kit::test]
fn audit_r3_leaving_settings_retires_focus_and_allows_shortcuts(cx: &mut TestAppContext) {
    let (v, cx, cmd, _rt) = setup(cx);
    seed(&v, cx, 7, true);
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            s.apply(UiUpdate::Page(page(2, PageKind::Page)), cx)
        })
    });
    draw(cx);
    cx.update(|w, cx| {
        assert!(v.read(cx).content_focus.is_focused(w));
        assert!(find(w, &[], &"extension-confirm".into()).is_none());
    });
    tab_cycle(cx);
    key(cx, "ctrl-1");
    assert_eq!(
        cmd.pop(),
        Some(UiCommand::Shortcut(Action::Home)),
        "unmounted Settings consent must not suppress saved navigation"
    );
    assert_eq!(cmd.pop(), None);
}
#[gpui_kit::test]
fn audit_r3_off_category_arrival_preserves_editor_and_shortcuts(cx: &mut TestAppContext) {
    let (v, cx, cmd, _rt) = setup(cx);
    seed(&v, cx, 1, false);
    cx.update(|w, cx| v.read(cx).custom_accent.focus_handle(cx).focus(w, cx));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            s.apply(UiUpdate::Extensions(consent("audit-a")), cx)
        })
    });
    draw(cx);
    cx.update(|w, cx| {
        assert!(v.read(cx).custom_accent.focus_handle(cx).is_focused(w));
        assert!(!v.read(cx).extension_consent_focus.is_focused(w));
        assert!(find(w, &[], &"extension-confirm".into()).is_none());
    });
    tab_cycle(cx);
    cx.update(|w, cx| v.read(cx).settings_tabs[1].clone().focus(w, cx));
    key(cx, "ctrl-1");
    assert_eq!(
        cmd.pop(),
        Some(UiCommand::Shortcut(Action::Home)),
        "consent on an unseen category cannot act as a global modal"
    );
    assert_eq!(cmd.pop(), None);
}
#[gpui_kit::test]
fn audit_r3_removal_preserves_focus_moved_elsewhere(cx: &mut TestAppContext) {
    for owner in ["search", "root", "tab"] {
        let (v, cx, cmd, _rt) = setup(cx);
        seed(&v, cx, 7, true);
        cx.update(|w, cx| {
            let s = v.read(cx);
            let focus = match owner {
                "search" => s.search.focus_handle(cx),
                "root" => s.root_focus.clone(),
                _ => s.settings_tabs[7].clone(),
            };
            focus.focus(w, cx);
        });
        let before = cx.update(|w, cx| w.focused(cx).unwrap());
        clear(&v, cx);
        cx.update(|w, cx| assert_eq!(w.focused(cx).as_ref(), Some(&before), "{owner}"));
        key(cx, "ctrl-1");
        assert_eq!(
            cmd.pop(),
            if owner == "search" {
                None
            } else {
                Some(UiCommand::Shortcut(Action::Home))
            }
        );
        assert_eq!(cmd.pop(), None);
        println!("PASS user focus preserved {owner}");
    }
}
#[gpui_kit::test]
fn audit_r3_consent_account_and_terminal_guards(cx: &mut TestAppContext) {
    for terminal in [false, true] {
        let (v, cx, cmd, _rt) = setup(cx);
        seed(&v, cx, 7, true);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                if terminal {
                    s.transport_error("synthetic terminal".into(), cx);
                } else {
                    s.apply(UiUpdate::Shortcuts(Default::default(), true), cx);
                    s.account_changed(2, cx);
                }
            })
        });
        draw(cx);
        if terminal {
            key(cx, "tab");
            key(cx, "shift-tab");
            cx.update(|w, cx| {
                assert!(
                    v.read(cx).settings_tabs[7].is_focused(w),
                    "the category tab is the remaining enabled Tab stop"
                )
            });
        } else {
            tab_cycle(cx);
        }
        key(cx, "ctrl-1");
        assert_eq!(
            cmd.pop(),
            None,
            "failure/account suspension must still fence commands"
        );
        clear(&v, cx);
        if !terminal {
            tab_cycle(cx);
        }
        if !terminal {
            cx.update(|_, cx| {
                v.update(cx, |s, cx| {
                    s.apply(UiUpdate::Shortcuts(Default::default(), false), cx);
                    s.apply(UiUpdate::Settings(settings()), cx);
                    s.apply(UiUpdate::Page(page(2, PageKind::Page)), cx);
                    s.playback_ready(2);
                })
            });
            draw(cx);
            tab_cycle(cx);
            key(cx, "ctrl-1");
            assert_eq!(cmd.pop(), Some(UiCommand::Shortcut(Action::Home)));
            assert_eq!(cmd.pop(), None);
        }
        println!("PASS consent interruption terminal={terminal}");
    }
}
#[gpui_kit::test]
fn audit_r3_settings_editors_leave_and_validation_keeps_focus(cx: &mut TestAppContext) {
    for category in [0, 1] {
        let (v, cx, cmd, _rt) = setup(cx);
        seed(&v, cx, category, false);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                if category == 0 {
                    s.cookie_path.focus_handle(cx).focus(w, cx);
                } else {
                    s.custom_accent.focus_handle(cx).focus(w, cx);
                    s.custom_accent
                        .update(cx, |i, cx| i.set_value("#wrong", w, cx));
                    s.apply_custom_accent(cx);
                }
            })
        });
        draw(cx);
        cx.update(|w, cx| {
            let s = v.read(cx);
            assert!(if category == 0 {
                s.cookie_path.focus_handle(cx).is_focused(w)
            } else {
                s.custom_accent.focus_handle(cx).is_focused(w)
            });
        });
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(UiUpdate::Page(page(2, PageKind::Page)), cx)
            })
        });
        draw(cx);
        tab_cycle(cx);
        key(cx, "ctrl-1");
        assert_eq!(cmd.pop(), Some(UiCommand::Shortcut(Action::Home)));
        assert_eq!(cmd.pop(), None);
    }
}
fn dialog_unmount(cx: &mut TestAppContext, exit: &'static str) {
    let (v, cx, cmd, _rt) = setup(cx);
    seed(&v, cx, 0, false);
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            s.apply(UiUpdate::Page(page(2, PageKind::Page)), cx)
        })
    });
    draw(cx);
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            s.apply(UiUpdate::Dialog(DialogView::AddToPlaylist(vec![])), cx)
        })
    });
    draw(cx);
    cx.update(|w, cx| v.read(cx).playlist_name.focus_handle(cx).focus(w, cx));
    draw(cx);
    cx.update(|w, cx| assert!(v.read(cx).playlist_name.focus_handle(cx).is_focused(w)));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| match exit {
            "account" => s.account_changed(2, cx),
            "failure" => s.transport_error("synthetic terminal".into(), cx),
            _ => s.apply(UiUpdate::Dialog(DialogView::None), cx),
        })
    });
    draw(cx);
    let (removed, stale) = cx.update(|w, cx| {
        (
            v.read(cx).popup.is_none(),
            v.read(cx).playlist_name.focus_handle(cx).is_focused(w),
        )
    });
    key(cx, "tab");
    let tab_stale = cx.update(|w, cx| v.read(cx).playlist_name.focus_handle(cx).is_focused(w));
    key(cx, "shift-tab");
    let shift_stale = cx.update(|w, cx| v.read(cx).playlist_name.focus_handle(cx).is_focused(w));
    key(cx, "ctrl-1");
    let command = cmd.pop();
    println!(
        "dialog exit={exit} removed={removed} stale={stale} afterTab={tab_stale} afterShiftTab={shift_stale} shortcut={command:?}"
    );
    assert!(removed);
    assert!(
        !stale && !tab_stale && !shift_stale,
        "unmounted retained dialog input: {exit}"
    );
    assert_eq!(
        command,
        if exit == "failure" {
            None
        } else {
            Some(UiCommand::Shortcut(Action::Home))
        }
    );
    assert_eq!(cmd.pop(), None);
}
#[gpui_kit::test]
fn audit_r3_retained_dialog_editor_close_recovers(cx: &mut TestAppContext) {
    dialog_unmount(cx, "close");
}
#[gpui_kit::test]
fn audit_r3_retained_dialog_editor_account_recovers(cx: &mut TestAppContext) {
    dialog_unmount(cx, "account");
}
#[gpui_kit::test]
fn audit_r3_retained_dialog_editor_failure_recovers(cx: &mut TestAppContext) {
    dialog_unmount(cx, "failure");
}
#[gpui_kit::test]
fn audit_r3_settings_volume_and_studio_retained_handles(cx: &mut TestAppContext) {
    for owner in ["volume", "preamp", "band", "preset"] {
        let (v, cx, cmd, _rt) = setup(cx);
        seed(&v, cx, if owner == "volume" { 2 } else { 3 }, false);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.preset_editor_open = owner == "preset";
                s.apply(
                    UiUpdate::AudioStudio(ytm_app_runtime::vm::model::studio_model::View {
                        settings: Default::default(),
                        names: vec![],
                        selected: 0,
                        user_selected: false,
                        confirm_delete: false,
                        status: String::new(),
                    }),
                    cx,
                )
            })
        });
        draw(cx);
        let handle = cx.update(|_, cx| {
            let s = v.read(cx);
            match owner {
                "volume" => s.settings_volume.read(cx).focus.clone(),
                "preamp" => s.preamp.read(cx).focus.clone(),
                "band" => s.bands[0].read(cx).focus.clone(),
                _ => s.preset_name.focus_handle(cx),
            }
        });
        cx.update(|w, cx| handle.focus(w, cx));
        draw(cx);
        cx.update(|w, _| assert!(handle.is_focused(w)));
        let b = cx.update(|w, _| {
            find(w, &[], &("settings-category", 1usize).into())
                .unwrap()
                .bounds()
        });
        cx.simulate_click(b.center(), Modifiers::default());
        draw(cx);
        cx.update(|w, cx| {
            assert!(!handle.is_focused(w));
            assert!(v.read(cx).settings_tabs[1].is_focused(w));
        });
        tab_cycle(cx);
        key(cx, "ctrl-1");
        assert_eq!(cmd.pop(), Some(UiCommand::Shortcut(Action::Home)));
        assert_eq!(cmd.pop(), None);
        println!("PASS Settings retained {owner}");
    }
}
#[gpui_kit::test]
fn audit_r3_dialog_editor_escape_positive_control(cx: &mut TestAppContext) {
    let (v, cx, cmd, _rt) = setup(cx);
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            s.apply(UiUpdate::Page(page(1, PageKind::Page)), cx);
            s.apply(UiUpdate::Dialog(DialogView::AddToPlaylist(vec![])), cx);
        })
    });
    draw(cx);
    cx.update(|w, cx| v.read(cx).playlist_name.focus_handle(cx).focus(w, cx));
    draw(cx);
    key(cx, "escape");
    assert_eq!(cmd.pop(), Some(UiCommand::CloseDialog));
    draw(cx);
    cx.update(|w, cx| {
        assert!(v.read(cx).popup.is_none());
        assert!(v.read(cx).content_focus.is_focused(w));
    });
    tab_cycle(cx);
    key(cx, "ctrl-1");
    assert_eq!(cmd.pop(), Some(UiCommand::Shortcut(Action::Home)));
    assert_eq!(cmd.pop(), None);
}

#[gpui_kit::test]
fn fix3_hidden_consent_global_shortcuts_and_guards(cx: &mut TestAppContext) {
    for context in ["category", "page", "arrival"] {
        let (v, cx, cmd, _rt) = setup(cx);
        seed(&v, cx, if context == "arrival" { 1 } else { 7 }, true);
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                match context {
                    "category" => s.settings_category = 1,
                    "page" => s.apply(UiUpdate::Page(page(2, PageKind::Page)), cx),
                    _ => {}
                }
                cx.notify();
            })
        });
        draw(cx);
        for active in [false, true] {
            cx.update(|w, cx| {
                v.update(cx, |s, cx| {
                    s.root_focus.clone().focus(w, cx);
                    assert!(!s.consent_mounted(w));
                    s.global_shortcut(Action::Home, active, w, cx);
                })
            });
            assert_eq!(
                cmd.pop(),
                Some(UiCommand::Shortcut(Action::Home)),
                "{context}"
            );
            assert_eq!(cmd.pop(), None);
        }
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.search.focus_handle(cx).focus(w, cx);
                s.global_shortcut(Action::Home, true, w, cx);
            })
        });
        assert_eq!(cmd.pop(), None, "active editors remain guarded");
    }
}

#[gpui_kit::test]
fn fix3_popup_owner_and_fallback_across_all_closures(cx: &mut TestAppContext) {
    for surface in [
        "menu",
        "modal",
        "playlist-empty",
        "playlist-rows",
        "duplicate",
    ] {
        for exit in ["escape", "runtime", "account", "failure"] {
            let (v, cx, cmd, _rt) = setup(cx);
            seed(&v, cx, 1, false);
            cx.update(|w, cx| {
                v.update(cx, |s, cx| match surface {
                    "playlist-empty" | "playlist-rows" => s.apply(
                        UiUpdate::Dialog(DialogView::AddToPlaylist(
                            if surface == "playlist-rows" {
                                vec![("Existing".into(), String::new())]
                            } else {
                                vec![]
                            },
                        )),
                        cx,
                    ),
                    "duplicate" => s.apply(
                        UiUpdate::Dialog(DialogView::Duplicate("Duplicate".into())),
                        cx,
                    ),
                    _ => s.popup(
                        "Test transient",
                        &["Cancel", "Continue"],
                        surface == "modal",
                        vec![None, None],
                        s.settings_tabs[1].clone(),
                        w,
                        cx,
                    ),
                })
            });
            draw(cx);
            if surface.starts_with("playlist") {
                cx.update(|w, cx| v.read(cx).playlist_name.focus_handle(cx).focus(w, cx));
                draw(cx);
            }
            cx.update(|w, cx| assert!(v.read(cx).root_focus.contains_focused(w, cx)));
            if exit == "escape" {
                key(cx, "escape");
            } else {
                cx.update(|_, cx| {
                    v.update(cx, |s, cx| match exit {
                        "runtime" => s.apply(UiUpdate::Dialog(DialogView::None), cx),
                        "account" => s.account_changed(2, cx),
                        _ => s.transport_error("Synthetic failure".into(), cx),
                    })
                });
            }
            draw(cx);
            while let Some(command) = cmd.pop() {
                assert_eq!(command, UiCommand::CloseDialog);
            }
            cx.update(|w, cx| {
                let s = v.read(cx);
                assert!(s.popup.is_none(), "{surface}/{exit}");
                assert!(s.root_focus.contains_focused(w, cx), "{surface}/{exit}");
                // The dialog content owner is unmounted on Settings; use its current category.
                assert!(
                    if exit == "account" {
                        s.content_focus.is_focused(w)
                    } else {
                        s.settings_tabs[1].is_focused(w)
                    },
                    "{surface}/{exit}"
                );
            });
            if exit == "failure" {
                key(cx, "tab");
                key(cx, "shift-tab");
                cx.update(|w, cx| assert!(v.read(cx).root_focus.contains_focused(w, cx)));
            } else {
                tab_cycle(cx);
            }
            key(cx, "ctrl-1");
            assert_eq!(
                cmd.pop(),
                if exit == "failure" {
                    None
                } else {
                    Some(UiCommand::Shortcut(Action::Home))
                }
            );
            assert_eq!(cmd.pop(), None);
        }
    }
}

#[gpui_kit::test]
fn fix3_all_retained_controls_recover_without_control_specific_checks(cx: &mut TestAppContext) {
    for control in [
        "colour",
        "cookie",
        "settings-volume",
        "studio-preset",
        "studio-band",
        "now-seek",
        "queue",
        "search",
    ] {
        for exit in ["composition", "account", "failure"] {
            let (v, cx, cmd, _rt) = setup(cx);
            seed(
                &v,
                cx,
                match control {
                    "cookie" => 0,
                    "settings-volume" => 2,
                    _ => 1,
                },
                false,
            );
            cx.update(|w, cx| {
                v.update(cx, |s, cx| {
                    s.apply(
                        UiUpdate::AudioStudio(ytm_app_runtime::vm::model::studio_model::View {
                            settings: Default::default(),
                            names: vec![],
                            selected: 0,
                            user_selected: false,
                            confirm_delete: false,
                            status: String::new(),
                        }),
                        cx,
                    );
                    if control.starts_with("studio") || control == "now-seek" {
                        s.open_now(w, cx);
                        s.studio_open = true;
                        s.preset_editor_open = control == "studio-preset";
                    }
                    if control == "queue" {
                        s.apply(UiUpdate::QueueOpen(true), cx);
                    }
                })
            });
            draw(cx);
            let handle = cx.update(|_, cx| {
                let s = v.read(cx);
                match control {
                    "colour" => s.custom_accent.focus_handle(cx),
                    "cookie" => s.cookie_path.focus_handle(cx),
                    "settings-volume" => s.settings_volume.read(cx).focus.clone(),
                    "studio-preset" => s.preset_name.focus_handle(cx),
                    "studio-band" => s.bands[0].read(cx).focus.clone(),
                    "now-seek" => s.seek.read(cx).focus.clone(),
                    "queue" => s.queue_focus.clone(),
                    _ => s.search.focus_handle(cx),
                }
            });
            cx.update(|w, cx| handle.focus(w, cx));
            draw(cx);
            cx.update(|w, cx| assert!(v.read(cx).root_focus.contains(&handle, w)));
            cx.update(|w, cx| {
                v.update(cx, |s, cx| {
                    match exit {
                        "account" => s.account_changed(2, cx),
                        "failure" => s.transport_error("Synthetic failure".into(), cx),
                        _ => match control {
                            "search" => s.open_now(w, cx),
                            "queue" => s.apply(UiUpdate::QueueOpen(false), cx),
                            "now-seek" => s.close_now(w, cx),
                            "studio-preset" | "studio-band" => s.studio_open = false,
                            _ => s.settings_category = 8,
                        },
                    }
                    cx.notify();
                })
            });
            draw(cx);
            cx.update(|w, cx| {
                let s = v.read(cx);
                assert!(s.root_focus.contains_focused(w, cx), "{control}/{exit}");
                if s.root_focus.contains(&handle, w)
                    && !(exit == "composition" && control == "now-seek")
                {
                    assert!(
                        handle.is_focused(w),
                        "keep mounted controls: {control}/{exit}"
                    );
                }
            });
            println!("retained control {control}/{exit}");
            if exit == "failure" {
                key(cx, "tab");
                key(cx, "shift-tab");
                cx.update(|w, cx| assert!(v.read(cx).root_focus.contains_focused(w, cx)));
            } else {
                tab_cycle(cx);
            }
            // A round trip may return to a surviving editor; its shortcut guard must remain.
            cx.update(|w, cx| {
                let s = v.read(cx);
                if s.now_open {
                    s.now_focus.clone().focus(w, cx);
                } else {
                    s.root_focus.clone().focus(w, cx);
                }
            });
            key(cx, "ctrl-1");
            assert_eq!(
                cmd.pop(),
                if exit == "failure" {
                    None
                } else {
                    Some(UiCommand::Shortcut(Action::Home))
                },
                "{control}/{exit}"
            );
            assert_eq!(cmd.pop(), None);
        }
    }
}

#[gpui_kit::test]
fn fix3_unregistered_retained_handle_and_moved_focus(cx: &mut TestAppContext) {
    let (v, cx, cmd, _rt) = setup(cx);
    seed(&v, cx, 1, false);
    // This handle is not in the View's retained-control list or any per-control repair.
    let orphan = cx.update(|w, cx| {
        let handle = cx.focus_handle();
        handle.focus(w, cx);
        handle
    });
    draw(cx);
    cx.update(|w, cx| {
        let s = v.read(cx);
        assert!(!orphan.is_focused(w));
        assert!(s.settings_tabs[1].is_focused(w));
    });
    tab_cycle(cx);
    cx.update(|w, cx| v.read(cx).settings_tabs[1].clone().focus(w, cx));
    key(cx, "ctrl-1");
    assert_eq!(cmd.pop(), Some(UiCommand::Shortcut(Action::Home)));
    cx.update(|w, cx| {
        v.update(cx, |s, cx| {
            s.apply(UiUpdate::Dialog(DialogView::AddToPlaylist(vec![])), cx);
            s.root_focus.clone().focus(w, cx);
        })
    });
    draw(cx);
    cx.update(|w, cx| v.read(cx).custom_accent.focus_handle(cx).focus(w, cx));
    cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::Dialog(DialogView::None), cx)));
    draw(cx);
    cx.update(|w, cx| assert!(v.read(cx).custom_accent.focus_handle(cx).is_focused(w)));
}

#[gpui_kit::test]
fn fix3_escape_consent_is_scoped_and_retirement_recovers(cx: &mut TestAppContext) {
    let (v, cx, cmd, _rt) = setup(cx);
    seed(&v, cx, 7, true);
    key(cx, "escape");
    assert_eq!(
        cmd.pop(),
        Some(UiCommand::Extension(ytm_extensions::Action::Cancel))
    );
    assert_eq!(cmd.pop(), None);
    clear(&v, cx);
    tab_cycle(cx);
    key(cx, "ctrl-1");
    assert_eq!(cmd.pop(), Some(UiCommand::Shortcut(Action::Home)));
    seed(&v, cx, 1, true);
    cx.update(|w, cx| v.read(cx).settings_tabs[1].clone().focus(w, cx));
    key(cx, "escape");
    assert_eq!(
        cmd.pop(),
        None,
        "hidden consent is retained, as on navigation in Slint"
    );
}
