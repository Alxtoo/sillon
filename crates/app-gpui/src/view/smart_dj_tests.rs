use super::*;
use crate::view::{
    regressions::{full_key, setup},
    search_actions::tests::page,
};
use core::prelude::v1::test;
use gpui_kit::base::test_support::find;
use ytm_app_runtime::vm::{
    model::{PageKind, dj_model, dj_prompt_model, smart_assist},
    smart_editor::Editor,
    smart_tree::{Command as TreeCommand, Op},
};
use ytm_core::smart::{Condition, Group, Mode, Node, SmartPlaylist};

fn pop(commands: &Commands) -> Option<UiCommand> {
    loop {
        let command = commands.pop();
        if !matches!(command, Some(UiCommand::NearEnd(_))) {
            return command;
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
/// The editor instance its tree commands must name.
fn instance_of(e: &Editor) -> u64 {
    e.tree.as_ref().map_or(0, |t| t.instance)
}
/// The GPUI editor: the top-level group (node 1) holds one condition (node 2).
fn editor() -> Editor {
    let rules = SmartPlaylist {
        root: Group {
            mode: Mode::All,
            items: vec![Node::Condition(Condition::Liked { value: true })],
        },
        ..Default::default()
    };
    let mut e = Editor::new(
        &rules,
        vec![
            ("PLone".into(), "Cancel".into()),
            ("PLtwo".into(), "Cancel".into()),
        ],
    );
    e.enable_tree(&rules.root);
    e.preview = "1 songs match".into();
    e.can_save = true;
    e
}
/// The tree operation of a command, ignoring its sequence; the generation is the page's (7).
fn op(command: Option<UiCommand>) -> Option<Op> {
    match command? {
        UiCommand::SmartTree(TreeCommand { op, .. }, 7) => Some(op),
        other => panic!("not a tree command: {other:?}"),
    }
}
fn dj() -> dj_model::View {
    dj_model::View {
        on: false,
        ready: true,
        busy: false,
        error: false,
        needs_index: false,
        play_now: false,
        minutes: 0,
        estimate: String::new(),
        can_start: true,
        status: "Off · planning from Whole library".into(),
        note: "Only 0 songs fit these settings".into(),
        knobs: Default::default(),
        sources: vec!["Whole library".into(), "Cancel".into(), "Cancel".into()],
        tags: vec![("calm".into(), "Calm".into())],
        source: 0,
        preview: vec![],
        locked: vec![],
        revision: 8,
    }
}
fn mount(s: &mut View, kind: PageKind, cx: &mut Context<View>) {
    let mut p = page(1, 7, &[]);
    p.kind = kind;
    s.apply(UiUpdate::Page(p), cx);
}

#[gpui_kit::test]
fn home_shelves_reflow_and_keep_their_runtime_targets(cx: &mut TestAppContext) {
    let (view, cx, commands, _rt) = setup(cx);
    cx.simulate_resize(size(px(1280.), px(900.)));
    let mut home = page(1, 7, &["a", "b", "c", "d", "e", "f"]);
    home.kind = PageKind::Home;
    let FlatRow::Row { mut row, .. } = home.rows[0].clone() else {
        unreachable!()
    };
    row.kind = ytm_app_runtime::vm::rows::RowKind::Playlist;
    home.rows.insert(
        0,
        FlatRow::Title {
            text: "Quick picks".into(),
            more: false,
            section: 0,
        },
    );
    home.rows.push(FlatRow::Title {
        text: "Your mixes".into(),
        more: true,
        section: 2,
    });
    home.rows.push(FlatRow::Cards {
        section: 3,
        cards: (0..20)
            .map(|i| {
                row.id = format!("mix{i}");
                row.clone()
            })
            .collect(),
    });
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            s.signed_in = true;
            s.apply(UiUpdate::Page(home), cx);
            s.apply(UiUpdate::Dj(dj()), cx);
        })
    });
    cx.update(|w, cx| {
        assert!(find(w, &[], &"home-open-dj".into()).is_none());
        let s = view.read(cx);
        let picks = s.row_bounds.borrow();
        assert_eq!(picks[&1].size.height, px(52.));
        assert_eq!(picks[&1].top(), picks[&3].top());
        assert_eq!(picks[&2].left() - picks[&1].right(), px(24.));
        assert!(picks[&4].top() > picks[&1].top());
        let cards = s.card_bounds.borrow();
        assert_eq!(cards[&0].size.width, px(160.));
        assert_eq!(cards[&1].left() - cards[&0].right(), px(20.));
        assert!(!cards.contains_key(&19));
        let link = find(w, &[], &("home-library", 7usize).into())
            .unwrap()
            .bounds();
        assert_eq!(link.right(), s.scroll.viewport_bounds().right());
    });
    while commands.pop().is_some() {}
    cx.simulate_keystrokes("right down enter");
    assert_eq!(
        pop(&commands),
        Some(UiCommand::Activate {
            generation: 7,
            row: 5,
            card: None
        })
    );
    cx.simulate_resize(size(px(900.), px(900.)));
    cx.update(|w, cx| {
        let s = view.read(cx);
        assert_eq!(s.selected, 5);
        assert_eq!(
            s.row_bounds.borrow()[&1].left(),
            s.row_bounds.borrow()[&2].left()
        );
        s.card_focus.clone().focus(w, cx);
    });
    cx.simulate_keystrokes(&format!("{}enter", "right ".repeat(19)));
    assert_eq!(
        pop(&commands),
        Some(UiCommand::Activate {
            generation: 7,
            row: 8,
            card: Some(19)
        })
    );
    cx.update(|_, cx| {
        let s = view.read(cx);
        let b = s.card_bounds.borrow()[&19];
        assert!(b.right() <= s.scroll.viewport_bounds().right());
    });
    full_key(cx, "shift-f10");
    cx.update(|_, cx| {
        let s = view.read(cx);
        assert_eq!(
            s.popup.as_ref().unwrap().read(cx).anchor,
            Some(s.card_bounds.borrow()[&19].bottom_left())
        );
    });
    full_key(cx, "escape");
    click(cx, ("home-library", 7usize));
    assert_eq!(pop(&commands), Some(UiCommand::NavKey("library".into())));
    click(cx, ("home-more", 7usize));
    assert_eq!(pop(&commands), Some(UiCommand::SeeAll(7, 7)));
    cx.update(|_, cx| {
        view.update(cx, |s, cx| {
            let mut active = dj();
            active.on = true;
            s.apply(UiUpdate::Dj(active), cx);
        })
    });
    click(cx, "home-open-dj");
    assert_eq!(pop(&commands), Some(UiCommand::NavKey("dj".into())));
}

