use super::*;
use crate::view::{
    regressions::{full_key, setup},
    search_actions::tests::page,
};
use core::prelude::v1::test;
use gpui_kit::base::test_support::find;

fn pop(cmd: &Commands) -> Option<UiCommand> {
    loop {
        let c = cmd.pop();
        if !matches!(c, Some(UiCommand::NearEnd(_))) {
            return c;
        }
    }
}
fn click(cx: &mut VisualTestContext, id: impl Into<ElementId>) {
    let id = id.into();
    let bounds = cx.update(|w, _| {
        find(w, &[], &id)
            .unwrap_or_else(|| panic!("missing {id:?}"))
            .bounds()
    });
    cx.simulate_click(bounds.center(), Modifiers::default());
}
fn command(action: &str, id: &str, value: &str) -> Option<UiCommand> {
    if matches!(
        action,
        "cancel" | "submit" | "choose" | "value" | "add-tag" | "remove-tag"
    ) {
        return Some(UiCommand::OrganisationEditor {
            action: action.into(),
            id: id.into(),
            value: value.into(),
            visit: 41,
            epoch: 0,
            revision: 0,
        });
    }
    Some(UiCommand::Organisation(
        action.into(),
        id.into(),
        value.into(),
        41,
    ))
}
fn library(visit: u64, generation: u64) -> PageView {
    let mut p = page(visit, generation, &[]);
    p.kind = PageKind::Library(LibraryTab::Playlists);
    p.chips = LibraryTab::ALL.map(|tab| tab.label().to_owned()).into();
    p.title = "Playlists".into();
    p.rows = vec![FlatRow::Cards {
        section: 0,
        cards: vec![
            org::card(
                "folder-a".into(),
                "Local folder".into(),
                "3 playlists".into(),
                None,
                RowKind::Folder,
            ),
            org::card(
                "PLone".into(),
                "Available".into(),
                "Playlist".into(),
                None,
                RowKind::Playlist,
            ),
            org::card(
                "PLmissing".into(),
                "Unavailable · Missing".into(),
                "Playlist".into(),
                None,
                RowKind::UnavailablePlaylist,
            ),
        ],
    }];
    p.pinned.insert("folder-a".into());
    p
}
fn organisation() -> org::View {
    org::View {
        visible: true,
        enabled: true,
        active: true,
        chips: vec![
            org::Chip {
                id: "calm".into(),
                text: "Calm".into(),
                selected: true,
                saved: false,
            },
            org::Chip {
                id: "saved-a".into(),
                text: "Evening".into(),
                selected: false,
                saved: true,
            },
        ],
        ..Default::default()
    }
}
fn mount(v: &Entity<View>, cx: &mut VisualTestContext) {
    cx.simulate_resize(size(px(1280.), px(1000.)));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            s.apply(UiUpdate::Organisation(organisation()), cx);
            s.apply(
                UiUpdate::Filter(ytm_app_runtime::vm::filter::View {
                    visit: 41,
                    label: "Filter playlists",
                    ..Default::default()
                }),
                cx,
            );
            s.apply(UiUpdate::Page(library(7, 900)), cx);
        })
    });
    click(cx, "library-tools");
}
fn editor(
    v: &Entity<View>,
    cx: &mut VisualTestContext,
    kind: &str,
    id: &str,
    value: &str,
    enabled: bool,
) {
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            let mut view = s.organisation.clone();
            view.enabled = enabled;
            view.dialog = (!kind.is_empty()).then(|| org::Editor {
                kind: kind.into(),
                id: id.into(),
                value: value.into(),
                title: format!("Edit {kind}"),
                ..Default::default()
            });
            s.apply(UiUpdate::Organisation(view), cx);
        })
    });
}

