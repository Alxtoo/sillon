//! P11.5e: the nested AND/OR Smart Playlist tree editor (first slice of the nested-rules work).
use super::*;
use crate::view::{
    regressions::{full_key, setup},
    search_actions::tests::page,
};
use core::prelude::v1::test;
use gpui_kit::base::test_support::find;
use gpui_kit::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput};
use ytm_app_runtime::vm::{
    model::PageKind,
    smart_editor::Editor,
    smart_tree::{Command as TreeCommand, Op, Place, RowKind},
};
use ytm_core::smart::{
    AlbumOp, ArtistOp, Condition, Group, Mode, Node, PlaysOp, SmartPlaylist, TitleOp,
};

fn pop(commands: &Commands) -> Option<UiCommand> {
    loop {
        let command = commands.pop();
        if !matches!(command, Some(UiCommand::NearEnd(_))) {
            return command;
        }
    }
}
fn artist(text: &str) -> Node {
    Node::Condition(Condition::Artist {
        op: ArtistOp::Is,
        text: text.into(),
    })
}
fn group(mode: Mode, items: Vec<Node>) -> Node {
    Node::Group(Group { mode, items })
}
fn root(node: Node) -> Group {
    match node {
        Node::Group(g) => g,
        Node::Condition(_) => unreachable!(),
    }
}
/// Depth 3: 1 [2 liked, 3 Any [4 Daft Punk, 5 All [6 title Live, 7 album "Remove"]], 8 "Cancel"].
fn nested() -> Group {
    root(group(
        Mode::All,
        vec![
            Node::Condition(Condition::Liked { value: true }),
            group(
                Mode::Any,
                vec![
                    artist("Daft Punk"),
                    group(
                        Mode::All,
                        vec![
                            Node::Condition(Condition::Title {
                                op: TitleOp::Contains,
                                text: "Live".into(),
                            }),
                            Node::Condition(Condition::Album {
                                op: AlbumOp::Is,
                                text: "Remove".into(),
                            }),
                        ],
                    ),
                ],
            ),
            artist("Cancel"),
        ],
    ))
}
/// The editor instance its tree commands must name.
fn instance_of(e: &Editor) -> u64 {
    e.tree.as_ref().map_or(0, |t| t.instance)
}
/// What the runtime publishes for these rules: the GPUI editor with its tree.
fn editor(group: Group) -> Editor {
    let rules = SmartPlaylist {
        root: group,
        ..Default::default()
    };
    let mut e = Editor::new(
        &rules,
        vec![
            ("PLone".into(), "Cancel".into()),
            ("PLtwo".into(), "Remove".into()),
        ],
    );
    e.enable_tree(&rules.root);
    validate(&mut e);
    e
}
fn validate(e: &mut Editor) {
    match e.rules() {
        Ok(_) => {
            e.error.clear();
            e.can_save = true;
        }
        Err(error) => {
            e.error = error;
            e.can_save = false;
        }
    }
}
fn redraw(cx: &mut VisualTestContext) {
    cx.simulate_resize(size(px(1281.), px(1600.)));
    cx.simulate_resize(size(px(1280.), px(1600.)));
}
fn mount(v: &Entity<View>, cx: &mut VisualTestContext, e: &Editor) {
    cx.simulate_resize(size(px(1280.), px(1600.)));
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            let mut p = page(1, 7, &[]);
            p.kind = PageKind::SmartEditor;
            s.apply(UiUpdate::Page(p), cx);
            s.apply(UiUpdate::SmartEditor(e.clone()), cx);
        })
    });
    redraw(cx);
}
/// The runtime's reply: every queued tree command applied to `e`, then published.
fn reply(
    v: &Entity<View>,
    cx: &mut VisualTestContext,
    commands: &Commands,
    e: &mut Editor,
) -> Vec<Op> {
    let mut ops = vec![];
    while let Some(command) = pop(commands) {
        let UiCommand::SmartTree(command, 7) = command else {
            panic!("unexpected {command:?}");
        };
        ops.push(command.op.clone());
        e.tree_command(command);
    }
    validate(e);
    cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::SmartEditor(e.clone()), cx)));
    redraw(cx);
    ops
}
fn el(id: (&'static str, u64)) -> ElementId {
    (id.0, id.1 as usize).into()
}
fn click(cx: &mut VisualTestContext, id: (&'static str, u64)) {
    let id = el(id);
    let bounds = cx.update(|w, _| {
        find(w, &[], &id)
            .unwrap_or_else(|| panic!("missing {id:?}"))
            .bounds()
    });
    cx.simulate_click(bounds.center(), Modifiers::default());
}
fn choose(cx: &mut VisualTestContext, opener: (&'static str, u64), index: usize) {
    click(cx, opener);
    let id: ElementId = ("popup-choice", index).into();
    let bounds = cx.update(|w, _| find(w, &[], &id).expect("popup open").bounds());
    cx.simulate_click(bounds.center(), Modifiers::default());
}
fn label(cx: &mut VisualTestContext, id: (&'static str, u64)) -> String {
    let id = el(id);
    cx.update(|w, _| {
        find(w, &[], &id)
            .unwrap_or_else(|| panic!("missing {id:?}"))
            .label()
            .unwrap_or_default()
            .to_owned()
    })
}
fn disabled(cx: &mut VisualTestContext, id: (&'static str, u64)) -> bool {
    let id = el(id);
    cx.update(|w, _| find(w, &[], &id).unwrap().disabled() == Some(true))
}
fn exists(cx: &mut VisualTestContext, id: (&'static str, u64)) -> bool {
    let id = el(id);
    cx.update(|w, _| find(w, &[], &id).is_some())
}
fn left(cx: &mut VisualTestContext, id: (&'static str, u64)) -> Pixels {
    let id = el(id);
    cx.update(|w, _| find(w, &[], &id).unwrap().bounds().left())
}
fn focused(v: &Entity<View>, cx: &mut VisualTestContext, node: u64, action: &str) -> bool {
    cx.update(|w, cx| {
        let s = v.read(cx);
        s.root_focus.contains_focused(w, cx)
            && s.smart
                .focus
                .iter()
                .any(|((n, a), h)| *n == node && *a == action && h.is_focused(w))
    })
}
fn rules(e: &Editor) -> Group {
    e.tree.as_ref().unwrap().group().unwrap()
}
fn stale_click(w: &mut Window, cx: &mut App, position: Point<Pixels>) {
    w.dispatch_event(
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers: Default::default(),
            click_count: 1,
            first_mouse: false,
        }),
        cx,
    );
    w.dispatch_event(
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers: Default::default(),
            click_count: 1,
        }),
        cx,
    );
}

#[gpui_kit::test]
fn p115e_nested_tree_shows_hierarchy_labels_and_no_read_only_notice(cx: &mut TestAppContext) {
    let (v, cx, _commands, _rt) = setup(cx);
    mount(&v, cx, &editor(nested()));
    cx.update(|w, _| {
        assert!(find(w, &[], &"smart-nested".into()).is_none());
        assert!(find(w, &[], &"nested-deferred".into()).is_none());
    });
    assert_eq!(
        label(cx, ("smart-mode", 1)),
        "Match mode, Group 1 (top level), All of, 3 items: All of"
    );
    assert_eq!(
        label(cx, ("smart-mode", 3)),
        "Match mode, Group 2, Any of, 2 items, item 2 of 3 in group 1: Any of"
    );
    assert_eq!(
        label(cx, ("smart-field", 4)),
        "Field, Condition 1 of 2 in group 2: Artist is Daft Punk: Artist"
    );
    assert_eq!(
        label(cx, ("smart-op", 6)),
        "Operator, Condition 1 of 2 in group 3: Title contains Live: contains"
    );
    assert_eq!(
        label(cx, ("smart-remove", 7)),
        "Remove Condition 2 of 2 in group 3: Album is Remove"
    );
    assert_eq!(
        label(cx, ("smart-remove", 3)),
        "Remove Group 2, Any of, 2 items, item 2 of 3 in group 1 and everything in it"
    );
    assert_eq!(
        label(cx, ("smart-move", 2)),
        "Move Condition 1 of 3 in group 1: Liked is yes"
    );
    // The top-level group can't be moved or removed.
    assert!(!exists(cx, ("smart-remove", 1)) && !exists(cx, ("smart-move", 1)));
    // Group 3 is three levels deep: no further group, with the reason spoken and shown.
    assert!(disabled(cx, ("smart-add-group", 5)));
    assert_eq!(
        label(cx, ("smart-add-group", 5)),
        "Add group to group 3 — unavailable: Groups can nest at most 3 levels deep"
    );
    assert!(exists(cx, ("smart-add-reason", 5)));
    assert!(!disabled(cx, ("smart-add-condition", 5)));
    assert!(!disabled(cx, ("smart-add-group", 3)));
    // Indentation follows depth.
    let (one, two, three) = (
        left(cx, ("smart-field", 2)),
        left(cx, ("smart-field", 4)),
        left(cx, ("smart-field", 6)),
    );
    assert!(one < two && two < three, "{one:?} {two:?} {three:?}");
}

#[gpui_kit::test]
fn p115e_every_control_sends_its_node_qualified_operation(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    let mut e = editor(nested());
    mount(&v, cx, &e);
    cx.update(|_, cx| {
        v.update(cx, |s, _| {
            s.history_back.push(Default::default());
            s.history_forward.push(Default::default());
        })
    });
    click(cx, ("smart-add-group", 3));
    assert_eq!(
        reply(&v, cx, &commands, &mut e),
        [Op::AddGroup { group: 3 }]
    );
    // The new group is 9 with condition 10; it starts as All of inside an Any of group.
    choose(cx, ("smart-mode", 9), 1);
    choose(cx, ("smart-field", 10), 7);
    assert_eq!(
        reply(&v, cx, &commands, &mut e),
        [
            Op::Mode {
                group: 9,
                mode: Mode::Any
            },
            Op::Field { node: 10, field: 7 }
        ]
    );
    choose(cx, ("smart-op", 10), 2);
    choose(cx, ("smart-value", 2), 1);
    click(cx, ("smart-add-condition", 1));
    assert_eq!(
        reply(&v, cx, &commands, &mut e),
        [
            Op::Operator {
                node: 10,
                field: 7,
                op: 2
            },
            Op::Value {
                node: 2,
                field: 0,
                value: "no".into()
            },
            Op::AddCondition { group: 1 },
        ]
    );
    cx.update(|w, cx| {
        let input = v.read(cx).smart.inputs[&("value", 10, 7)].clone();
        input.focus_handle(cx).focus(w, cx);
        input.update(cx, |i, cx| i.replace_text_in_range(Some(0..1), "12", w, cx));
    });
    assert_eq!(
        reply(&v, cx, &commands, &mut e),
        [Op::Value {
            node: 10,
            field: 7,
            value: "12".into()
        }]
    );
    // Move "Cancel" (8) into group 2 from below, then remove Daft Punk (4).
    choose(cx, ("smart-move", 8), 2);
    click(cx, ("smart-remove", 4));
    assert_eq!(
        reply(&v, cx, &commands, &mut e),
        [
            Op::Move {
                node: 8,
                from: Place {
                    parent: 1,
                    index: 2
                },
                to: Place {
                    parent: 3,
                    index: 3
                }
            },
            Op::Remove { node: 4 }
        ]
    );
    let expected = root(group(
        Mode::All,
        vec![
            Node::Condition(Condition::Liked { value: false }),
            group(
                Mode::Any,
                vec![
                    group(
                        Mode::All,
                        vec![
                            Node::Condition(Condition::Title {
                                op: TitleOp::Contains,
                                text: "Live".into(),
                            }),
                            Node::Condition(Condition::Album {
                                op: AlbumOp::Is,
                                text: "Remove".into(),
                            }),
                        ],
                    ),
                    group(
                        Mode::Any,
                        vec![Node::Condition(Condition::Plays {
                            op: PlaysOp::Exactly,
                            n: 12,
                        })],
                    ),
                    artist("Cancel"),
                ],
            ),
            Node::Condition(Condition::Liked { value: true }),
        ],
    ));
    assert_eq!(rules(&e), expected);
    // Same destination: Back/Forward bookmarks untouched.
    cx.update(|_, cx| {
        let s = v.read(cx);
        assert_eq!((s.history_back.len(), s.history_forward.len()), (1, 1));
        assert!(s.history_move.is_none());
    });
}

#[gpui_kit::test]
fn p115e_clicks_through_one_frame_act_on_the_nodes_it_displayed(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    let flat = root(group(
        Mode::All,
        vec![artist("A"), artist("B"), artist("C")],
    ));
    // Remove A, then the old frame's second Remove: it names B, not "the second condition".
    let mut e = editor(flat.clone());
    mount(&v, cx, &e);
    cx.update(|w, cx| {
        let a = find(w, &[], &el(("smart-remove", 2)))
            .unwrap()
            .bounds()
            .center();
        let b = find(w, &[], &el(("smart-remove", 3)))
            .unwrap()
            .bounds()
            .center();
        stale_click(w, cx, a);
        stale_click(w, cx, b);
    });
    assert_eq!(
        reply(&v, cx, &commands, &mut e),
        [Op::Remove { node: 2 }, Op::Remove { node: 3 }]
    );
    assert_eq!(rules(&e), root(group(Mode::All, vec![artist("C")])));
    // The runtime moved A down before the frame was redrawn: A's old Remove still names A.
    let mut e = editor(flat.clone());
    mount(&v, cx, &e);
    let down = e.tree.as_ref().unwrap().rows[1].moves[0].1.clone();
    cx.update(|w, cx| {
        let a = find(w, &[], &el(("smart-remove", 2)))
            .unwrap()
            .bounds()
            .center();
        let mut moved = e.clone();
        moved.tree_command(TreeCommand {
            instance: instance_of(&moved),
            op: down,
            seq: 1,
        });
        v.update(cx, |s, cx| s.apply(UiUpdate::SmartEditor(moved), cx));
        stale_click(w, cx, a);
    });
    let Some(UiCommand::SmartTree(remove, 7)) = pop(&commands) else {
        panic!("remove sent")
    };
    assert_eq!(remove.op, Op::Remove { node: 2 });
    e.tree_command(TreeCommand {
        instance: instance_of(&e),
        op: e.tree.as_ref().unwrap().rows[1].moves[0].1.clone(),
        seq: 1,
    });
    e.tree_command(remove);
    assert_eq!(
        rules(&e),
        root(group(Mode::All, vec![artist("B"), artist("C")]))
    );
    // An old frame's move menu, opened after a structural change, does nothing.
    let mut e = editor(flat);
    mount(&v, cx, &e);
    cx.update(|w, cx| {
        let a = find(w, &[], &el(("smart-move", 2)))
            .unwrap()
            .bounds()
            .center();
        let mut changed = e.clone();
        changed.tree_command(TreeCommand {
            instance: instance_of(&changed),
            op: Op::Remove { node: 3 },
            seq: 2,
        });
        v.update(cx, |s, cx| s.apply(UiUpdate::SmartEditor(changed), cx));
        stale_click(w, cx, a);
    });
    cx.update(|_, cx| assert!(v.read(cx).popup.is_none()));
    assert_eq!(reply(&v, cx, &commands, &mut e), []);
}

#[gpui_kit::test]
fn p115e_focus_after_add_remove_and_move_lands_on_a_mounted_control(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    // 1 [2 A, 3 Any [4 B], 5 C]
    let mut e = editor(root(group(
        Mode::All,
        vec![
            artist("A"),
            group(Mode::Any, vec![artist("B")]),
            artist("C"),
        ],
    )));
    mount(&v, cx, &e);
    click(cx, ("smart-add-condition", 3));
    reply(&v, cx, &commands, &mut e);
    assert!(focused(&v, cx, 6, "field"), "the new condition");
    click(cx, ("smart-add-group", 1));
    reply(&v, cx, &commands, &mut e);
    assert!(focused(&v, cx, 7, "mode"), "the new group");
    click(cx, ("smart-remove", 7));
    reply(&v, cx, &commands, &mut e);
    assert!(focused(&v, cx, 5, "field"), "the previous sibling");
    click(cx, ("smart-remove", 6));
    reply(&v, cx, &commands, &mut e);
    assert!(
        focused(&v, cx, 4, "field"),
        "the previous sibling in the group"
    );
    choose(cx, ("smart-move", 5), 1);
    reply(&v, cx, &commands, &mut e);
    assert!(focused(&v, cx, 5, "move"), "the moved node");
    // Keyboard: Enter on the focused Remove of group 2 removes it with C and B in it.
    cx.update(|w, cx| {
        let handle = v.read(cx).smart.focus[&(3, "remove")].clone();
        handle.focus(w, cx);
    });
    full_key(cx, "enter");
    assert_eq!(reply(&v, cx, &commands, &mut e), [Op::Remove { node: 3 }]);
    assert!(
        focused(&v, cx, 2, "field"),
        "the neighbour of a removed group"
    );
    click(cx, ("smart-remove", 2));
    reply(&v, cx, &commands, &mut e);
    assert!(focused(&v, cx, 1, "mode"), "the empty group");
    assert_eq!(rules(&e), root(group(Mode::All, vec![])));
}

#[gpui_kit::test]
fn p115e_values_named_like_buttons_keep_their_own_targets(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    let mut e = editor(root(group(
        Mode::Any,
        vec![
            artist("Remove"),
            artist("Cancel"),
            Node::Condition(Condition::InPlaylist {
                playlist_id: "PLone".into(),
                negate: false,
            }),
        ],
    )));
    mount(&v, cx, &e);
    assert_eq!(
        label(cx, ("smart-value", 4)),
        "Value, Condition 3 of 3 in group 1: In playlist is in Cancel: Cancel"
    );
    cx.update(|w, cx| {
        let s = v.read(cx);
        assert_ne!(s.smart.focus[&(2, "remove")], s.smart.focus[&(3, "remove")]);
        s.smart.focus[&(3, "remove")].clone().focus(w, cx);
    });
    full_key(cx, "space");
    assert_eq!(reply(&v, cx, &commands, &mut e), [Op::Remove { node: 3 }]);
    assert_eq!(
        rules(&e),
        root(group(
            Mode::Any,
            vec![
                artist("Remove"),
                Node::Condition(Condition::InPlaylist {
                    playlist_id: "PLone".into(),
                    negate: false,
                }),
            ],
        ))
    );
    assert!(focused(&v, cx, 4, "field"));
    // The playlist choice names playlists by id, whatever they are called.
    choose(cx, ("smart-value", 4), 1);
    assert_eq!(
        reply(&v, cx, &commands, &mut e),
        [Op::Value {
            node: 4,
            field: 1,
            value: "PLtwo".into()
        }]
    );
}

#[gpui_kit::test]
fn p115e_value_input_follows_the_runtime_sequence_and_refuses_over_bound(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    let mut e = editor(root(group(Mode::All, vec![artist("A")])));
    mount(&v, cx, &e);
    let key = ("value", 2, 3);
    let field = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| v.read(cx).smart.inputs[&key].read(cx).value().to_string())
    };
    cx.update(|w, cx| {
        let input = v.read(cx).smart.inputs[&key].clone();
        input.focus_handle(cx).focus(w, cx);
        input.update(cx, |i, cx| i.replace_text_in_range(Some(1..1), "B", w, cx));
    });
    let Some(UiCommand::SmartTree(edit, 7)) = pop(&commands) else {
        panic!("edit sent")
    };
    // An older runtime echo (before the edit is applied) keeps the user's text.
    cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::SmartEditor(e.clone()), cx)));
    redraw(cx);
    assert_eq!(field(cx), "AB");
    // Applied: the runtime's text is authoritative again.
    e.tree_command(edit);
    validate(&mut e);
    cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::SmartEditor(e.clone()), cx)));
    redraw(cx);
    assert_eq!(field(cx), "AB");
    // Over the bound: refused whole, nothing sent.
    cx.update(|w, cx| {
        let input = v.read(cx).smart.inputs[&key].clone();
        input.update(cx, |i, cx| {
            i.replace_text_in_range(Some(0..2), &"x".repeat(201), w, cx)
        });
    });
    assert_eq!(pop(&commands), None);
    assert_eq!(field(cx), "AB");
    // A field change replaces the input: the old one's edits can't reach the new field.
    choose(cx, ("smart-field", 2), 7);
    reply(&v, cx, &commands, &mut e);
    cx.update(|_, cx| {
        let s = v.read(cx);
        assert!(!s.smart.inputs.contains_key(&key));
        assert_eq!(
            s.smart.inputs[&("value", 2, 7)].read(cx).value().as_ref(),
            "1"
        );
    });
}

