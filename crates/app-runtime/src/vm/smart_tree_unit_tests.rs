use super::*;
use std::collections::HashMap;
use ytm_core::{
    history::library::{IndexedTrack, Metadata},
    models::ArtistRef,
    smart::*,
};

const PLAYLISTS: &[(&str, &str)] = &[("PLroad", "Road trip"), ("PLgym", "Cancel")];
fn playlists() -> Vec<(String, String)> {
    PLAYLISTS
        .iter()
        .map(|(a, b)| ((*a).into(), (*b).into()))
        .collect()
}
fn c(condition: Condition) -> Node {
    Node::Condition(condition)
}
fn g(mode: Mode, items: Vec<Node>) -> Node {
    Node::Group(Group { mode, items })
}
fn root(node: Node) -> Group {
    match node {
        Node::Group(g) => g,
        Node::Condition(_) => unreachable!(),
    }
}
fn artist(text: &str) -> Node {
    c(Condition::Artist {
        op: ArtistOp::Is,
        text: text.into(),
    })
}
/// Every condition variant and operator, nested three levels deep.
fn every_variant() -> Group {
    root(g(
        Mode::All,
        vec![
            c(Condition::Liked { value: true }),
            c(Condition::Liked { value: false }),
            c(Condition::InPlaylist {
                playlist_id: "PLroad".into(),
                negate: false,
            }),
            g(
                Mode::Any,
                vec![
                    c(Condition::InPlaylist {
                        playlist_id: "PLgym".into(),
                        negate: true,
                    }),
                    c(Condition::InLibrarySongs { value: true }),
                    c(Condition::InLibrarySongs { value: false }),
                    c(Condition::Artist {
                        op: ArtistOp::Is,
                        text: "Daft Punk".into(),
                    }),
                    c(Condition::Artist {
                        op: ArtistOp::IsNot,
                        text: "Cancel".into(),
                    }),
                    c(Condition::Artist {
                        op: ArtistOp::Contains,
                        text: "Remove".into(),
                    }),
                    g(
                        Mode::All,
                        vec![
                            c(Condition::Title {
                                op: TitleOp::Contains,
                                text: "Live".into(),
                            }),
                            c(Condition::Title {
                                op: TitleOp::NotContains,
                                text: "Remix".into(),
                            }),
                            c(Condition::Album {
                                op: AlbumOp::Is,
                                text: "Discovery".into(),
                            }),
                            c(Condition::Album {
                                op: AlbumOp::Contains,
                                text: "Hits".into(),
                            }),
                        ],
                    ),
                ],
            ),
            c(Condition::Duration {
                op: DurationOp::ShorterThan,
                seconds: 300,
            }),
            c(Condition::Duration {
                op: DurationOp::LongerThan,
                seconds: 86400,
            }),
            c(Condition::Plays {
                op: PlaysOp::AtLeast,
                n: 3,
            }),
            c(Condition::Plays {
                op: PlaysOp::AtMost,
                n: 0,
            }),
            c(Condition::Plays {
                op: PlaysOp::Exactly,
                n: 100_000,
            }),
            c(Condition::Skips {
                op: SkipsOp::AtLeast,
                n: 1,
            }),
            c(Condition::Skips {
                op: SkipsOp::AtMost,
                n: 2,
            }),
            c(Condition::LastPlayed {
                op: LastPlayedOp::WithinDays(30),
            }),
            c(Condition::LastPlayed {
                op: LastPlayedOp::NotWithinDays(3650),
            }),
            c(Condition::LastPlayed {
                op: LastPlayedOp::Never,
            }),
            g(Mode::All, vec![]),
        ],
    ))
}
fn tree(group: &Group) -> Tree {
    Tree::new(group, &playlists())
}
/// The editor instance its tree commands must name.
fn instance_of(e: &Editor) -> u64 {
    e.tree.as_ref().map_or(0, |t| t.instance)
}
fn apply(t: &mut Tree, op: Op) {
    t.apply(op, 1, &playlists());
}
fn row<'a>(t: &'a Tree, label: &str) -> &'a Row {
    t.rows
        .iter()
        .find(|r| r.label.starts_with(label))
        .unwrap_or_else(|| panic!("no row {label}: {:#?}", labels(t)))
}
fn labels(t: &Tree) -> Vec<String> {
    t.rows.iter().map(|r| r.label.clone()).collect()
}
fn conditions(t: &Tree) -> Vec<&Row> {
    t.rows
        .iter()
        .filter(|r| matches!(r.kind, RowKind::Condition { .. }))
        .collect()
}
fn form(t: &Tree, id: u64) -> ConditionForm {
    t.rows
        .iter()
        .find_map(|r| match &r.kind {
            RowKind::Condition { form, .. } if r.id == id => Some(form.clone()),
            _ => None,
        })
        .unwrap()
}