#[gpui_kit::test]
fn organisation_toolbar_uses_seq_and_consumes_filter_text_without_echo(cx: &mut TestAppContext) {
    let (v, cx, cmd, _rt) = setup(cx);
    mount(&v, cx);
    for (id, action, target) in [
        ("org-tag-calm", "tag", "calm"),
        ("org-apply-saved-a", "apply", "saved-a"),
        ("org-new", "new-folder", ""),
        ("org-save-filter", "save-filter", ""),
        ("org-clear", "clear-filter", ""),
    ] {
        click(cx, id);
        assert_eq!(pop(&cmd), command(action, target, ""));
        assert_eq!(pop(&cmd), None);
    }
    click(cx, "org-sort");
    click(cx, ("popup-choice", 2usize));
    assert_eq!(pop(&cmd), command("sort", "", "2"));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            s.apply(UiUpdate::OrganisationFilter("saved text".into()), cx)
        })
    });
    cx.update(|_, cx| {
        assert_eq!(
            v.read(cx).filter_input.read(cx).value().as_ref(),
            "saved text"
        )
    });
    assert_eq!(pop(&cmd), None);
    cx.update(|w, cx| v.read(cx).filter_input.focus_handle(cx).focus(w, cx));
    cx.simulate_input("x");
    assert!(matches!(pop(&cmd), Some(UiCommand::FilterEdited(_, 41))));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            s.filter.retry = true;
            cx.notify();
        })
    });
    click(cx, "filter-retry");
    assert_eq!(pop(&cmd), Some(UiCommand::FilterRetry(41)));
}

#[gpui_kit::test]
fn organisation_editor_keeps_focus_and_ime_then_restores_its_opener(cx: &mut TestAppContext) {
    let (v, cx, cmd, _rt) = setup(cx);
    mount(&v, cx);
    click(cx, "org-new");
    assert_eq!(pop(&cmd), command("new-folder", "", ""));
    let opener = cx.update(|w, cx| w.focused(cx).unwrap());
    editor(&v, cx, "folder", "", "", true);
    cx.simulate_input("Evening");
    for end in 1..="Evening".len() {
        assert_eq!(pop(&cmd), command("value", "", &"Evening"[..end]));
    }
    editor(&v, cx, "folder", "", "Evening", true);
    cx.update(|w, cx| assert!(v.read(cx).organisation_input.focus_handle(cx).is_focused(w)));
    full_key(cx, "enter");
    assert_eq!(pop(&cmd), command("submit", "", ""));
    assert_eq!(pop(&cmd), None);
    editor(&v, cx, "folder", "", "Evening", false);
    full_key(cx, "enter");
    assert_eq!(pop(&cmd), None);
    editor(&v, cx, "folder", "", "Evening", true);
    cx.update(|w, cx| {
        v.read(cx).organisation_input.clone().update(cx, |i, cx| {
            i.replace_and_mark_text_in_range(None, "に", Some(1..1), w, cx)
        })
    });
    while pop(&cmd).is_some() {}
    full_key(cx, "enter");
    assert_eq!(pop(&cmd), None);
    cx.update(|w, cx| {
        v.read(cx).organisation_input.clone().update(cx, |i, cx| {
            i.replace_text_in_range(None, "committed", w, cx)
        })
    });
    while pop(&cmd).is_some() {}
    full_key(cx, "escape");
    assert_eq!(pop(&cmd), command("cancel", "", ""));
    editor(&v, cx, "", "", "", true);
    cx.update(|w, _| assert!(opener.is_focused(w)));
}