#[gpui_kit::test]
fn smart_editor_commands_runtime_validation_and_preview_focus(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    cx.simulate_resize(size(px(1280.), px(1400.)));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            mount(s, PageKind::SmartEditor, cx);
            s.apply(UiUpdate::SmartEditor(editor()), cx);
        })
    });
    click(cx, ("smart-mode", 1usize));
    click(cx, ("popup-choice", 1usize));
    assert_eq!(
        op(pop(&commands)),
        Some(Op::Mode {
            group: 1,
            mode: Mode::Any
        })
    );
    click(cx, ("smart-add-condition", 1usize));
    assert_eq!(op(pop(&commands)), Some(Op::AddCondition { group: 1 }));
    let current = cx.update(|_, cx| v.read(cx).smart.editor.clone().unwrap());
    let action = |a| {
        Some(UiCommand::SmartAssist(
            smart_assist::Command::from_view(&current, a),
            7,
        ))
    };
    click(cx, "smart-save");
    assert_eq!(pop(&commands), action(smart_assist::Action::Save));
    click(cx, "smart-cancel");
    assert_eq!(pop(&commands), action(smart_assist::Action::Close));
    cx.update(|w, cx| {
        v.update(cx, |s, cx| {
            let input = s.smart.inputs[&("name", 0, 0)].clone();
            input.focus_handle(cx).focus(w, cx);
            // A validation update of the same editor instance.
            let mut e = s.smart.editor.clone().unwrap();
            e.preview = "0 songs match".into();
            e.can_save = false;
            e.error = "Runtime invalid".into();
            s.apply(UiUpdate::SmartEditor(e), cx);
        })
    });
    cx.update(|w, cx| {
        let s = v.read(cx);
        assert!(
            s.smart.inputs[&("name", 0, 0)]
                .focus_handle(cx)
                .is_focused(w)
        );
        assert!(s.history_back.is_empty() && s.history_forward.is_empty());
        assert!(!s.smart.editor.as_ref().unwrap().can_save);
    });
    click(cx, "smart-save");
    assert_eq!(pop(&commands), None);
}

#[gpui_kit::test]
fn smart_structural_update_retires_open_choice_and_stale_page_commands(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    cx.simulate_resize(size(px(1280.), px(1200.)));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            mount(s, PageKind::SmartEditor, cx);
            s.apply(UiUpdate::SmartEditor(editor()), cx);
        })
    });
    click(cx, ("smart-field", 2usize));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            let old = s.popup.clone().unwrap();
            // The runtime replaced node 2 with a nested group meanwhile.
            let mut e = editor();
            e.tree_command(TreeCommand {
                instance: instance_of(&e),
                op: Op::AddGroup { group: 1 },
                seq: 1,
            });
            e.tree_command(TreeCommand {
                instance: instance_of(&e),
                op: Op::Remove { node: 2 },
                seq: 2,
            });
            s.apply(UiUpdate::SmartEditor(e), cx);
            old.update(cx, |_, cx| {
                cx.emit(crate::components::popup::Dismiss(Some(3)))
            });
        })
    });
    assert_eq!(pop(&commands), None);
    cx.update(|w, _| {
        // Nested rules are editable: no notice, and the new group's controls are mounted.
        assert!(find(w, &[], &"smart-nested".into()).is_none());
        assert!(find(w, &[], &"nested-deferred".into()).is_none());
        assert!(find(w, &[], &("smart-field", 2usize).into()).is_none());
        assert!(find(w, &[], &("smart-mode", 3usize).into()).is_some());
        assert!(find(w, &[], &("smart-field", 4usize).into()).is_some());
    });
    click(cx, "smart-sort-choice");
    click(cx, ("popup-choice", 0usize));
    assert_eq!(op(pop(&commands)), Some(Op::Sort(0)));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            mount(s, PageKind::Page, cx);
            for c in [
                UiCommand::SmartSave(7),
                UiCommand::SmartCancel(7),
                UiCommand::SmartEdit("name".into(), 0, "stale".into(), 7),
            ] {
                s.send(c, cx);
            }
        })
    });
    assert_eq!(pop(&commands), None);
}

#[gpui_kit::test]
fn smart_choice_duplicate_labels_keep_distinct_keyboard_targets(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    cx.simulate_resize(size(px(1280.), px(1200.)));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            mount(s, PageKind::SmartEditor, cx);
            let mut e = editor();
            e.tree_command(TreeCommand {
                instance: instance_of(&e),
                op: Op::Field { node: 2, field: 1 },
                seq: 1,
            });
            s.apply(UiUpdate::SmartEditor(e), cx);
        })
    });
    click(cx, ("smart-value", 2usize));
    full_key(cx, "end");
    full_key(cx, "enter");
    assert_eq!(
        op(pop(&commands)),
        Some(Op::Value {
            node: 2,
            field: 1,
            value: "PLtwo".into()
        })
    );
    cx.update(|w, cx| assert!(v.read(cx).root_focus.contains_focused(w, cx)));
}

#[gpui_kit::test]
fn dj_discovery_and_preview_follow_the_mix_and_available_width(cx: &mut TestAppContext) {
    let (v, cx, _commands, _rt) = setup(cx);
    for (width, level, expected) in [(1280., 1, "25%"), (720., 4, "100%")] {
        cx.simulate_resize(size(px(width), px(1200.)));
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                mount(s, PageKind::SmartDj, cx);
                let mut model = dj();
                model.knobs.discovery = level;
                s.apply(UiUpdate::Dj(model), cx);
            })
        });
        cx.update(|w, _| {
            let gauge = find(w, &[], &"dj-discovery-value".into()).unwrap();
            assert_eq!(gauge.value(), Some(expected));
            let source = find(w, &[], &"dj-source".into()).unwrap().bounds();
            let refresh = find(w, &[], &"dj-refresh".into()).unwrap().bounds();
            if width == 1280. {
                assert!(refresh.left() >= source.right());
            } else {
                assert!(refresh.top() >= source.bottom());
            }
        });
    }
}

#[gpui_kit::test]
fn dj_consumer_choices_keyboard_slider_and_manual_prompt_fence(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    cx.simulate_resize(size(px(1280.), px(1400.)));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            mount(s, PageKind::SmartDj, cx);
            s.apply(UiUpdate::Dj(dj()), cx);
        })
    });
    click(cx, "dj-source");
    click(cx, ("popup-choice", 2usize));
    assert!(matches!(pop(&commands),Some(UiCommand::DjPrompt(c)) if c.action=="edit"));
    assert_eq!(pop(&commands), Some(UiCommand::Dj("source".into(), 2, 8)));
    click(cx, "dj-length");
    click(cx, ("popup-choice", 3usize));
    assert!(matches!(pop(&commands),Some(UiCommand::DjPrompt(c)) if c.action=="edit"));
    assert_eq!(
        pop(&commands),
        Some(UiCommand::Dj("duration".into(), 45, 8))
    );
    click(cx, "dj-toggle");
    assert!(matches!(pop(&commands),Some(UiCommand::DjPrompt(c)) if c.action=="edit"));
    assert_eq!(pop(&commands), Some(UiCommand::Dj("toggle".into(), 0, 8)));
    click(cx, "dj-advanced-toggle");
    cx.update(|w, cx| v.update(cx, |s, cx| s.dj.sliders[0].focus_handle(cx).focus(w, cx)));
    full_key(cx, "right");
    assert!(matches!(pop(&commands),Some(UiCommand::DjPrompt(c)) if c.action=="edit"));
    assert_eq!(
        pop(&commands),
        Some(UiCommand::Dj("discovery".into(), 3, 8))
    );
    assert_eq!(pop(&commands), None);
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            let mut next = dj();
            next.revision = 9;
            next.busy = true;
            s.apply(UiUpdate::Dj(next), cx);
            s.send(UiCommand::Dj("accept".into(), 0, 8), cx);
        })
    });
    assert_eq!(pop(&commands), None);
}