#[test]
fn untouched_flat_and_nested_trees_round_trip_exactly() {
    let flat = root(g(
        Mode::Any,
        vec![
            artist("A"),
            artist("B"),
            c(Condition::Liked { value: true }),
        ],
    ));
    for group in [flat, every_variant(), SmartPlaylist::default().root] {
        let t = tree(&group);
        assert_eq!(t.group().unwrap(), group);
        assert_eq!(t.error, None, "{:#?}", t.rows);
        // Pre-order ids from 1, each node once.
        let mut ids: Vec<u64> = t
            .rows
            .iter()
            .filter(|r| !matches!(r.kind, RowKind::Add { .. }))
            .map(|r| r.id)
            .collect();
        let n = ids.len() as u64;
        ids.sort();
        assert_eq!(ids, (1..=n).collect::<Vec<_>>());
    }
}

#[test]
fn editor_untouched_and_metadata_edits_keep_the_stored_tree() {
    let rules = SmartPlaylist {
        name: "Nested".into(),
        root: every_variant(),
        sort: Sort::LeastPlayed,
        limit: Some(50),
        ..Default::default()
    };
    let mut e = Editor::new(&rules, playlists());
    e.enable_tree(&rules.root);
    assert_eq!(e.rules().unwrap(), rules.normalized().unwrap());
    e.edit("name", 0, "Renamed".into());
    e.edit("sort", 0, "0".into());
    e.tree_command(Command {
        instance: instance_of(&e),
        op: Op::Limit("20".into()),
        seq: 4,
    });
    // Slint's positional structural edits never reach a tree.
    for field in [
        "mode", "add", "remove", "field", "operator", "value", "playlist",
    ] {
        e.edit(field, 0, "1".into());
    }
    let saved = e.rules().unwrap();
    assert_eq!(saved.root, rules.root);
    assert_eq!(
        (saved.name.as_str(), saved.sort, saved.limit),
        ("Renamed", Sort::Random, Some(20))
    );
    assert_eq!(e.tree.as_ref().unwrap().limit_seq, 4);
    // Saved and reopened, it is still the same tree.
    let mut again = Editor::new(&saved, playlists());
    again.enable_tree(&saved.root);
    assert_eq!(again.rules().unwrap(), saved);
}

#[test]
fn editor_without_tree_is_the_flat_editor() {
    let rules = SmartPlaylist {
        root: every_variant(),
        ..Default::default()
    };
    let mut e = Editor::new(&rules, playlists());
    assert!(e.tree.is_none());
    e.tree_command(Command {
        instance: instance_of(&e),
        op: Op::Name("Ignored".into()),
        seq: 1,
    });
    assert_eq!(e.name, rules.name);
    assert!(e.nested.is_some());
    assert_eq!(e.rules().unwrap().root, rules.root);
}

#[test]
fn add_remove_and_mode_operations() {
    let mut t = tree(&SmartPlaylist::default().root);
    assert_eq!(
        row(&t, "Group 1").note,
        "No rules: every indexed song matches."
    );
    apply(&mut t, Op::AddCondition { group: 1 });
    apply(&mut t, Op::AddGroup { group: 1 });
    let group = row(&t, "Group 2").id;
    assert_eq!(
        row(&t, "Group 2").label,
        "Group 2, Any of, 1 item, item 2 of 2 in group 1"
    );
    assert_eq!(t.focus.unwrap().node, group);
    apply(&mut t, Op::AddCondition { group });
    apply(
        &mut t,
        Op::Mode {
            group,
            mode: Mode::All,
        },
    );
    apply(
        &mut t,
        Op::Mode {
            group: 1,
            mode: Mode::Any,
        },
    );
    let liked = c(Condition::Liked { value: true });
    assert_eq!(
        t.group().unwrap(),
        root(g(
            Mode::Any,
            vec![
                liked.clone(),
                g(Mode::All, vec![liked.clone(), liked.clone()])
            ]
        ))
    );
    // A group in an Any group is an All group.
    apply(&mut t, Op::AddGroup { group });
    assert!(matches!(
        row(&t, "Group 3").kind,
        RowKind::Group {
            mode: Mode::Any,
            ..
        }
    ));
    apply(&mut t, Op::Remove { node: group });
    assert_eq!(t.group().unwrap(), root(g(Mode::Any, vec![liked])));
    // The top-level group can't be removed.
    apply(&mut t, Op::Remove { node: 1 });
    assert_eq!(t.rows[0].id, 1);
    assert!(!t.rows[0].removable);
}