#[gpui_kit::test]
fn p115e_limits_and_empty_groups_are_explained_at_their_node(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    let full = root(group(
        Mode::All,
        vec![
            group(Mode::Any, vec![artist("x"); 25]),
            group(Mode::Any, vec![artist("y"); 25]),
        ],
    ));
    mount(&v, cx, &editor(full));
    for (id, name) in [
        (("smart-add-condition", 1), "Add condition to group 1"),
        (("smart-add-group", 1), "Add group to group 1"),
        (("smart-add-condition", 2), "Add condition to group 2"),
    ] {
        assert!(disabled(cx, id));
        assert_eq!(
            label(cx, id),
            format!("{name} — unavailable: A smart playlist can have at most 50 conditions")
        );
    }
    click(cx, ("smart-add-condition", 1));
    assert_eq!(pop(&commands), None);
    // Nested empty groups say what they match and never block Save (core accepts both): an
    // empty Any of matches no songs, an empty All of every song (P115E-R1-001).
    let save = |cx: &mut VisualTestContext| {
        cx.update(|w, _| {
            let save = find(w, &[], &"smart-save".into()).unwrap();
            (
                save.disabled() == Some(true),
                save.label().unwrap_or_default().to_owned(),
            )
        })
    };
    let mut e = editor(root(group(
        Mode::All,
        vec![group(Mode::Any, vec![]), group(Mode::All, vec![])],
    )));
    mount(&v, cx, &e);
    for id in [2, 3] {
        assert!(exists(cx, ("smart-node-note", id)));
        assert!(!exists(cx, ("smart-node-error", id)));
    }
    assert!(e.error.is_empty() && e.can_save);
    assert_eq!(save(cx), (false, "Save smart playlist".into()));
    // Only the flat editor's top-level rule remains: an empty top-level Any of can't be saved,
    // and Save says why.
    let top = editor(root(group(Mode::Any, vec![])));
    mount(&v, cx, &top);
    assert!(exists(cx, ("smart-node-error", 1)));
    assert_eq!(
        top.error,
        "Group 1: An empty Any of group matches no songs. Add a condition."
    );
    assert_eq!(
        save(cx),
        (
            true,
            format!("Save smart playlist — unavailable: {}", top.error)
        )
    );
    mount(&v, cx, &e);
    click(cx, ("smart-add-condition", 2));
    reply(&v, cx, &commands, &mut e);
    assert!(!exists(cx, ("smart-node-note", 2)));
    assert_eq!(save(cx), (false, "Save smart playlist".into()));
    // An invalid value is reported at its node, and Save says why it is off.
    choose(cx, ("smart-field", 4), 7);
    reply(&v, cx, &commands, &mut e);
    cx.update(|w, cx| {
        let input = v.read(cx).smart.inputs[&("value", 4, 7)].clone();
        input.update(cx, |i, cx| i.replace_text_in_range(Some(0..1), "x", w, cx));
    });
    reply(&v, cx, &commands, &mut e);
    assert!(exists(cx, ("smart-node-error", 4)));
    assert!(e.error.starts_with("Condition 1 of 1 in group 2: "));
    assert_eq!(
        save(cx),
        (
            true,
            format!("Save smart playlist — unavailable: {}", e.error)
        )
    );
}