#[gpui_kit::test]
fn organisation_tags_choices_busy_error_and_removed_control_focus(cx: &mut TestAppContext) {
    let (v, cx, cmd, _rt) = setup(cx);
    mount(&v, cx);
    editor(&v, cx, "tags", "PLone", "", true);
    cx.simulate_input("Calm");
    for end in 1..="Calm".len() {
        assert_eq!(pop(&cmd), command("value", "", &"Calm"[..end]));
    }
    editor(&v, cx, "tags", "PLone", "Calm", true);
    full_key(cx, "enter");
    assert_eq!(pop(&cmd), command("add-tag", "", ""));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            let mut state = s.organisation.clone();
            let e = state.dialog.as_mut().unwrap();
            e.value.clear();
            e.tags = vec!["Calm".into()];
            e.choices = vec![("focus".into(), "Focus".into())];
            e.error = "Synthetic validation error".into();
            s.apply(UiUpdate::Organisation(state), cx);
        })
    });
    click(cx, ("popup-choice", 2usize));
    assert_eq!(pop(&cmd), command("remove-tag", "Calm", ""));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            let mut state = s.organisation.clone();
            state.dialog.as_mut().unwrap().tags.clear();
            s.apply(UiUpdate::Organisation(state), cx);
        })
    });
    cx.update(|w, cx| {
        assert!(
            v.read(cx)
                .popup
                .as_ref()
                .unwrap()
                .read(cx)
                .focus
                .contains_focused(w, cx)
        )
    });
    click(cx, ("popup-choice", 2usize));
    assert_eq!(pop(&cmd), command("add-tag", "Focus", ""));
    click(cx, ("popup-choice", 3usize));
    assert_eq!(pop(&cmd), command("submit", "", ""));
    full_key(cx, "escape");
    assert_eq!(pop(&cmd), command("cancel", "", ""));
}

#[gpui_kit::test]
fn organisation_folder_delete_cancel_and_stale_editor_cannot_submit(cx: &mut TestAppContext) {
    let (v, cx, cmd, _rt) = setup(cx);
    mount(&v, cx);
    editor(&v, cx, "delete", "folder-a", "", true);
    full_key(cx, "enter");
    assert_eq!(pop(&cmd), command("cancel", "", ""));
    click(cx, ("popup-choice", 1usize));
    assert_eq!(
        pop(&cmd),
        None,
        "dismissal invalidates even before the runtime reply"
    );
    editor(&v, cx, "delete", "folder-a", "", true);
    click(cx, ("popup-choice", 1usize));
    assert_eq!(pop(&cmd), command("submit", "", ""));
    let old = cx.update(|_, cx| v.read(cx).popup.clone().unwrap());
    editor(&v, cx, "delete", "folder-b", "", true);
    cx.update(|_, cx| old.update(cx, |_, cx| cx.emit(Dismiss(Some(1)))));
    assert_eq!(pop(&cmd), None);
    cx.update(|_, cx| v.update(cx, |s, cx| s.account_changed(2, cx)));
    cx.update(|_, cx| old.update(cx, |_, cx| cx.emit(Dismiss(Some(1)))));
    assert_eq!(pop(&cmd), None);
    cx.update(|_, cx| assert!(v.read(cx).organisation.dialog.is_none()));
}

#[gpui_kit::test]
fn organisation_saved_filter_delete_requires_confirmation_and_retains_target(
    cx: &mut TestAppContext,
) {
    let (v, cx, cmd, _rt) = setup(cx);
    mount(&v, cx);
    for confirm in [false, true] {
        click(cx, "saved-menu-saved-a");
        click(cx, ("popup-choice", 1usize));
        assert_eq!(pop(&cmd), None);
        click(cx, ("popup-choice", usize::from(confirm)));
        assert_eq!(
            pop(&cmd),
            if confirm {
                command("delete-filter", "saved-a", "")
            } else {
                None
            }
        );
    }
    click(cx, "saved-menu-saved-a");
    click(cx, ("popup-choice", 0usize));
    assert_eq!(pop(&cmd), command("rename-filter", "saved-a", ""));
    click(cx, "saved-menu-saved-a");
    click(cx, ("popup-choice", 1usize));
    cx.update(|_, cx| v.update(cx, |s, _| s.filter.visit += 1));
    click(cx, ("popup-choice", 1usize));
    assert_eq!(pop(&cmd), None);
}