#[test]
fn field_operator_and_value_for_every_condition_variant() {
    let mut t = tree(&SmartPlaylist::default().root);
    apply(&mut t, Op::AddCondition { group: 1 });
    let id = conditions(&t)[0].id;
    let cases: Vec<(usize, usize, &str, Condition)> = vec![
        (0, 0, "yes", Condition::Liked { value: true }),
        (0, 0, "no", Condition::Liked { value: false }),
        (
            1,
            0,
            "PLroad",
            Condition::InPlaylist {
                playlist_id: "PLroad".into(),
                negate: false,
            },
        ),
        (
            1,
            1,
            "PLgym",
            Condition::InPlaylist {
                playlist_id: "PLgym".into(),
                negate: true,
            },
        ),
        (2, 0, "yes", Condition::InLibrarySongs { value: true }),
        (2, 0, "no", Condition::InLibrarySongs { value: false }),
        (
            3,
            0,
            "A",
            Condition::Artist {
                op: ArtistOp::Is,
                text: "A".into(),
            },
        ),
        (
            3,
            1,
            "A",
            Condition::Artist {
                op: ArtistOp::IsNot,
                text: "A".into(),
            },
        ),
        (
            3,
            2,
            "A",
            Condition::Artist {
                op: ArtistOp::Contains,
                text: "A".into(),
            },
        ),
        (
            4,
            0,
            "T",
            Condition::Title {
                op: TitleOp::Contains,
                text: "T".into(),
            },
        ),
        (
            4,
            1,
            "T",
            Condition::Title {
                op: TitleOp::NotContains,
                text: "T".into(),
            },
        ),
        (
            5,
            0,
            "B",
            Condition::Album {
                op: AlbumOp::Is,
                text: "B".into(),
            },
        ),
        (
            5,
            1,
            "B",
            Condition::Album {
                op: AlbumOp::Contains,
                text: "B".into(),
            },
        ),
        (
            6,
            0,
            "4:05",
            Condition::Duration {
                op: DurationOp::ShorterThan,
                seconds: 245,
            },
        ),
        (
            6,
            1,
            "4:05",
            Condition::Duration {
                op: DurationOp::LongerThan,
                seconds: 245,
            },
        ),
        (
            7,
            0,
            "9",
            Condition::Plays {
                op: PlaysOp::AtLeast,
                n: 9,
            },
        ),
        (
            7,
            1,
            "9",
            Condition::Plays {
                op: PlaysOp::AtMost,
                n: 9,
            },
        ),
        (
            7,
            2,
            "9",
            Condition::Plays {
                op: PlaysOp::Exactly,
                n: 9,
            },
        ),
        (
            8,
            0,
            "2",
            Condition::Skips {
                op: SkipsOp::AtLeast,
                n: 2,
            },
        ),
        (
            8,
            1,
            "2",
            Condition::Skips {
                op: SkipsOp::AtMost,
                n: 2,
            },
        ),
        (
            9,
            0,
            "7",
            Condition::LastPlayed {
                op: LastPlayedOp::WithinDays(7),
            },
        ),
        (
            9,
            1,
            "7",
            Condition::LastPlayed {
                op: LastPlayedOp::NotWithinDays(7),
            },
        ),
        (
            9,
            2,
            "",
            Condition::LastPlayed {
                op: LastPlayedOp::Never,
            },
        ),
    ];
    let mut seen = std::collections::HashSet::new();
    for (field, op, value, expected) in cases {
        if field != form(&t, id).field {
            // A field change resets the operator and value, like the flat editor.
            apply(&mut t, Op::Field { node: id, field });
            let f = form(&t, id);
            assert_eq!((f.field, f.op), (field, 0));
        }
        apply(
            &mut t,
            Op::Operator {
                node: id,
                field,
                op,
            },
        );
        apply(
            &mut t,
            Op::Value {
                node: id,
                field,
                value: value.into(),
            },
        );
        assert_eq!(
            t.group().unwrap().items,
            vec![Node::Condition(expected.clone())],
            "field {field} op {op}"
        );
        seen.insert(std::mem::discriminant(&expected));
    }
    assert_eq!(seen.len(), FIELDS.len());
    // An operator or value meant for the field the frame showed does nothing after a change.
    apply(&mut t, Op::Field { node: id, field: 3 });
    apply(
        &mut t,
        Op::Operator {
            node: id,
            field: 9,
            op: 2,
        },
    );
    apply(
        &mut t,
        Op::Value {
            node: id,
            field: 7,
            value: "5".into(),
        },
    );
    assert_eq!((form(&t, id).op, form(&t, id).value.as_str()), (0, ""));
    // Unknown field and operator indices are ignored.
    apply(
        &mut t,
        Op::Field {
            node: id,
            field: 99,
        },
    );
    apply(
        &mut t,
        Op::Operator {
            node: id,
            field: 3,
            op: 3,
        },
    );
    assert_eq!((form(&t, id).field, form(&t, id).op), (3, 0));
}

#[test]
fn invalid_values_are_reported_at_their_node_and_block_save() {
    let mut t = tree(&root(g(
        Mode::All,
        vec![
            c(Condition::Liked { value: true }),
            g(Mode::Any, vec![artist("A"), artist("B")]),
        ],
    )));
    let cases: Vec<(usize, &str, &str)> = vec![
        (7, "x", "Enter a whole nonnegative number"),
        (7, "100001", "Count must be at most 100000"),
        (6, "3:60", "Seconds must be 00–59"),
        (6, "3", "Use m:ss for duration"),
        (6, "1440:01", "Duration must be at most 24 hours"),
        (9, "3651", "Days must be at most 3650"),
        (1, "PLgone", "Choose an indexed playlist"),
        (0, "maybe", "Choose yes or no"),
    ];
    let b = row(&t, "Condition 2 of 2 in group 2").id;
    for (field, value, error) in cases {
        apply(&mut t, Op::Field { node: b, field });
        apply(
            &mut t,
            Op::Value {
                node: b,
                field,
                value: value.into(),
            },
        );
        let r = t.rows.iter().find(|r| r.id == b).unwrap();
        assert_eq!(r.error, error);
        assert_eq!(
            t.error.as_deref(),
            Some(format!("Condition 2 of 2 in group 2: {error}").as_str())
        );
        assert_eq!(t.group(), Err(t.error.clone().unwrap()));
        // Only that node reports it.
        assert_eq!(t.rows.iter().filter(|r| !r.error.is_empty()).count(), 1);
    }
    // Text over the bound is refused whole; at the bound it is kept.
    apply(&mut t, Op::Field { node: b, field: 3 });
    for (len, kept) in [(TEXT_MAX, true), (TEXT_MAX + 1, false)] {
        apply(
            &mut t,
            Op::Value {
                node: b,
                field: 3,
                value: "x".repeat(len),
            },
        );
        assert_eq!(form(&t, b).value.len() == len, kept);
    }
    assert!(t.error.is_none());
}