#[gpui_kit::test]
fn prompt_review_cancel_retry_readiness_settings_and_secret_free_consumer(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    cx.simulate_resize(size(px(1280.), px(1400.)));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            mount(s, PageKind::SmartDj, cx);
            s.apply(UiUpdate::Dj(dj()), cx);
            s.apply(
                UiUpdate::DjPrompt(dj_prompt_model::View {
                    visible: true,
                    ready: true,
                    enabled: true,
                    revision: 11,
                    text: "More discoveries".into(),
                    note: "Sends your text to 127.0.0.1.".into(),
                    ..Default::default()
                }),
                cx,
            );
        })
    });
    click(cx, "prompt-submit");
    assert_eq!(pop(&commands), Some(dj::prompt_command("submit", "", 11)));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            let mut p = s.dj.prompt.clone();
            p.summary = "Interpreted as: Discovery 3/4".into();
            p.revision = 12;
            s.apply(UiUpdate::DjPrompt(p), cx);
        })
    });
    click(cx, "prompt-apply");
    assert_eq!(pop(&commands), Some(dj::prompt_command("apply", "", 12)));
    click(cx, "prompt-cancel");
    assert_eq!(pop(&commands), Some(dj::prompt_command("cancel", "", 12)));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            let mut p = s.dj.prompt.clone();
            p.error = "Rate limited by the provider — try again later";
            p.summary.clear();
            p.revision = 13;
            s.apply(UiUpdate::DjPrompt(p), cx);
            s.send(dj::prompt_command("apply", "", 12), cx);
        })
    });
    assert_eq!(pop(&commands), None);
    click(cx, "prompt-retry-button");
    assert_eq!(pop(&commands), Some(dj::prompt_command("retry", "", 13)));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            let mut p = s.dj.prompt.clone();
            p.ready = false;
            p.busy = true;
            p.summary.clear();
            s.apply(UiUpdate::DjPrompt(p), cx);
        })
    });
    click(cx, "prompt-submit");
    assert_eq!(pop(&commands), None);
    click(cx, "prompt-cancel");
    assert_eq!(pop(&commands), Some(dj::prompt_command("cancel", "", 13)));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            s.account_changed(2, cx);
            assert!(s.dj.prompt.text.is_empty());
            assert!(s.dj.view.is_none());
        })
    });
}

#[gpui_kit::test]
fn dj_settings_preserve_slint_actions_and_runtime_echo_keeps_focus(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    cx.simulate_resize(size(px(1280.), px(1400.)));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            mount(s, PageKind::Settings, cx);
            s.settings_category = 5;
            s.settings = Some(super::settings::tests::settings());
            s.apply(
                UiUpdate::DjPrompt(dj_prompt_model::View {
                    base_url: "http://127.0.0.1:1234/v1".into(),
                    model: "fixture".into(),
                    key_status: "API key: set in config.toml",
                    ..Default::default()
                }),
                cx,
            );
        })
    });
    click(cx, "dj-enabled");
    assert_eq!(
        pop(&commands),
        Some(dj::prompt_command("enabled", "true", 0))
    );
    cx.update(|w, cx| {
        v.update(cx, |s, cx| {
            s.dj.inputs["url"].focus_handle(cx).focus(w, cx);
            let mut p = s.dj.prompt.clone();
            p.enabled = true;
            s.apply(UiUpdate::DjPrompt(p), cx);
        })
    });
    cx.update(|w, cx| assert!(v.read(cx).dj.inputs["url"].focus_handle(cx).is_focused(w)));
    click(cx, "dj-names");
    assert_eq!(pop(&commands), Some(dj::prompt_command("names", "true", 0)));
}

#[gpui_kit::test]
fn dj_preview_targets_busy_readiness_and_navigation_retire_old_controls(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    cx.simulate_resize(size(px(1280.), px(1600.)));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            mount(s, PageKind::SmartDj, cx);
            let mut d = dj();
            d.play_now = true;
            d.preview = vec![ytm_core::dj::Planned {
                track: ytm_core::models::Track {
                    video_id: "p1100000001".into(),
                    title: "Cancel".into(),
                    artists: vec![],
                    album: None,
                    duration_s: Some(60),
                    thumbnail: None,
                },
                reason: "Liked".into(),
            }];
            d.locked = vec![false];
            s.apply(UiUpdate::Dj(d), cx);
        })
    });
    for (id, action) in [
        (ElementId::from(("dj-lock", 0usize)), "lock"),
        (("dj-reject", 0usize).into(), "reject"),
        ("dj-accept".into(), "accept"),
        ("dj-play-now".into(), "play-now"),
        ("dj-refresh".into(), "refresh"),
    ] {
        click(cx, id);
        assert!(matches!(pop(&commands),Some(UiCommand::DjPrompt(c)) if c.action=="edit"));
        assert_eq!(pop(&commands), Some(UiCommand::Dj(action.into(), 0, 8)));
    }
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            let mut d = s.dj.view.clone().unwrap();
            d.busy = true;
            s.apply(UiUpdate::Dj(d), cx);
        })
    });
    click(cx, ("dj-lock", 0usize));
    click(cx, "dj-accept");
    click(cx, "dj-play-now");
    assert_eq!(pop(&commands), None);
    click(cx, "dj-source");
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            let old = s.popup.clone().unwrap();
            let mut p = page(2, 8, &[]);
            p.kind = PageKind::Page;
            s.apply(UiUpdate::Page(p), cx);
            old.update(cx, |_, cx| {
                cx.emit(crate::components::popup::Dismiss(Some(1)))
            });
            assert!(s.dj.sliders.is_empty() && s.dj.inputs.is_empty());
        })
    });
    assert_eq!(pop(&commands), None);
}