#[gpui_kit::test]
fn organisation_slint_parity_immediate_membership_removal_and_folder_actions(
    cx: &mut TestAppContext,
) {
    let (v, cx, cmd, _rt) = setup(cx);
    mount(&v, cx);
    cx.update(|w, cx| {
        v.update(cx, |s, cx| {
            assert!(s.cards[0].subtitle.starts_with("Pinned"));
            s.card_selected = 2;
            s.card_focus.focus(w, cx);
        })
    });
    full_key(cx, "enter");
    assert_eq!(pop(&cmd), None);
    full_key(cx, "menu");
    // Slint parity: local membership removal is immediate; the playlist is kept.
    click(cx, ("popup-choice", 0usize));
    assert!(
        matches!(pop(&cmd), Some(UiCommand::Menu { generation: 900, card: Some(2), action, .. }) if action == "folder-remove")
    );
    for (index, choice, expected) in [
        (0, 1usize, "folder-pin"),
        (0, 4, "folder-delete"),
        (1, 0, "play"),
        (1, 1, "add-to-queue"),
        (1, 3, "folder-move"),
        (1, 4, "tags-edit"),
    ] {
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.card_selected = index;
                s.card_focus.focus(w, cx);
            })
        });
        full_key(cx, "shift-f10");
        click(cx, ("popup-choice", choice));
        assert!(
            matches!(pop(&cmd), Some(UiCommand::Menu { generation: 900, card: Some(i), action, .. }) if i == index && action == expected)
        );
    }
}

#[gpui_kit::test]
fn organisation_filter_visits_keep_bookmarks_and_mounted_chip_focus(cx: &mut TestAppContext) {
    let (v, cx, cmd, _rt) = setup(cx);
    mount(&v, cx);
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            s.card_selected = 1;
            s.navigation(8, ytm_app_runtime::vm::ports::Navigation::Push);
            s.apply(UiUpdate::Page(library(8, 901)), cx);
            s.navigation(9, ytm_app_runtime::vm::ports::Navigation::Back);
            s.apply(UiUpdate::Page(library(9, 902)), cx);
            assert_eq!(s.history_forward.len(), 1);
        })
    });
    click(cx, "org-tag-calm");
    assert_eq!(pop(&cmd), command("tag", "calm", ""));
    let focus = cx.update(|w, cx| w.focused(cx).unwrap());
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            s.apply(UiUpdate::Page(library(10, 903)), cx);
            assert_eq!(s.history_forward.len(), 1);
            assert_eq!(s.history_back.len(), 0);
        })
    });
    cx.update(|w, _| assert!(focus.is_focused(w)));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            s.navigation(11, ytm_app_runtime::vm::ports::Navigation::Forward);
            s.apply(UiUpdate::Page(library(11, 904)), cx);
            assert_eq!(s.history_back.len(), 1);
        })
    });
}

#[gpui_kit::test]
fn organisation_readiness_retry_and_mosaic_budget_keys(cx: &mut TestAppContext) {
    let (v, cx, cmd, _rt) = setup(cx);
    mount(&v, cx);
    cx.update(|w, cx| {
        v.update(cx, |s, cx| {
            let mut state = s.organisation.clone();
            state.enabled = false;
            state.status = "Synthetic read failure. Retry.".into();
            state.artwork.insert(
                "folder-a".into(),
                vec!["synthetic-a".into(), "synthetic-b".into()],
            );
            s.artwork.seed(
                "folder\nsynthetic-a\nsynthetic-b",
                crate::artwork::pixels(s.card_width - 12., w.scale_factor()),
            );
            s.apply(UiUpdate::Organisation(state), cx);
            s.apply(UiUpdate::Page(library(7, 901)), cx);
            assert_eq!(
                s.cards[0].thumbnail.as_deref(),
                Some("folder\nsynthetic-a\nsynthetic-b")
            );
        })
    });
    click(cx, "org-new");
    assert_eq!(pop(&cmd), None);
    click(cx, "org-retry");
    assert_eq!(pop(&cmd), command("retry", "", ""));
    assert_eq!(crate::artwork::folder_key(&[]), None);
    assert_eq!(
        crate::artwork::folder_key(&vec!["tile".into(); 8])
            .unwrap()
            .lines()
            .count(),
        5
    );
    cx.update(|w, _| {
        let node = find(w, &[], &"organisation-status".into()).unwrap();
        assert_eq!(node.label(), Some("Synthetic read failure. Retry."));
    });
}