#[test]
fn empty_groups_all_matches_everything_any_matches_nothing() {
    let mut t = tree(&root(g(Mode::All, vec![g(Mode::All, vec![])])));
    assert_eq!(
        row(&t, "Group 2").note,
        "Empty All of group: matches every song."
    );
    assert!(t.group().is_ok());
    let group = row(&t, "Group 2").id;
    apply(
        &mut t,
        Op::Mode {
            group,
            mode: Mode::Any,
        },
    );
    // A nested empty Any of is saveable (core accepts it) and says what it matches.
    assert_eq!(
        (
            row(&t, "Group 2").error.as_str(),
            row(&t, "Group 2").note.as_str()
        ),
        ("", "Empty Any of group: matches no songs.")
    );
    assert!(t.group().is_ok());
    // The top level follows the flat editor: an empty Any can't be saved.
    let mut t = tree(&SmartPlaylist::default().root);
    apply(
        &mut t,
        Op::Mode {
            group: 1,
            mode: Mode::Any,
        },
    );
    assert!(t.group().is_err());
}

fn track(id: &str, artist: &str, seconds: u32, liked: bool) -> IndexedTrack {
    IndexedTrack {
        metadata: Metadata {
            video_id: id.into(),
            title: id.into(),
            artists: vec![ArtistRef {
                name: artist.into(),
                id: None,
            }],
            album: None,
            album_id: None,
            duration_s: Some(seconds),
            thumbnail: None,
        },
        liked,
        in_library_songs: true,
        playlists: vec![],
    }
}

fn matching(group: Group) -> Vec<String> {
    let library = [
        track("a-short-liked", "A", 200, true),
        track("b-short-liked", "B", 200, true),
        track("a-long-liked", "A", 400, true),
        track("c-short-liked", "C", 200, true),
        track("a-short-unliked", "A", 200, false),
    ];
    let rules = SmartPlaylist {
        root: group,
        ..Default::default()
    };
    let mut ids: Vec<String> =
        evaluate(&library, &HashMap::new(), &rules, 0, 1, Quality::default())
            .unwrap()
            .matches
            .into_iter()
            .map(|m| m.track.video_id)
            .collect();
    ids.sort();
    ids
}

#[test]
fn and_or_precedence_follows_the_tree_shape() {
    // ALL(liked, ANY(artist A, artist B), duration < 300), built with the editor.
    let mut t = tree(&SmartPlaylist::default().root);
    apply(&mut t, Op::AddCondition { group: 1 });
    apply(&mut t, Op::AddGroup { group: 1 });
    let any = row(&t, "Group 2").id;
    let first = conditions(&t)[1].id;
    apply(
        &mut t,
        Op::Field {
            node: first,
            field: 3,
        },
    );
    apply(
        &mut t,
        Op::Value {
            node: first,
            field: 3,
            value: "A".into(),
        },
    );
    apply(&mut t, Op::AddCondition { group: any });
    let second = conditions(&t)[2].id;
    apply(
        &mut t,
        Op::Field {
            node: second,
            field: 3,
        },
    );
    apply(
        &mut t,
        Op::Value {
            node: second,
            field: 3,
            value: "B".into(),
        },
    );
    apply(&mut t, Op::AddCondition { group: 1 });
    let duration = conditions(&t)[3].id;
    apply(
        &mut t,
        Op::Field {
            node: duration,
            field: 6,
        },
    );
    apply(
        &mut t,
        Op::Value {
            node: duration,
            field: 6,
            value: "5:00".into(),
        },
    );
    let nested = t.group().unwrap();
    assert_eq!(matching(nested), ["a-short-liked", "b-short-liked"]);
    // Artist A and artist B at once matches nothing; at the top level, Any of widens it.
    apply(
        &mut t,
        Op::Mode {
            group: any,
            mode: Mode::All,
        },
    );
    assert!(matching(t.group().unwrap()).is_empty());
    let liked = conditions(&t)[0].id;
    apply(&mut t, Op::Remove { node: liked });
    apply(
        &mut t,
        Op::Mode {
            group: 1,
            mode: Mode::Any,
        },
    );
    apply(
        &mut t,
        Op::Mode {
            group: any,
            mode: Mode::Any,
        },
    );
    apply(&mut t, Op::Remove { node: duration });
    assert_eq!(
        matching(t.group().unwrap()),
        [
            "a-long-liked",
            "a-short-liked",
            "a-short-unliked",
            "b-short-liked"
        ]
    );
    // An empty All group inside an Any group matches everything; an empty Any matches nothing.
    let any_of = |inner: Mode| root(g(Mode::Any, vec![g(inner, vec![])]));
    assert_eq!(matching(any_of(Mode::All)).len(), 5);
    assert!(matching(any_of(Mode::Any)).is_empty());
}