#[gpui_kit::test]
fn p115e_depth_three_rows_fit_a_narrow_window(cx: &mut TestAppContext) {
    let (v, cx, _commands, _rt) = setup(cx);
    mount(&v, cx, &editor(nested()));
    // 900 px at 100 %, and 900 physical px at 175 % (514 logical px).
    for width in [900., 514.] {
        cx.simulate_resize(size(px(width), px(1800.)));
        cx.update(|w, _| {
            let right = w.viewport_size().width;
            for id in [
                ("smart-remove", 7),
                ("smart-move", 7),
                ("smart-field", 7),
                ("smart-op", 7),
                ("smart-add-condition", 5),
                ("smart-add-group", 5),
            ] {
                let bounds = find(w, &[], &el(id))
                    .unwrap_or_else(|| panic!("{id:?} missing at {width}"))
                    .bounds();
                assert!(
                    bounds.right() <= right && bounds.left() >= px(0.),
                    "{id:?} at {width}: {bounds:?}"
                );
            }
        });
    }
}

#[gpui_kit::test]
fn p115e_runtime_tree_rows_are_mirrored_not_inferred(cx: &mut TestAppContext) {
    let (v, cx, _commands, _rt) = setup(cx);
    let e = editor(nested());
    mount(&v, cx, &e);
    let rows = e.tree.as_ref().unwrap().rows.clone();
    for row in &rows {
        let id = row.id;
        match &row.kind {
            RowKind::Group { .. } => assert!(exists(cx, ("smart-mode", id))),
            RowKind::Condition { .. } => {
                assert!(exists(cx, ("smart-field", id)));
                assert_eq!(
                    label(cx, ("smart-remove", id)),
                    format!("Remove {}", row.label)
                );
            }
            RowKind::Add { condition, group } => {
                assert_eq!(
                    disabled(cx, ("smart-add-condition", id)),
                    condition.is_some()
                );
                assert_eq!(disabled(cx, ("smart-add-group", id)), group.is_some());
            }
        }
    }
}