#[gpui_kit::test]
fn organisation_folder_headers_use_generation_and_busy_readiness(cx: &mut TestAppContext) {
    use ytm_app_runtime::vm::pages::{Header, HeaderAction};
    let (v, cx, cmd, _rt) = setup(cx);
    mount(&v, cx);
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            let mut p = library(7, 950);
            p.kind = PageKind::Page;
            p.chips.clear();
            p.rows.insert(
                0,
                FlatRow::Header(Header {
                    title: "Local folder".into(),
                    subtitle: "3 playlists".into(),
                    detail: String::new(),
                    thumbnail: None,
                    round: false,
                    actions: vec![
                        HeaderAction::FolderRename,
                        HeaderAction::FolderPin,
                        HeaderAction::FolderUnpin,
                        HeaderAction::FolderDelete,
                    ],
                }),
            );
            s.apply(UiUpdate::Page(p), cx);
        })
    });
    for i in 0usize..4 {
        click(cx, ("header-action", i));
        assert_eq!(pop(&cmd), Some(UiCommand::HeaderAction(i, 950)));
    }
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            let mut state = s.organisation.clone();
            state.enabled = false;
            s.apply(UiUpdate::Organisation(state), cx);
        })
    });
    click(cx, ("header-action", 3usize));
    assert_eq!(pop(&cmd), None);
}

#[gpui_kit::test]
fn organisation_long_dialog_tab_reveals_choices_and_traps_focus(cx: &mut TestAppContext) {
    let (v, cx, cmd, _rt) = setup(cx);
    mount(&v, cx);
    cx.simulate_resize(size(px(900.), px(500.)));
    editor(&v, cx, "tags", "PLone", "", true);
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            let mut state = s.organisation.clone();
            state.dialog.as_mut().unwrap().choices = (0..40)
                .map(|i| (i.to_string(), format!("Tag {i}")))
                .collect();
            s.apply(UiUpdate::Organisation(state), cx);
        })
    });
    for _ in 0..46 {
        full_key(cx, "tab");
        cx.update(|w, cx| {
            assert!(
                v.read(cx)
                    .popup
                    .as_ref()
                    .unwrap()
                    .read(cx)
                    .focus
                    .contains_focused(w, cx)
            );
            let surface = find(w, &[], &"popup-surface".into()).unwrap().bounds();
            for i in 0usize..43 {
                let node = find(w, &[], &("popup-choice", i).into()).unwrap();
                if node.focused() == Some(true) {
                    assert!(
                        node.bounds().top() >= surface.top()
                            && node.bounds().bottom() <= surface.bottom(),
                        "focused choice {i} is clipped: {:?} / {surface:?}",
                        node.bounds()
                    );
                }
            }
        });
    }
    assert_eq!(pop(&cmd), None);
}

#[gpui_kit::test]
fn organisation_move_to_new_folder_keeps_original_opener(cx: &mut TestAppContext) {
    let (v, cx, cmd, _rt) = setup(cx);
    mount(&v, cx);
    cx.update(|w, cx| {
        v.update(cx, |s, cx| {
            s.card_selected = 1;
            s.card_focus.focus(w, cx);
            s.organisation_opener = Some(s.card_focus.clone());
        })
    });
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            let mut state = s.organisation.clone();
            state.dialog = Some(org::Editor {
                kind: "move".into(),
                id: "PLone".into(),
                title: "Move to folder".into(),
                choices: vec![("new".into(), "New folder…".into())],
                ..Default::default()
            });
            s.apply(UiUpdate::Organisation(state), cx);
        })
    });
    full_key(cx, "enter");
    assert_eq!(pop(&cmd), command("choose", "new", ""));
    editor(&v, cx, "folder-for-move", "", "", true);
    full_key(cx, "escape");
    assert_eq!(pop(&cmd), command("cancel", "", ""));
    editor(&v, cx, "", "", "", true);
    cx.update(|w, cx| assert!(v.read(cx).card_focus.is_focused(w)));
}