#[gpui_kit::test]
fn local_consumers_preserve_existing_back_forward_bookmarks(cx: &mut TestAppContext) {
    let (v, cx, _commands, _rt) = setup(cx);
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            mount(s, PageKind::SmartEditor, cx);
            s.history_back.push(Default::default());
            s.history_forward.push(Default::default());
            for n in 0..3 {
                let mut e = editor();
                e.preview = format!("{n} songs match");
                s.apply(UiUpdate::SmartEditor(e), cx);
                let mut d = dj();
                d.revision += n;
                s.apply(UiUpdate::Dj(d), cx);
                s.apply(
                    UiUpdate::DjPrompt(dj_prompt_model::View {
                        revision: n,
                        ..Default::default()
                    }),
                    cx,
                );
                let p = s.page.clone().unwrap();
                s.apply(UiUpdate::Page(p), cx);
                assert_eq!((s.history_back.len(), s.history_forward.len()), (1, 1));
                assert!(s.history_move.is_none());
            }
        })
    });
}

#[gpui_kit::test]
fn local_editor_preedit_owns_escape_and_shortcuts(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    cx.simulate_resize(size(px(1280.), px(1400.)));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            mount(s, PageKind::SmartEditor, cx);
            s.apply(UiUpdate::SmartEditor(editor()), cx);
        })
    });
    cx.update(|w, cx| {
        let input = v.read(cx).smart.inputs[&("name", 0, 0)].clone();
        input.focus_handle(cx).focus(w, cx);
        input.update(cx, |i, cx| {
            i.replace_and_mark_text_in_range(None, "に", Some(1..1), w, cx)
        });
    });
    while pop(&commands).is_some() {}
    full_key(cx, "escape");
    full_key(cx, "ctrl-l");
    full_key(cx, "enter");
    assert_eq!(pop(&commands), None);
    cx.update(|w, cx| {
        let input = v.read(cx).smart.inputs[&("name", 0, 0)].clone();
        assert!(input.focus_handle(cx).is_focused(w));
        assert!(input.update(cx, |i, cx| i.marked_text_range(w, cx).is_some()));
    });
}

const URL: &str = "http://127.0.0.1:1234/v1";
fn redraw(cx: &mut VisualTestContext) {
    cx.simulate_resize(size(px(1281.), px(1400.)));
    cx.simulate_resize(size(px(1280.), px(1400.)));
}
fn mount_dj_settings(v: &Entity<View>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            mount(s, PageKind::Settings, cx);
            s.settings_category = 5;
            s.settings = Some(super::settings::tests::settings());
            s.apply(
                UiUpdate::DjPrompt(dj_prompt_model::View {
                    model: "fixture".into(),
                    base_url: URL.into(),
                    revision: 1,
                    ..Default::default()
                }),
                cx,
            );
        })
    });
    redraw(cx);
}
fn echo(v: &Entity<View>, cx: &mut VisualTestContext, f: impl FnOnce(&mut dj_prompt_model::View)) {
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            let mut p = s.dj.prompt.clone();
            f(&mut p);
            s.apply(UiUpdate::DjPrompt(p), cx);
            cx.notify();
        })
    });
    redraw(cx);
}
fn field(v: &Entity<View>, cx: &mut VisualTestContext, action: &str) -> String {
    cx.update(|_, cx| v.read(cx).dj.inputs[action].read(cx).value().to_string())
}
/// Edits through the real text-insertion path and returns the single dispatched command.
fn edit(
    v: &Entity<View>,
    cx: &mut VisualTestContext,
    commands: &Commands,
    action: &str,
    range: std::ops::Range<usize>,
    text: &str,
) -> dj_prompt_model::Command {
    cx.update(|w, cx| {
        let input = v.read(cx).dj.inputs[action].clone();
        input.focus_handle(cx).focus(w, cx);
        input.update(cx, |s, cx| {
            s.replace_text_in_range(Some(range), text, w, cx)
        });
    });
    let c = sent(commands);
    assert_eq!(c.action, action);
    assert_eq!(pop(commands), None);
    c
}
fn sent(commands: &Commands) -> dj_prompt_model::Command {
    let Some(UiCommand::DjPrompt(c)) = pop(commands) else {
        panic!("the edit must dispatch")
    };
    c
}
/// The runtime's render after applying `c`: its bound, with the sequence it applied.
fn ack(v: &Entity<View>, cx: &mut VisualTestContext, c: &dj_prompt_model::Command) {
    echo(v, cx, |p| match c.action.as_str() {
        "url" => {
            p.base_url = c.text.chars().take(dj_prompt_model::URL_MAX).collect();
            p.url_seq = c.revision;
        }
        "model" => {
            p.model = c.text.chars().take(dj_prompt_model::MODEL_MAX).collect();
            p.model_seq = c.revision;
        }
        _ => {
            p.text = c.text.chars().take(dj_prompt_model::TEXT_MAX).collect();
            p.edit_seq = c.revision;
        }
    });
}

fn limit(action: &str) -> usize {
    match action {
        "url" => dj_prompt_model::URL_MAX,
        "model" => dj_prompt_model::MODEL_MAX,
        _ => dj_prompt_model::TEXT_MAX,
    }
}
/// An edit over the bound is refused whole: no command, the field unchanged.
fn refused(
    v: &Entity<View>,
    cx: &mut VisualTestContext,
    commands: &Commands,
    action: &str,
    range: std::ops::Range<usize>,
    text: &str,
) {
    let before = field(v, cx, action);
    cx.update(|w, cx| {
        let input = v.read(cx).dj.inputs[action].clone();
        input.focus_handle(cx).focus(w, cx);
        input.update(cx, |s, cx| {
            s.replace_text_in_range(Some(range), text, w, cx)
        });
    });
    assert_eq!(
        pop(commands),
        None,
        "{action}: an over-bound edit sends nothing"
    );
    redraw(cx);
    assert_eq!(
        field(v, cx, action),
        before,
        "{action}: the field keeps its text"
    );
}
/// Presses `keys` in the focused input, then has the runtime apply every edit they sent.
fn press(
    v: &Entity<View>,
    cx: &mut VisualTestContext,
    commands: &Commands,
    action: &str,
    keys: &str,
) -> String {
    full_key(cx, keys);
    let mut n = 0;
    while let Some(command) = pop(commands) {
        let UiCommand::DjPrompt(c) = command else {
            panic!("only DJ edits")
        };
        n += 1;
        assert!(n < 20, "unbounded acknowledgement loop");
        ack(v, cx, &c);
    }
    field(v, cx, action)
}

#[gpui_kit::test]
fn p115c_r1_001_dj_advanced_disclosure_publishes_expansion_state(cx: &mut TestAppContext) {
    let (v, cx, _commands, _rt) = setup(cx);
    cx.simulate_resize(size(px(1280.), px(1400.)));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            mount(s, PageKind::SmartDj, cx);
            s.apply(UiUpdate::Dj(dj()), cx);
        })
    });
    let state = |cx: &mut VisualTestContext| {
        cx.update(|w, _| {
            let node = find(w, &[], &"dj-advanced-toggle".into()).expect("disclosure");
            (node.expanded(), node.focused() == Some(true))
        })
    };
    assert_eq!(state(cx).0, Some(false), "collapsed state is published");
    click(cx, "dj-advanced-toggle");
    assert_eq!(state(cx).0, Some(true), "expanded state is published");
    for _ in 0..80 {
        if state(cx).1 {
            break;
        }
        full_key(cx, "tab");
    }
    assert_eq!(state(cx), (Some(true), true));
    full_key(cx, "space");
    assert_eq!(
        state(cx),
        (Some(false), true),
        "Space collapses, focus stays"
    );
    full_key(cx, "enter");
    assert_eq!(state(cx), (Some(true), true), "Enter expands, focus stays");
}