fn three_levels() -> Tree {
    // Group 1 [c, Group 2 [c, Group 3 [c]], c]
    tree(&root(g(
        Mode::All,
        vec![
            artist("one"),
            g(
                Mode::Any,
                vec![artist("two"), g(Mode::All, vec![artist("three")])],
            ),
            artist("four"),
        ],
    )))
}
fn moves(t: &Tree, label: &str) -> Vec<String> {
    row(t, label).moves.iter().map(|m| m.0.clone()).collect()
}
fn move_op(t: &Tree, label: &str, name: &str) -> Op {
    row(t, label)
        .moves
        .iter()
        .find(|m| m.0 == name)
        .unwrap_or_else(|| panic!("{label} has no {name}: {:?}", moves(t, label)))
        .1
        .clone()
}

#[test]
fn moves_up_down_into_and_out_keep_limits() {
    let mut t = three_levels();
    assert_eq!(
        moves(&t, "Condition 1 of 3 in group 1"),
        ["Move down", "Move into group 2 (below)"]
    );
    assert_eq!(
        moves(&t, "Condition 3 of 3 in group 1"),
        ["Move up", "Move into group 2 (above)"]
    );
    // A depth-2 group with a subgroup can't go deeper, but can leave.
    assert_eq!(moves(&t, "Group 2"), ["Move up", "Move down"]);
    assert_eq!(moves(&t, "Group 3"), ["Move up", "Move out to group 1"]);
    assert_eq!(
        moves(&t, "Condition 1 of 1 in group 3"),
        ["Move out to group 2"]
    );
    let four = row(&t, "Condition 3 of 3 in group 1").id;
    let op = move_op(
        &t,
        "Condition 3 of 3 in group 1",
        "Move into group 2 (above)",
    );
    apply(&mut t, op);
    assert_eq!(
        t.focus,
        Some(Focus {
            seq: 1,
            node: four,
            kind: FocusKind::Moved
        })
    );
    let expected = |t: &Tree| {
        t.rows
            .iter()
            .filter(|r| !matches!(r.kind, RowKind::Add { .. }))
            .map(|r| {
                (
                    r.depth,
                    r.label.split(':').next_back().unwrap().trim().to_owned(),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        expected(&t),
        [
            (0, "Group 1 (top level), All of, 2 items".into()),
            (1, "Artist is one".into()),
            (1, "Group 2, Any of, 3 items, item 2 of 2 in group 1".into()),
            (2, "Artist is two".into()),
            (2, "Group 3, All of, 1 item, item 2 of 3 in group 2".into()),
            (3, "Artist is three".into()),
            (2, "Artist is four".into()),
        ]
    );
    // Up within the group, then into group 3 from below, then out twice.
    let label = "Condition 3 of 3 in group 2";
    let op = move_op(&t, label, "Move into group 3 (above)");
    apply(&mut t, op);
    let op = move_op(&t, "Condition 2 of 2 in group 3", "Move up");
    apply(&mut t, op);
    assert_eq!(
        conditions(&t)
            .iter()
            .map(|r| r.label.clone())
            .collect::<Vec<_>>(),
        [
            "Condition 1 of 2 in group 1: Artist is one",
            "Condition 1 of 2 in group 2: Artist is two",
            "Condition 1 of 2 in group 3: Artist is four",
            "Condition 2 of 2 in group 3: Artist is three",
        ]
    );
    let op = move_op(&t, "Condition 1 of 2 in group 3", "Move out to group 2");
    apply(&mut t, op);
    let op = move_op(&t, "Condition 3 of 3 in group 2", "Move out to group 1");
    apply(&mut t, op);
    assert_eq!(
        t.group().unwrap(),
        root(g(
            Mode::All,
            vec![
                artist("one"),
                g(
                    Mode::Any,
                    vec![artist("two"), g(Mode::All, vec![artist("three")])]
                ),
                artist("four"),
            ],
        ))
    );
}

#[test]
fn stale_moves_and_commands_for_removed_nodes_do_nothing() {
    let mut t = three_levels();
    let one = row(&t, "Condition 1 of 3 in group 1").id;
    let four = row(&t, "Condition 3 of 3 in group 1").id;
    let group2 = row(&t, "Group 2").id;
    let down = move_op(&t, "Condition 1 of 3 in group 1", "Move down");
    let into = move_op(
        &t,
        "Condition 1 of 3 in group 1",
        "Move into group 2 (below)",
    );
    let before = t.group().unwrap();
    // Same frame: the first move applies; the second names the place the frame showed.
    apply(&mut t, down.clone());
    let after = t.group().unwrap();
    apply(&mut t, into);
    apply(&mut t, down);
    assert_eq!(t.group().unwrap(), after);
    assert_ne!(after, before);
    // Removed nodes: every operation naming them is ignored.
    apply(&mut t, Op::Remove { node: group2 });
    let snapshot = t.clone();
    for op in [
        Op::AddCondition { group: group2 },
        Op::AddGroup { group: group2 },
        Op::Remove { node: group2 },
        Op::Mode {
            group: group2,
            mode: Mode::All,
        },
        Op::Field { node: 5, field: 2 },
        Op::Operator {
            node: 5,
            field: 3,
            op: 1,
        },
        Op::Value {
            node: 5,
            field: 3,
            value: "x".into(),
        },
        Op::Move {
            node: one,
            from: Place {
                parent: 1,
                index: 1,
            },
            to: Place {
                parent: group2,
                index: 0,
            },
        },
        // A condition is not a group.
        Op::AddCondition { group: four },
    ] {
        t.apply(op, 9, &playlists());
        assert_eq!(t.rows, snapshot.rows);
        assert_eq!(t.group(), snapshot.group());
    }
    // A move into the node's own subtree is never offered nor applied.
    let mut t = three_levels();
    let group2 = row(&t, "Group 2").id;
    let group3 = row(&t, "Group 3").id;
    let before = t.group();
    apply(
        &mut t,
        Op::Move {
            node: group2,
            from: Place {
                parent: 1,
                index: 1,
            },
            to: Place {
                parent: group3,
                index: 0,
            },
        },
    );
    assert_eq!(t.group(), before);
}

#[test]
fn same_frame_remove_then_old_frame_action_acts_on_the_displayed_node() {
    let mut t = tree(&root(g(
        Mode::All,
        vec![artist("A"), artist("B"), artist("C")],
    )));
    let (a, b) = (conditions(&t)[0].id, conditions(&t)[1].id);
    // The old frame showed B second; its Remove names B, not "the second condition".
    apply(&mut t, Op::Remove { node: a });
    assert_eq!(t.focus.unwrap().node, b);
    apply(&mut t, Op::Remove { node: b });
    assert_eq!(t.group().unwrap(), root(g(Mode::All, vec![artist("C")])));
    // Move then remove in one frame: the remove still names the moved node.
    let mut t = tree(&root(g(Mode::All, vec![artist("A"), artist("B")])));
    let a = conditions(&t)[0].id;
    let down = move_op(&t, "Condition 1 of 2", "Move down");
    apply(&mut t, down);
    apply(&mut t, Op::Remove { node: a });
    assert_eq!(t.group().unwrap(), root(g(Mode::All, vec![artist("B")])));
}

#[test]
fn focus_after_add_remove_and_move_names_a_mounted_node() {
    let mut t = tree(&root(g(
        Mode::All,
        vec![artist("A"), g(Mode::Any, vec![artist("B")]), artist("C")],
    )));
    let ids: Vec<u64> = t.rows.iter().map(|r| r.id).collect();
    let (a, group, b, c) = (ids[1], ids[2], ids[3], ids[5]);
    t.apply(Op::AddCondition { group }, 5, &playlists());
    let added = t.focus.unwrap();
    assert_eq!((added.seq, added.kind), (5, FocusKind::Added));
    assert_eq!(row(&t, "Condition 2 of 2 in group 2").id, added.node);
    // Removing takes the next sibling, then the previous one, then the group.
    t.apply(Op::Remove { node: b }, 6, &playlists());
    assert_eq!(t.focus.unwrap().node, added.node);
    t.apply(Op::Remove { node: added.node }, 7, &playlists());
    assert_eq!(
        t.focus,
        Some(Focus {
            seq: 7,
            node: group,
            kind: FocusKind::Neighbour
        })
    );
    t.apply(Op::Remove { node: c }, 8, &playlists());
    assert_eq!(t.focus.unwrap().node, group);
    t.apply(Op::Remove { node: a }, 9, &playlists());
    assert_eq!(t.focus.unwrap().node, group);
    t.apply(Op::Remove { node: group }, 10, &playlists());
    assert_eq!(t.focus.unwrap().node, 1);
    // A non-structural edit leaves the last focus target alone.
    t.apply(
        Op::Mode {
            group: 1,
            mode: Mode::Any,
        },
        11,
        &playlists(),
    );
    assert_eq!(t.focus.unwrap().seq, 10);
}

#[test]
fn limits_disable_adds_with_a_reason_and_refuse_operations() {
    // Depth: a group three levels deep can't hold another group.
    let mut t = three_levels();
    let add = |t: &Tree, number: usize| {
        t.rows
            .iter()
            .find_map(|r| match &r.kind {
                RowKind::Add { condition, group }
                    if r.label == format!("Add to group {number}") =>
                {
                    Some((condition.clone(), group.clone()))
                }
                _ => None,
            })
            .unwrap()
    };
    assert_eq!(
        add(&t, 3),
        (None, Some("Groups can nest at most 3 levels deep".into()))
    );
    assert_eq!(add(&t, 2), (None, None));
    let group3 = row(&t, "Group 3").id;
    let before = t.group();
    apply(&mut t, Op::AddGroup { group: group3 });
    assert_eq!(t.group(), before);
    // Conditions: 50 across the tree.
    let mut t = tree(&root(g(
        Mode::All,
        vec![
            g(Mode::Any, vec![artist("x"); 25]),
            g(Mode::Any, vec![artist("y"); 25]),
        ],
    )));
    assert_eq!(t.conditions, MAX_CONDITIONS);
    let reason = Some("A smart playlist can have at most 50 conditions".to_owned());
    assert_eq!(add(&t, 1), (reason.clone(), reason.clone()));
    assert_eq!(add(&t, 2).0, reason);
    let before = t.group();
    apply(&mut t, Op::AddCondition { group: 1 });
    apply(&mut t, Op::AddGroup { group: 1 });
    assert_eq!(t.group(), before);
    // Removing one condition frees both.
    let any = conditions(&t)[0].id;
    apply(&mut t, Op::Remove { node: any });
    assert_eq!(add(&t, 1), (None, None));
    // Items: 50 per group, counting empty groups.
    let mut t = tree(&root(g(
        Mode::All,
        vec![g(Mode::All, vec![]); MAX_GROUP_ITEMS],
    )));
    let full = Some("A group can hold at most 50 items".to_owned());
    assert_eq!(add(&t, 1), (full.clone(), full));
    let before = t.group();
    apply(&mut t, Op::AddCondition { group: 1 });
    assert_eq!(t.group(), before);
    // A full group is not offered as a move destination.
    let mut t = tree(&root(g(
        Mode::All,
        vec![
            artist("in"),
            g(Mode::Any, vec![artist("x"); MAX_GROUP_ITEMS]),
        ],
    )));
    assert_eq!(moves(&t, "Condition 1 of 2 in group 1"), ["Move down"]);
    let group2 = row(&t, "Group 2").id;
    let first = conditions(&t)[0].id;
    let before = t.group();
    apply(
        &mut t,
        Op::Move {
            node: first,
            from: Place {
                parent: 1,
                index: 0,
            },
            to: Place {
                parent: group2,
                index: 0,
            },
        },
    );
    assert_eq!(t.group(), before);
}

#[test]
fn accessible_labels_name_position_content_and_state() {
    let t = tree(&root(g(
        Mode::All,
        vec![
            c(Condition::Liked { value: true }),
            g(
                Mode::Any,
                vec![
                    artist("Daft Punk"),
                    c(Condition::InPlaylist {
                        playlist_id: "PLgym".into(),
                        negate: true,
                    }),
                    c(Condition::LastPlayed {
                        op: LastPlayedOp::Never,
                    }),
                ],
            ),
        ],
    )));
    assert_eq!(
        labels(&t),
        [
            "Group 1 (top level), All of, 2 items",
            "Condition 1 of 2 in group 1: Liked is yes",
            "Group 2, Any of, 3 items, item 2 of 2 in group 1",
            "Condition 1 of 3 in group 2: Artist is Daft Punk",
            "Condition 2 of 3 in group 2: In playlist is not in Cancel",
            "Condition 3 of 3 in group 2: Last played never",
            "Add to group 2",
            "Add to group 1",
        ]
    );
    let depths: Vec<usize> = t.rows.iter().map(|r| r.depth).collect();
    assert_eq!(depths, [0, 1, 1, 2, 2, 2, 2, 1]);
}

#[test]
fn fifty_condition_depth_three_tree_refreshes_quickly() {
    let leaf = |n: usize| {
        (0..n)
            .map(|i| artist(&format!("artist {i}")))
            .collect::<Vec<_>>()
    };
    let group = root(g(
        Mode::All,
        vec![
            g(
                Mode::Any,
                vec![g(Mode::All, leaf(20)), g(Mode::Any, leaf(20))],
            ),
            g(Mode::All, leaf(10)),
        ],
    ));
    let mut t = tree(&group);
    assert_eq!(t.conditions, 50);
    let id = conditions(&t)[49].id;
    let start = std::time::Instant::now();
    for i in 0..200 {
        t.apply(
            Op::Value {
                node: id,
                field: 3,
                value: format!("v{i}"),
            },
            i,
            &playlists(),
        );
    }
    // Generous: a debug build on a loaded machine, 200 keystrokes.
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
    assert_eq!(form(&t, id).value, "v199");
}

// Fix round 1 (audit P115E-R1-001/004), ported from the reviewer's archive probes.

#[test]
fn stored_nested_empty_any_groups_round_trip_untouched_and_after_metadata_edits() {
    // Core accepts an empty Any of group (it matches no songs) anywhere in the tree.
    for group in [
        root(g(Mode::All, vec![artist("keep"), g(Mode::Any, vec![])])),
        root(g(Mode::Any, vec![g(Mode::Any, vec![])])),
        root(g(
            Mode::All,
            vec![g(Mode::Any, vec![artist("x"), g(Mode::Any, vec![])])],
        )),
    ] {
        let rules = SmartPlaylist {
            name: "Stored".into(),
            root: group,
            sort: Sort::TitleAz,
            limit: Some(30),
            ..Default::default()
        }
        .normalized()
        .unwrap();
        let mut e = Editor::new(&rules, playlists());
        assert_eq!(
            e.rules().unwrap(),
            rules,
            "the legacy nested path accepts it"
        );
        e.enable_tree(&rules.root);
        assert_eq!(
            e.rules()
                .expect("an untouched core-valid stored tree stays saveable"),
            rules
        );
        let t = e.tree.as_ref().unwrap();
        assert!(t.error.is_none(), "{:?}", t.error);
        let empty = t
            .rows
            .iter()
            .find(|r| {
                matches!(
                    r.kind,
                    RowKind::Group {
                        mode: Mode::Any,
                        items: 0,
                        ..
                    }
                )
            })
            .unwrap();
        assert_eq!(
            (empty.error.as_str(), empty.note.as_str()),
            ("", "Empty Any of group: matches no songs.")
        );
        e.tree_command(Command {
            instance: instance_of(&e),
            op: Op::Name("Renamed".into()),
            seq: 1,
        });
        e.tree_command(Command {
            instance: instance_of(&e),
            op: Op::Limit("7".into()),
            seq: 2,
        });
        e.edit("sort", 0, "0".into());
        let saved = e.rules().unwrap();
        assert_eq!(saved.root, rules.root);
        assert_eq!(
            (saved.name.as_str(), saved.limit, saved.sort),
            ("Renamed", Some(7), Sort::Random)
        );
    }
}

/// A valid stored tree just under the store's size limit: 1242 empty All of groups (at most 50
/// per group, depth 3) and one Artist condition with empty text (the reviewer's probe).
fn near_the_byte_limit() -> SmartPlaylist {
    let mut groups = vec![];
    let mut remaining = 1242;
    while remaining > 0 {
        let n = remaining.min(50);
        groups.push(g(Mode::All, vec![g(Mode::All, vec![]); n]));
        remaining -= n;
    }
    groups.push(artist(""));
    SmartPlaylist {
        name: "Byte bound".into(),
        root: root(g(Mode::All, groups)),
        ..Default::default()
    }
    .normalized()
    .unwrap()
}

#[test]
fn serialized_size_over_the_store_limit_blocks_save_at_the_byte() {
    let limit = MAX_JSON_BYTES;
    let rules = near_the_byte_limit();
    let base = serde_json::to_string(&rules).unwrap().len();
    assert!(
        base < limit && SmartPlaylist::from_json(&serde_json::to_string(&rules).unwrap()).is_ok()
    );
    let dir = tempfile::tempdir().unwrap();
    let mut db = ytm_core::history::HistoryDb::open(&dir.path().join("smart.db")).unwrap();
    let account = "a".repeat(64);
    let id = db.smart_save(&account, None, &rules, 1).unwrap();
    let mut e = Editor::new(&rules, playlists());
    e.enable_tree(&rules.root);
    assert_eq!(e.rules().unwrap(), rules);
    let node = conditions(e.tree.as_ref().unwrap())[0].id;
    // One value edit (multibyte: each emoji is four bytes of stored JSON) lands one byte under
    // the store's limit, exactly on it, then one byte past it.
    for (seq, target) in [(10, limit - 1), (11, limit), (12, limit + 1)] {
        let gap = target - base;
        let value = "🙂".repeat(gap / 4) + &"a".repeat(gap % 4);
        assert!(value.chars().count() <= TEXT_MAX);
        e.tree_command(Command {
            instance: instance_of(&e),
            op: Op::Value {
                node,
                field: 3,
                value,
            },
            seq,
        });
        let draft = SmartPlaylist {
            root: e.tree.as_ref().unwrap().group().unwrap(),
            ..rules.clone()
        }
        .normalized()
        .unwrap();
        let json = serde_json::to_string(&draft).unwrap();
        assert_eq!(json.len(), target);
        let fits = target <= limit;
        // The store and core agree with the editor at every byte.
        assert_eq!(SmartPlaylist::from_json(&json).is_ok(), fits);
        assert_eq!(db.smart_save(&account, Some(&id), &draft, 2).is_ok(), fits);
        match e.rules() {
            Ok(saved) => {
                assert!(fits, "{target} bytes reported as saveable");
                assert_eq!(saved, draft);
            }
            Err(error) => {
                assert!(!fits, "{error}");
                assert_eq!(
                    error,
                    format!(
                        "These rules are too large to save ({target} bytes, at most {limit}). Shorten a value or remove conditions or groups."
                    )
                );
            }
        }
    }
    // The flat (Slint) path is unchanged: it has no size check of its own (pre-existing, see
    // the docs); only the store refuses the oversized rules.
    let mut big = rules.clone();
    let Some(Node::Condition(Condition::Artist { text, .. })) = big.root.items.last_mut() else {
        unreachable!()
    };
    *text = "🙂".repeat(TEXT_MAX);
    let flat = Editor::new(&big, playlists());
    assert!(flat.tree.is_none());
    assert!(serde_json::to_string(&flat.rules().unwrap()).unwrap().len() > limit);
}