// Fix round 1 (audit P115E-R1-002/003).

fn shown(v: &Entity<View>, cx: &mut VisualTestContext, key: (&'static str, u64, usize)) -> String {
    cx.update(|_, cx| v.read(cx).smart.inputs[&key].read(cx).value().to_string())
}
fn type_into(
    v: &Entity<View>,
    cx: &mut VisualTestContext,
    key: (&'static str, u64, usize),
    text: &str,
) {
    cx.update(|w, cx| {
        let input = v.read(cx).smart.inputs[&key].clone();
        let n = input.read(cx).value().len();
        input.focus_handle(cx).focus(w, cx);
        input.update(cx, |i, cx| i.replace_text_in_range(Some(0..n), text, w, cx));
    });
}
fn stored() -> Editor {
    let mut e = editor(root(group(Mode::All, vec![artist("A")])));
    e.name = "Stored".into();
    e.limit = "30".into();
    validate(&mut e);
    e
}
const NAME: (&str, u64, usize) = ("name", 0, 0);
const LIMIT: (&str, u64, usize) = ("limit", 0, 0);
const VALUE: (&str, u64, usize) = ("value", 2, 3);

#[gpui_kit::test]
fn restored_original_input_keeps_admitted_text_until_its_vm_echo(cx: &mut TestAppContext) {
    use ytm_app_runtime::vm::model::smart_assist;
    let (v, cx, commands, _rt) = setup(cx);
    let mut original = stored();
    let publish = |cx: &mut VisualTestContext, e: &Editor| {
        cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::SmartEditor(e.clone()), cx)));
        redraw(cx);
    };
    mount(&v, cx, &original);
    type_into(&v, cx, NAME, "My edit");
    let Some(UiCommand::SmartTree(first, 7)) = pop(&commands) else {
        panic!("missing original edit");
    };
    let mut proposal = stored();
    proposal.assistant = Some(Box::new(smart_assist::View {
        open: true,
        reviewing: true,
        original_instance: Some(instance_of(&original)),
        ..Default::default()
    }));
    publish(cx, &proposal);
    type_into(&v, cx, NAME, "Retired proposal edit");
    let Some(UiCommand::SmartTree(retired, 7)) = pop(&commands) else {
        panic!("missing proposal edit");
    };
    assert!(!original.tree_command(retired));
    publish(cx, &original);
    assert_eq!(shown(&v, cx, NAME), "My edit");
    cx.update(|w, cx| {
        let input = v.read(cx).smart.inputs[&NAME].clone();
        let end = input.read(cx).value().len();
        input.update(cx, |i, cx| {
            i.replace_text_in_range(Some(end..end), "!", w, cx)
        });
    });
    let Some(UiCommand::SmartTree(next, 7)) = pop(&commands) else {
        panic!("missing next original edit");
    };
    assert!(next.seq > first.seq && next.instance == first.instance);
    assert!(original.tree_command(first));
    publish(cx, &original);
    assert_eq!(shown(&v, cx, NAME), "My edit!");
    assert!(original.tree_command(next));
    publish(cx, &original);
    assert_eq!(shown(&v, cx, NAME), original.name);
    assert_eq!(pop(&commands), None);
}