#[test]
fn p115c_r1_001_disclosure_node_offers_expand_and_collapse() {
    for open in [false, true] {
        let element =
            crate::components::disclosure(div().id("probe").role(Role::Button), open, |_, _, _| {});
        let mut node = gpui_kit::accesskit::Node::new(Role::Button);
        element.write_a11y_info(&mut node);
        assert_eq!(node.is_expanded(), Some(open));
        for action in [
            gpui_kit::accesskit::Action::Expand,
            gpui_kit::accesskit::Action::Collapse,
        ] {
            assert!(node.supports_action(action), "{action:?} is published");
        }
    }
}

#[gpui_kit::test]
fn p115c_r1_003_model_and_url_never_exceed_the_runtime_bound(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    mount_dj_settings(&v, cx);
    // 201 is refused; 200 is sent whole and applied.
    refused(&v, cx, &commands, "model", 0..7, &"x".repeat(201));
    let model = "x".repeat(dj_prompt_model::MODEL_MAX);
    let c = edit(&v, cx, &commands, "model", 0..7, &model);
    assert_eq!(c.text, model);
    echo(&v, cx, |p| p.revision = 2); // The cancel render: old value, old sequence.
    assert_eq!(field(&v, cx, "model"), model);
    ack(&v, cx, &c);
    assert_eq!(field(&v, cx, "model"), model);
    // At the bound a mid-field insertion is refused.
    refused(&v, cx, &commands, "model", 100..100, "y");
    // 2049 is refused; 2048 is accepted.
    let pasted = format!("http://127.0.0.1:1234/{}", "x".repeat(2026));
    assert_eq!(pasted.chars().count(), dj_prompt_model::URL_MAX);
    refused(
        &v,
        cx,
        &commands,
        "url",
        0..URL.len(),
        &format!("{pasted}x"),
    );
    let c = edit(&v, cx, &commands, "url", 0..URL.len(), &pasted);
    ack(&v, cx, &c);
    assert_eq!(field(&v, cx, "url"), pasted);
    // The runtime counts chars: multi-byte and combining characters are bounded as it does.
    let all = 0..dj_prompt_model::MODEL_MAX;
    refused(
        &v,
        cx,
        &commands,
        "model",
        all.clone(),
        &"\u{1f3b5}".repeat(201),
    );
    let notes = "\u{1f3b5}".repeat(199);
    let c = edit(&v, cx, &commands, "model", all, &notes);
    ack(&v, cx, &c);
    let end = notes.encode_utf16().count();
    refused(&v, cx, &commands, "model", end..end, "e\u{301}");
    let c = edit(&v, cx, &commands, "model", end..end, "e");
    ack(&v, cx, &c);
    assert_eq!(field(&v, cx, "model"), format!("{notes}e"));
    assert_eq!(field(&v, cx, "model").chars().count(), 200);
    assert_eq!(pop(&commands), None);
}

#[gpui_kit::test]
fn p115c_r2_ime_composition_sends_nothing_and_stays_within_the_bound(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    mount_dj_settings(&v, cx);
    let base = "x".repeat(dj_prompt_model::MODEL_MAX - 1);
    let c = edit(&v, cx, &commands, "model", 0..7, &base);
    ack(&v, cx, &c);
    let mark = |cx: &mut VisualTestContext, text: &str| {
        cx.update(|w, cx| {
            let input = v.read(cx).dj.inputs["model"].clone();
            input.update(cx, |i, cx| {
                i.replace_and_mark_text_in_range(Some(199..199), text, Some(0..0), w, cx);
                i.marked_text_range(w, cx).is_some()
            })
        })
    };
    assert!(
        !mark(cx, "\u{306b}\u{306b}"),
        "a composition over the bound is refused"
    );
    assert_eq!(field(&v, cx, "model"), base);
    assert!(mark(cx, "\u{306b}"));
    assert_eq!(pop(&commands), None, "an active composition sends nothing");
    // A render meanwhile leaves the composition alone, though the runtime differs.
    echo(&v, cx, |p| p.revision = 3);
    cx.update(|w, cx| {
        let input = v.read(cx).dj.inputs["model"].clone();
        assert_eq!(input.read(cx).value().chars().count(), 200);
        assert!(input.update(cx, |i, cx| i.marked_text_range(w, cx).is_some()));
        input.update(cx, |i, cx| i.replace_text_in_range(None, "\u{306b}", w, cx));
    });
    let commit = sent(&commands);
    assert_eq!(commit.text, format!("{base}\u{306b}"));
    assert_eq!(pop(&commands), None);
    ack(&v, cx, &commit);
    assert_eq!(field(&v, cx, "model"), commit.text);
    assert_eq!(pop(&commands), None);
}

#[gpui_kit::test]
fn p115c_r1_003_stale_echo_keeps_a_newer_local_edit(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    mount_dj_settings(&v, cx);
    let m1 = edit(&v, cx, &commands, "model", 0..7, "m1");
    let m12 = edit(&v, cx, &commands, "model", 2..2, "2");
    assert_eq!(field(&v, cx, "model"), "m12");
    for (stale, seq) in [("fixture", 0), ("m1", m1.revision), ("m1", m1.revision)] {
        // Cancel render, the ack of the older edit, then an unrelated render at that revision.
        echo(&v, cx, |p| {
            p.model = stale.into();
            p.model_seq = seq;
            p.revision = 2;
        });
        assert_eq!(
            field(&v, cx, "model"),
            "m12",
            "stale {stale} must not clobber"
        );
    }
    ack(&v, cx, &m12);
    assert_eq!(field(&v, cx, "model"), "m12");
}

#[gpui_kit::test]
fn p115c_r1_003_ime_composition_keeps_the_field_and_the_echo(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    mount_dj_settings(&v, cx);
    cx.update(|w, cx| {
        let input = v.read(cx).dj.inputs["model"].clone();
        input.focus_handle(cx).focus(w, cx);
        input.update(cx, |i, cx| {
            i.replace_and_mark_text_in_range(Some(7..7), "に", Some(1..1), w, cx)
        });
    });
    assert_eq!(pop(&commands), None);
    echo(&v, cx, |p| {
        p.model = "external".into();
        p.revision = 2;
    });
    cx.update(|w, cx| {
        let input = v.read(cx).dj.inputs["model"].clone();
        assert_eq!(input.read(cx).value().as_ref(), "fixtureに");
        assert!(input.update(cx, |i, cx| i.marked_text_range(w, cx).is_some()));
        input.update(cx, |i, cx| i.unmark_text(w, cx));
    });
    assert_eq!(pop(&commands), None);
    redraw(cx);
    assert_eq!(
        field(&v, cx, "model"),
        "external",
        "the echo was not consumed by the composition"
    );
}