#[gpui_kit::test]
fn organisation_chip_overflow_reveals_keyboard_focus_and_saved_menu(cx: &mut TestAppContext) {
    let (v, cx, cmd, _rt) = setup(cx);
    mount(&v, cx);
    cx.simulate_resize(size(px(900.), px(650.)));
    cx.update(|w, cx| {
        v.update(cx, |s, cx| {
            let mut state = s.organisation.clone();
            state.chips.extend((0..12).map(|i| org::Chip {
                id: format!("long-{i}"),
                text: format!("Long tag label {i}"),
                selected: false,
                saved: false,
            }));
            s.apply(UiUpdate::Organisation(state), cx);
            s.filter_input.focus_handle(cx).focus(w, cx);
        });
    });
    let mut revealed = 0;
    for _ in 0..20 {
        full_key(cx, "tab");
        cx.update(|w, _| {
            let viewport = find(w, &[], &"organisation-chips".into()).unwrap().bounds();
            for i in 0..12 {
                let id = SharedString::from(format!("org-tag-long-{i}"));
                let node = find(w, &[], &id.into()).unwrap();
                if node.focused() == Some(true) {
                    assert!(
                        node.bounds().left() >= viewport.left()
                            && node.bounds().right() <= viewport.right(),
                        "clipped chip {i}: {:?} / {viewport:?}",
                        node.bounds()
                    );
                    revealed += 1;
                }
            }
        });
    }
    assert_eq!(revealed, 12);
    assert_eq!(pop(&cmd), None);
    cx.update(|w, cx| v.read(cx).filter_input.focus_handle(cx).focus(w, cx));
    full_key(cx, "tab");
    full_key(cx, "tab");
    full_key(cx, "shift-f10");
    click(cx, ("popup-choice", 0usize));
    assert_eq!(pop(&cmd), command("rename-filter", "saved-a", ""));
}

#[gpui_kit::test]
fn audit_replaced_delete_before_render_rejects_old_confirmation(cx: &mut TestAppContext) {
    let (v, cx, cmd, _rt) = setup(cx);
    mount(&v, cx);
    editor(&v, cx, "delete", "folder-a", "", true);
    let old = cx.update(|_, cx| v.read(cx).popup.clone().unwrap());
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            let mut state = s.organisation.clone();
            state.dialog = Some(org::Editor {
                kind: "delete".into(),
                id: "folder-b".into(),
                title: "Delete newer folder B?".into(),
                ..Default::default()
            });
            s.apply(UiUpdate::Organisation(state), cx);
        });
        old.update(cx, |_, cx| cx.emit(Dismiss(Some(1))));
    });
    assert_eq!(
        pop(&cmd),
        None,
        "old folder-A confirmation must not submit current folder-B editor"
    );
}

#[gpui_kit::test]
fn audit_move_folder_named_cancel_keeps_cancel_keyboard_action(cx: &mut TestAppContext) {
    let (v, cx, cmd, _rt) = setup(cx);
    mount(&v, cx);
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            let mut state = s.organisation.clone();
            state.dialog = Some(org::Editor {
                kind: "move".into(),
                id: "PLone".into(),
                title: "Move to folder".into(),
                choices: vec![
                    ("folder-cancel".into(), "Cancel".into()),
                    ("folder-other".into(), "Other folder".into()),
                ],
                ..Default::default()
            });
            s.apply(UiUpdate::Organisation(state), cx);
        })
    });
    full_key(cx, "home");
    full_key(cx, "enter");
    assert_eq!(
        pop(&cmd),
        command("cancel", "", ""),
        "Home must focus the actual Cancel action, even with a folder named Cancel"
    );
}