#[gpui_kit::test]
fn p115e_r1_003_a_replaced_editor_reinitializes_name_limit_and_values(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    let first = stored();
    let mut draft = first.clone();
    mount(&v, cx, &draft);
    type_into(&v, cx, NAME, "Draft name");
    type_into(&v, cx, LIMIT, "17");
    // An ordinary update of the same editor (a preview) keeps the edits not yet applied.
    let mut preview = draft.clone();
    preview.preview = "3 songs match".into();
    cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::SmartEditor(preview), cx)));
    redraw(cx);
    assert_eq!(
        (shown(&v, cx, NAME), shown(&v, cx, LIMIT)),
        ("Draft name".into(), "17".into())
    );
    reply(&v, cx, &commands, &mut draft);
    assert_eq!(
        (draft.name.as_str(), draft.limit.as_str()),
        ("Draft name", "17")
    );
    // Retry in the same visit (the auditor's schedule): a loading editor, the page, then the
    // stored definition again, whose sequences restart at zero.
    let mut loading = Editor::new(&SmartPlaylist::default(), vec![]);
    loading.name.clear();
    loading.preview = "Loading…".into();
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            s.apply(UiUpdate::SmartEditor(loading), cx);
            let mut p = page(1, 8, &[]);
            p.kind = PageKind::SmartEditor;
            s.apply(UiUpdate::Page(p), cx);
        })
    });
    redraw(cx);
    let reloaded = stored();
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            s.apply(UiUpdate::SmartEditor(reloaded.clone()), cx)
        })
    });
    redraw(cx);
    assert_eq!(
        (
            shown(&v, cx, NAME),
            shown(&v, cx, LIMIT),
            shown(&v, cx, VALUE)
        ),
        ("Stored".into(), "30".into(), "A".into()),
        "a replaced editor's inputs show its own text"
    );
    // A coalesced replacement (no loading editor in between), with edits still in flight in
    // Name, Limit and a value: the new instance's text wins and the old edits are retired.
    type_into(&v, cx, NAME, "Draft again");
    type_into(&v, cx, LIMIT, "5");
    type_into(&v, cx, VALUE, "typed");
    let old = [pop(&commands), pop(&commands), pop(&commands)];
    let replacement = stored();
    let fresh = instance_of(&replacement);
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            let mut p = page(1, 9, &[]);
            p.kind = PageKind::SmartEditor;
            s.apply(UiUpdate::Page(p), cx);
            s.apply(UiUpdate::SmartEditor(replacement.clone()), cx);
        })
    });
    redraw(cx);
    assert_eq!(
        (
            shown(&v, cx, NAME),
            shown(&v, cx, LIMIT),
            shown(&v, cx, VALUE)
        ),
        ("Stored".into(), "30".into(), "A".into())
    );
    // The in-flight edits named the old instance, so the new editor ignores them.
    let mut runtime = replacement.clone();
    for command in old {
        let Some(UiCommand::SmartTree(command, _)) = command else {
            panic!("edit sent")
        };
        assert_eq!(command.instance, instance_of(&reloaded));
        runtime.tree_command(command);
    }
    assert_eq!(runtime, replacement);
    // Inputs of the new instance send for it, and Save stores what is shown.
    type_into(&v, cx, NAME, "Shown");
    let Some(UiCommand::SmartTree(command, 9)) = pop(&commands) else {
        panic!("name sent")
    };
    assert_eq!(command.instance, fresh);
    runtime.tree_command(command);
    assert_eq!(runtime.rules().unwrap().name, shown(&v, cx, NAME));
}