// Ported from the round-2 audit (audit_r2_*): runtime-shaped acknowledgement schedules.
#[gpui_kit::test]
fn p115c_r2_001_older_echo_keeps_a_later_in_bound_edit(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    mount_dj_settings(&v, cx);
    let a = edit(&v, cx, &commands, "model", 0..7, &"x".repeat(200));
    let b = edit(&v, cx, &commands, "model", 0..1, "y");
    echo(&v, cx, |p| p.revision = 2); // A cancel render
    ack(&v, cx, &a); // A's acknowledgement
    // The user types again in the painted intermediate state, before B's acknowledgement.
    let c = edit(&v, cx, &commands, "model", 1..2, "z");
    echo(&v, cx, |p| p.revision = 3); // B cancel
    ack(&v, cx, &b);
    echo(&v, cx, |p| p.revision = 4); // C cancel
    ack(&v, cx, &c);
    let final_text = field(&v, cx, "model");
    assert!(
        final_text.starts_with("yz"),
        "B's in-bound y edit must survive; got prefix {:?}",
        &final_text[..2]
    );
    assert_eq!(final_text, format!("yz{}", "x".repeat(198)));
}

#[gpui_kit::test]
fn p115c_r2_001_verbatim_reverted_edit_is_not_resurrected(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    mount_dj_settings(&v, cx);
    let a = edit(&v, cx, &commands, "model", 0..7, "a");
    let b = edit(&v, cx, &commands, "model", 1..1, "b");
    let c = edit(&v, cx, &commands, "model", 1..2, ""); // C deletes b again
    echo(&v, cx, |p| p.revision = 2);
    ack(&v, cx, &a); // A's ack equals the field, but is not C's
    echo(&v, cx, |p| p.revision = 3);
    ack(&v, cx, &b);
    let after_b = field(&v, cx, "model");
    let d = edit(
        &v,
        cx,
        &commands,
        "model",
        after_b.len()..after_b.len(),
        "c",
    );
    echo(&v, cx, |p| p.revision = 4);
    ack(&v, cx, &c);
    echo(&v, cx, |p| p.revision = 5);
    ack(&v, cx, &d);
    assert_eq!(
        field(&v, cx, "model"),
        "ac",
        "a deleted character must not reappear in the final setting"
    );
}

#[gpui_kit::test]
fn p115c_r2_002_coalesced_prompt_at_bound_displays_accepted_text(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    let full = "x".repeat(dj_prompt_model::TEXT_MAX);
    mount_prompt(&v, cx, &full);
    refused(&v, cx, &commands, "edit", 501..501, "y");
    let sent = edit(&v, cx, &commands, "edit", 0..1, "y");
    assert_eq!(sent.text, format!("y{}", &full[1..]));
    let mut authoritative = cx.update(|_, cx| v.read(cx).dj.prompt.clone());
    authoritative.revision = 2;
    authoritative.text = sent.text.clone();
    authoritative.edit_seq = sent.revision;
    // The runtime edit emits adjacent cancel/final DjPrompt updates.
    let mut cancel = authoritative.clone();
    cancel.text = full;
    cancel.edit_seq = 0;
    deliver(
        &v,
        cx,
        vec![
            UiUpdate::DjPrompt(cancel),
            UiUpdate::DjPrompt(authoritative.clone()),
        ],
    );
    for _ in 0..5 {
        redraw(cx);
    }
    assert_eq!(
        field(&v, cx, "edit"),
        authoritative.text,
        "the accepted text must reach the field"
    );
}

// Ported from the round-3 audit (audit_r3_*).
#[gpui_kit::test]
fn p115c_r3_001_undo_and_redo_around_a_late_acknowledgement(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    mount_dj_settings(&v, cx);
    let full = "x".repeat(dj_prompt_model::MODEL_MAX);
    let keys = |cx: &mut VisualTestContext, keys: &str| press(&v, cx, &commands, "model", keys);
    // The audit's schedule: Undo before the runtime acknowledges the paste.
    let paste = edit(&v, cx, &commands, "model", 0..7, &full);
    assert_eq!(keys(cx, "ctrl-z"), "fixture");
    ack(&v, cx, &paste); // Late: the Undo's edit is newer.
    assert_eq!(field(&v, cx, "model"), "fixture");
    assert_eq!(keys(cx, "ctrl-y"), full);
    for _ in 0..2 {
        assert_eq!(keys(cx, "ctrl-z"), "fixture");
        assert_eq!(keys(cx, "ctrl-y"), full);
    }
}

#[gpui_kit::test]
fn p115c_r3_002_external_value_equal_to_a_skipped_edit_is_authoritative(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    mount_dj_settings(&v, cx);
    edit(&v, cx, &commands, "model", 0..7, "a");
    edit(&v, cx, &commands, "model", 1..1, "b");
    let last = edit(&v, cx, &commands, "model", 1..2, "");
    // Coalescing delivers only the last acknowledgement.
    ack(&v, cx, &last);
    echo(&v, cx, |p| p.model = "ab".into());
    assert_eq!(
        field(&v, cx, "model"),
        "ab",
        "external value equal to a skipped edit is authoritative"
    );
}