#[gpui_kit::test]
fn organisation_replacement_dismissal_seq_epoch_and_revision_fence_before_repaint(
    cx: &mut TestAppContext,
) {
    let (v, cx, cmd, _rt) = setup(cx);
    mount(&v, cx);
    for boundary in 0..4 {
        editor(&v, cx, "delete", "folder-a", "", true);
        let old = cx.update(|_, cx| v.read(cx).popup.clone().unwrap());
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut next = s.organisation.clone();
                match boundary {
                    0 => next.dialog = None,
                    1 => next.dialog.as_mut().unwrap().revision += 1,
                    2 => s.filter.visit += 1,
                    _ => s.account_epoch += 1,
                }
                s.apply(UiUpdate::Organisation(next), cx);
            });
            old.update(cx, |_, cx| cx.emit(Dismiss(Some(1))));
        });
        assert_eq!(pop(&cmd), None, "boundary {boundary}");
        // Reopening the same target never revives an old entity's subscription.
        editor(&v, cx, "delete", "folder-a", "", true);
        cx.update(|_, cx| old.update(cx, |_, cx| cx.emit(Dismiss(Some(1)))));
        assert_eq!(pop(&cmd), None);
        cx.update(|_, cx| {
            v.update(cx, |s, _| {
                s.filter.visit = 41;
                s.account_epoch = 0;
            })
        });
    }
}

#[gpui_kit::test]
fn organisation_duplicate_choice_names_keep_target_focus_through_rename_and_reorder(
    cx: &mut TestAppContext,
) {
    let (v, cx, cmd, _rt) = setup(cx);
    mount(&v, cx);
    let choices = vec![
        ("folder-cancel".into(), "Cancel".into()),
        ("folder-new".into(), "New folder…".into()),
        ("folder-one".into(), "Same name".into()),
        ("folder-two".into(), "Same name".into()),
        ("new".into(), "New folder…".into()),
    ];
    for (keys, action, id) in [
        (vec!["home", "enter"], "cancel", ""),
        (vec!["end", "enter"], "choose", "new"),
        (
            vec!["home", "down", "down", "enter"],
            "choose",
            "folder-new",
        ),
        (
            vec!["home", "down", "down", "down", "enter"],
            "choose",
            "folder-one",
        ),
        (vec!["end", "up", "enter"], "choose", "folder-two"),
        (vec!["escape"], "cancel", ""),
    ] {
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                let mut next = s.organisation.clone();
                next.dialog = Some(org::Editor {
                    kind: "move".into(),
                    id: "PLone".into(),
                    choices: choices.clone(),
                    ..Default::default()
                });
                s.apply(UiUpdate::Organisation(next), cx);
            })
        });
        for key in keys {
            full_key(cx, key);
        }
        assert_eq!(pop(&cmd), command(action, id, ""));
        assert_eq!(pop(&cmd), None);
    }
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            s.organisation_dirty = true;
            cx.notify();
        })
    });
    full_key(cx, "end");
    full_key(cx, "up");
    let focused = cx.update(|w, cx| w.focused(cx).unwrap());
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            let mut next = s.organisation.clone();
            let choices = &mut next.dialog.as_mut().unwrap().choices;
            choices[3].1 = "Renamed".into();
            choices.swap(0, 3);
            s.apply(UiUpdate::Organisation(next), cx);
        })
    });
    cx.update(|w, _| assert!(focused.is_focused(w)));
    full_key(cx, "enter");
    assert_eq!(pop(&cmd), command("choose", "folder-two", ""));
}

#[gpui_kit::test]
fn organisation_stale_unavailable_member_removal_dispatches_nothing(cx: &mut TestAppContext) {
    let (v, cx, cmd, _rt) = setup(cx);
    for boundary in 0..3 {
        mount(&v, cx);
        cx.update(|w, cx| {
            v.update(cx, |s, cx| {
                s.card_selected = 2;
                s.card_focus.focus(w, cx);
            })
        });
        full_key(cx, "menu");
        let old = cx.update(|_, cx| v.read(cx).popup.clone().unwrap());
        cx.update(|_, cx| {
            v.update(cx, |s, cx| match boundary {
                0 => {
                    let mut page = library(7, 901);
                    if let FlatRow::Cards { cards, .. } = &mut page.rows[0] {
                        cards[2].id = "PLreplacement".into();
                    }
                    s.apply(UiUpdate::Page(page), cx);
                }
                1 => s.apply(UiUpdate::Page(library(8, 901)), cx),
                _ => s.account_changed(1, cx),
            });
            old.update(cx, |_, cx| cx.emit(Dismiss(Some(0))));
        });
        assert_eq!(pop(&cmd), None, "stale member boundary {boundary}");
    }
}