#[gpui_kit::test]
fn p115e_r1_003_old_frame_clicks_after_replacement_name_the_old_instance(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    let flat = root(group(Mode::All, vec![artist("A"), artist("B")]));
    let old = editor(flat.clone());
    mount(&v, cx, &old);
    // An open Move menu of the old instance is closed by the replacement.
    click(cx, ("smart-move", 2));
    cx.update(|_, cx| assert!(v.read(cx).popup.is_some()));
    let new = editor(flat.clone());
    cx.update(|_, cx| v.update(cx, |s, cx| s.apply(UiUpdate::SmartEditor(new.clone()), cx)));
    cx.update(|_, cx| assert!(v.read(cx).popup.is_none()));
    redraw(cx);
    // The old frame's Remove of node 2, delivered after a replacement but before the redraw.
    let newer = editor(flat.clone());
    cx.update(|w, cx| {
        let remove = find(w, &[], &el(("smart-remove", 2)))
            .unwrap()
            .bounds()
            .center();
        v.update(cx, |s, cx| {
            s.apply(UiUpdate::SmartEditor(newer.clone()), cx)
        });
        stale_click(w, cx, remove);
    });
    let Some(UiCommand::SmartTree(remove, 7)) = pop(&commands) else {
        panic!("remove sent")
    };
    assert_eq!(remove.op, Op::Remove { node: 2 });
    assert_eq!(remove.instance, instance_of(&new));
    let mut runtime = newer.clone();
    runtime.tree_command(remove);
    assert_eq!(
        rules(&runtime),
        flat,
        "node 2 of the newer instance is untouched"
    );
    // After the redraw, the same control names the newer instance.
    redraw(cx);
    click(cx, ("smart-remove", 2));
    let Some(UiCommand::SmartTree(remove, 7)) = pop(&commands) else {
        panic!("remove sent")
    };
    assert_eq!(remove.instance, instance_of(&newer));
}