fn mount_prompt(v: &Entity<View>, cx: &mut VisualTestContext, text: &str) {
    cx.simulate_resize(size(px(1280.), px(1400.)));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            mount(s, PageKind::SmartDj, cx);
            s.apply(UiUpdate::Dj(dj()), cx);
            s.apply(
                UiUpdate::DjPrompt(dj_prompt_model::View {
                    text: text.into(),
                    revision: 1,
                    visible: true,
                    enabled: true,
                    ready: true,
                    ..Default::default()
                }),
                cx,
            );
        })
    });
    redraw(cx);
}
/// Delivers updates through the real mailbox, which coalesces adjacent prompt views.
fn deliver(v: &Entity<View>, cx: &mut VisualTestContext, updates: Vec<UiUpdate>) {
    use ytm_app_runtime::vm::ports::UiSink;
    let (mailbox, _wake) = crate::mailbox::Mailbox::new();
    for update in updates {
        mailbox.send(update);
    }
    for delivery in mailbox.drain() {
        let crate::mailbox::Delivery::Update(update) = delivery else {
            panic!("update")
        };
        cx.update(|_, cx| {
            v.update(cx, |s, cx| {
                s.apply(*update, cx);
                cx.notify();
            })
        });
    }
    redraw(cx);
}
/// Types `texts` into the prompt, has the real runtime apply them, then expire the session.
fn expiry_case(cx: &mut TestAppContext, texts: &[String], paint_edits: bool) {
    use ytm_app_runtime::vm::model::tests::prompt_expiry_trace;
    let (v, cx, commands, rt) = setup(cx);
    let (initial, page, ..) = rt.block_on(prompt_expiry_trace(vec![]));
    mount_prompt(&v, cx, "");
    cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::Page(page.clone()), cx)));
    echo(&v, cx, |p| *p = initial);
    let mut previous = String::new();
    let mut sent = vec![];
    for text in texts {
        let range = 0..previous.encode_utf16().count();
        sent.push(edit(&v, cx, &commands, "edit", range, text));
        previous = text.clone();
    }
    let (_, again, edits, expiry) = rt.block_on(prompt_expiry_trace(sent));
    assert_eq!(again.visit, page.visit);
    if paint_edits {
        deliver(&v, cx, edits);
        let accepted: String = previous.chars().take(dj_prompt_model::TEXT_MAX).collect();
        assert_eq!(field(&v, cx, "edit"), accepted);
        deliver(&v, cx, expiry);
    } else {
        deliver(&v, cx, edits.into_iter().chain(expiry).collect());
    }
    for _ in 0..3 {
        redraw(cx);
    }
    assert_eq!(
        field(&v, cx, "edit"),
        "",
        "the real runtime cleared the prompt on session expiry"
    );
    assert_eq!(pop(&commands), None);
}
#[gpui_kit::test]
fn p115c_r3_002_session_expiry_clears_a_coalesced_current_edit(cx: &mut TestAppContext) {
    expiry_case(cx, &["a".into()], false);
}
#[gpui_kit::test]
fn p115c_r3_002_session_expiry_clears_after_painted_repeated_edits(cx: &mut TestAppContext) {
    expiry_case(cx, &["a".into(), "".into(), "a".into()], true);
}
#[gpui_kit::test]
fn p115c_r3_edit_at_the_bound_converges_then_session_expiry_clears(cx: &mut TestAppContext) {
    expiry_case(cx, &["x".repeat(dj_prompt_model::TEXT_MAX)], true);
}

#[gpui_kit::test]
fn p115c_r2_smart_raw_values_have_no_bounding_echo_mismatch(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    cx.simulate_resize(size(px(1280.), px(1400.)));
    let mut e = editor();
    e.tree_command(TreeCommand {
        instance: instance_of(&e),
        op: Op::Field { node: 2, field: 3 },
        seq: 1,
    });
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            mount(s, PageKind::SmartEditor, cx);
            s.apply(UiUpdate::SmartEditor(e.clone()), cx);
        })
    });
    redraw(cx);
    // Raw (untrimmed, multi-byte) text within the bound reaches the runtime verbatim.
    let raw = format!("  {}  ", "に".repeat(150));
    let key = ("value", 2, 3);
    cx.update(|w, cx| {
        let input = v.read(cx).smart.inputs[&key].clone();
        input.focus_handle(cx).focus(w, cx);
        input.update(cx, |i, cx| i.replace_text_in_range(Some(0..0), &raw, w, cx));
    });
    let Some(UiCommand::SmartTree(command, 7)) = pop(&commands) else {
        panic!("edit dispatched")
    };
    assert_eq!(
        command.op,
        Op::Value {
            node: 2,
            field: 3,
            value: raw.clone()
        }
    );
    e.tree_command(command);
    let Some(ytm_app_runtime::vm::smart_tree::RowKind::Condition { form, .. }) =
        e.tree.as_ref().map(|t| t.rows[1].kind.clone())
    else {
        panic!()
    };
    assert_eq!(form.value, raw, "the editor stores raw values verbatim");
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            s.apply(UiUpdate::SmartEditor(e), cx);
            cx.notify();
        })
    });
    redraw(cx);
    cx.update(|_, cx| assert_eq!(v.read(cx).smart.inputs[&key].read(cx).value().as_ref(), raw));
}

// Ported from the round-4 audit (audit_r4_*), under the refuse-at-the-input contract.
fn r4_history(cx: &mut TestAppContext, action: &str) {
    let (v, cx, commands, _rt) = setup(cx);
    if action == "edit" {
        mount_prompt(&v, cx, "fixture");
    } else {
        mount_dj_settings(&v, cx);
    }
    let old = field(&v, cx, action);
    let all = 0..old.encode_utf16().count();
    let n = limit(action);
    // The over-bound paste is refused: no command and no history entry.
    refused(&v, cx, &commands, action, all.clone(), &"x".repeat(n + 1));
    let full = "x".repeat(n);
    let c = edit(&v, cx, &commands, action, all, &full);
    ack(&v, cx, &c);
    let c = edit(&v, cx, &commands, action, 0..1, "y");
    ack(&v, cx, &c);
    let edited = format!("y{}", "x".repeat(n - 1));
    let trace: Vec<String> = ["ctrl-z", "ctrl-z", "ctrl-z", "ctrl-y", "ctrl-y", "ctrl-y"]
        .into_iter()
        .map(|keys| press(&v, cx, &commands, action, keys))
        .collect();
    assert_eq!(
        trace,
        [&full, &old, &old, &full, &edited, &edited].map(String::clone),
        "{action}: Undo reaches every state and Redo loses none"
    );
}
#[gpui_kit::test]
fn p115c_r4_001_mixed_history_undo_redo_model(cx: &mut TestAppContext) {
    r4_history(cx, "model");
}
#[gpui_kit::test]
fn p115c_r4_001_mixed_history_undo_redo_url(cx: &mut TestAppContext) {
    r4_history(cx, "url");
}
#[gpui_kit::test]
fn p115c_r4_001_mixed_history_undo_redo_prompt(cx: &mut TestAppContext) {
    r4_history(cx, "edit");
}

fn r4_large_paste(cx: &mut TestAppContext, action: &str) {
    let (v, cx, commands, _rt) = setup(cx);
    if action == "edit" {
        mount_prompt(&v, cx, "");
    } else {
        mount_dj_settings(&v, cx);
    }
    let old = field(&v, cx, action);
    let c = edit(
        &v,
        cx,
        &commands,
        action,
        0..old.encode_utf16().count(),
        "a",
    );
    ack(&v, cx, &c);
    for len in [limit(action) + 1, 10_000] {
        refused(&v, cx, &commands, action, 0..1, &"x".repeat(len));
    }
    cx.update(|_, cx| assert!(v.read(cx).status.is_empty(), "nothing was rejected"));
    assert_eq!(
        press(&v, cx, &commands, action, "ctrl-z"),
        old,
        "{action}: refused pastes leave the history unchanged"
    );
}
#[gpui_kit::test]
fn p115c_r4_002_large_paste_is_refused_model(cx: &mut TestAppContext) {
    r4_large_paste(cx, "model");
}
#[gpui_kit::test]
fn p115c_r4_002_large_paste_is_refused_url(cx: &mut TestAppContext) {
    r4_large_paste(cx, "url");
}
#[gpui_kit::test]
fn p115c_r4_002_large_paste_is_refused_prompt(cx: &mut TestAppContext) {
    r4_large_paste(cx, "edit");
}