#[gpui_kit::test]
fn p115e_r1_002_after_an_account_change_the_next_editor_is_a_full_tree(cx: &mut TestAppContext) {
    let (v, cx, commands, _rt) = setup(cx);
    mount(&v, cx, &stored());
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            s.account_changed(2, cx);
            s.playback_ready(2);
        })
    });
    redraw(cx);
    // The runtime's next editor (the tree capability survived the account reset).
    let mut e = editor(nested());
    cx.update(|_, cx| {
        v.update(cx, |s, cx| {
            let mut p = page(2, 10, &[]);
            p.kind = PageKind::SmartEditor;
            s.apply(UiUpdate::Page(p), cx);
            s.apply(UiUpdate::SmartEditor(e.clone()), cx);
        })
    });
    redraw(cx);
    // The nested rules are mounted and editable.
    assert!(exists(cx, ("smart-mode", 3)) && !disabled(cx, ("smart-remove", 3)));
    assert!(!disabled(cx, ("smart-add-group", 1)));
    type_into(&v, cx, NAME, "After sign-in");
    type_into(&v, cx, LIMIT, "12");
    let mut sent = vec![];
    while let Some(UiCommand::SmartTree(command, 10)) = pop(&commands) {
        assert_eq!(command.instance, instance_of(&e));
        sent.push(command.op.clone());
        e.tree_command(command);
    }
    assert_eq!(
        sent,
        [Op::Name("After sign-in".into()), Op::Limit("12".into())]
    );
    assert_eq!((e.name.as_str(), e.limit.as_str()), ("After sign-in", "12"));
}