#[gpui_kit::test]
fn p115c_r4_002_rejected_url_edit_recovers_to_the_runtime_text(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    mount_dj_settings(&v, cx);
    // Bound-sized URL edits fill the 1 MiB command budget while nothing forwards them.
    let mut admitted = vec![];
    let mut previous = URL.len();
    for letter in ["a", "b", "c", "d"] {
        let text = letter.repeat(dj_prompt_model::URL_MAX);
        cx.update(|w, cx| {
            let input = v.read(cx).dj.inputs["url"].clone();
            input.focus_handle(cx).focus(w, cx);
            input.update(cx, |s, cx| {
                s.replace_text_in_range(Some(0..previous), &text, w, cx)
            });
        });
        previous = text.len();
        if cx.update(|_, cx| v.read(cx).status.is_empty()) {
            admitted.push(text);
        }
    }
    assert_eq!(admitted.len(), 3, "the fourth edit exceeds the budget");
    cx.update(|_, cx| {
        assert_eq!(
            v.read(cx).status,
            "Command backlog full; action was not accepted. Wait and retry."
        )
    });
    redraw(cx);
    assert_eq!(
        field(&v, cx, "url"),
        "d".repeat(dj_prompt_model::URL_MAX),
        "the field is the user's until the admitted edits are applied"
    );
    while let Some(UiCommand::DjPrompt(c)) = pop(&commands) {
        ack(&v, cx, &c);
    }
    for _ in 0..3 {
        redraw(cx);
    }
    assert_eq!(
        field(&v, cx, "url"),
        admitted[2],
        "a rejected edit recovers to the text the runtime holds"
    );
}

#[gpui_kit::test]
fn p115c_r4_002_rejected_prompt_edit_still_takes_a_real_signedout_clear(cx: &mut TestAppContext) {
    use ytm_app_runtime::vm::model::tests::prompt_expiry_trace;
    let (v, cx, commands, rt) = setup(cx);
    let (initial, page, ..) = rt.block_on(prompt_expiry_trace(vec![]));
    mount_prompt(&v, cx, "");
    cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::Page(page.clone()), cx)));
    echo(&v, cx, |p| *p = initial);
    let a = edit(&v, cx, &commands, "edit", 0..0, "a");
    let (_, again, edits, expiry) = rt.block_on(prompt_expiry_trace(vec![a]));
    assert_eq!(again.visit, page.visit);
    deliver(&v, cx, edits);
    assert_eq!(field(&v, cx, "edit"), "a");
    // A deliberately full queue rejects the next edit.
    let filler = UiCommand::Next;
    let mut queued = 0;
    while commands.send(filler.clone()).is_ok() {
        queued += 1;
    }
    cx.update(|w, cx| {
        let input = v.read(cx).dj.inputs["edit"].clone();
        input.focus_handle(cx).focus(w, cx);
        input.update(cx, |s, cx| s.replace_text_in_range(Some(1..1), "b", w, cx));
    });
    redraw(cx);
    assert_eq!(field(&v, cx, "edit"), "a", "the rejected edit recovers");
    for _ in 0..queued {
        assert_eq!(pop(&commands), Some(filler.clone()));
    }
    assert_eq!(pop(&commands), None, "the rejected edit was never queued");
    assert!(
        expiry
            .iter()
            .any(|u| matches!(u, UiUpdate::DjPrompt(p) if p.text.is_empty()))
    );
    deliver(&v, cx, expiry);
    for _ in 0..3 {
        redraw(cx);
    }
    assert_eq!(
        field(&v, cx, "edit"),
        "",
        "the real SignedOut clear applies"
    );
}

#[gpui_kit::test]
fn p115c_r4_hand_edited_over_bound_value_shows_its_bounded_prefix(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    mount_dj_settings(&v, cx);
    echo(&v, cx, |p| p.model = "x".repeat(250));
    let shown = "x".repeat(dj_prompt_model::MODEL_MAX);
    assert_eq!(field(&v, cx, "model"), shown);
    let c = edit(&v, cx, &commands, "model", 0..1, "y");
    assert_eq!(c.text, format!("y{}", &shown[1..]));
    ack(&v, cx, &c);
    redraw(cx);
    assert_eq!(
        press(&v, cx, &commands, "model", "ctrl-z"),
        shown,
        "renders keep the history"
    );
}

#[gpui_kit::test]
fn p115c_r4_undo_in_search_is_its_own(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    mount_dj_settings(&v, cx);
    let c = edit(&v, cx, &commands, "model", 0..7, &"x".repeat(200));
    ack(&v, cx, &c);
    let search = cx.update(|w, cx| {
        let search = v.read(cx).search.clone();
        search.update(cx, |i, cx| {
            i.set_value("query", w, cx);
            i.replace_text_in_range(Some(5..5), "!", w, cx);
        });
        search.focus_handle(cx).focus(w, cx);
        search
    });
    full_key(cx, "ctrl-z");
    cx.update(|_, cx| assert_eq!(search.read(cx).value().as_ref(), "query"));
    assert_eq!(field(&v, cx, "model"), "x".repeat(200));
    while pop(&commands).is_some() {}
    cx.update(|w, cx| v.read(cx).dj.inputs["model"].focus_handle(cx).focus(w, cx));
    assert_eq!(press(&v, cx, &commands, "model", "ctrl-z"), "fixture");
}

#[gpui_kit::test]
fn p115c_r4_interleaved_inputs_remount_and_account_switch(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    mount_dj_settings(&v, cx);
    let a = edit(&v, cx, &commands, "model", 0..7, "first");
    let b = edit(
        &v,
        cx,
        &commands,
        "url",
        0..URL.len(),
        "http://127.0.0.1/second",
    );
    let c = edit(&v, cx, &commands, "model", 0..5, "third");
    assert!(a.revision < b.revision && b.revision < c.revision);
    ack(&v, cx, &a);
    ack(&v, cx, &b);
    assert_eq!(field(&v, cx, "model"), "third");
    ack(&v, cx, &c);
    let detached = cx.update(|_, cx| v.read(cx).dj.inputs["model"].clone());
    cx.update(|_, cx| v.update(cx, |s, cx| s.account_changed(1, cx)));
    mount_dj_settings(&v, cx);
    cx.update(|w, cx| {
        detached.update(cx, |i, cx| {
            i.replace_text_in_range(Some(0..5), "detached", w, cx)
        })
    });
    assert_eq!(pop(&commands), None, "a retired input sends nothing");
    let d = edit(&v, cx, &commands, "model", 0..7, "new account");
    assert!(d.revision > c.revision);
    ack(&v, cx, &d);
    assert_eq!(field(&v, cx, "model"), "new account");
}
