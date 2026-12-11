use super::*;
use crate::{
    history::{Outcome, library::Metadata},
    models::ArtistRef,
};
fn row(n: u32) -> IndexedTrack {
    IndexedTrack {
        metadata: Metadata {
            video_id: format!("{n:011}"),
            title: format!("ÉTÉ {n}"),
            artists: vec![ArtistRef {
                name: "Björk".into(),
                id: None,
            }],
            album: Some("ÁLBUM".into()),
            album_id: None,
            duration_s: Some(n + 60),
            thumbnail: None,
        },
        liked: true,
        in_library_songs: false,
        playlists: vec!["PLtest".into()],
    }
}
fn rules(c: Condition) -> SmartPlaylist {
    SmartPlaylist {
        root: Group {
            mode: Mode::All,
            items: vec![Node::Condition(c)],
        },
        ..Default::default()
    }
}
fn check(c: Condition, expected: bool) {
    let e = evaluate(
        &[row(1)],
        &HashMap::from([(
            "00000000001".into(),
            Stats {
                plays: 3,
                skips: 2,
                last_played: Some(86400),
            },
        )]),
        &rules(c.clone()),
        3 * 86400,
        1,
        Quality::default(),
    )
    .unwrap();
    assert_eq!(e.total == 1, expected, "{c:?}");
}
#[test]
fn every_operator_and_negation() {
    for value in [false, true] {
        check(Condition::Liked { value }, value);
        check(Condition::InLibrarySongs { value }, !value);
        check(
            Condition::InPlaylist {
                playlist_id: "PLtest".into(),
                negate: value,
            },
            !value,
        );
    }
    for (op, text, yes) in [
        (ArtistOp::Is, " BJÖRK ", true),
        (ArtistOp::IsNot, "BJÖRK", false),
        (ArtistOp::IsNot, "other", true),
        (ArtistOp::Contains, "ÖR", true),
    ] {
        check(
            Condition::Artist {
                op,
                text: text.into(),
            },
            yes,
        );
    }
    for op in [TitleOp::Contains, TitleOp::NotContains] {
        check(
            Condition::Title {
                op,
                text: "été".into(),
            },
            op == TitleOp::Contains,
        );
    }
    for op in [AlbumOp::Is, AlbumOp::Contains] {
        check(
            Condition::Album {
                op,
                text: "álbum".into(),
            },
            true,
        );
    }
    for op in [DurationOp::ShorterThan, DurationOp::LongerThan] {
        for seconds in [60, 61, 62] {
            check(
                Condition::Duration { op, seconds },
                if op == DurationOp::ShorterThan {
                    61 < seconds
                } else {
                    61 > seconds
                },
            );
        }
    }
    for op in [PlaysOp::AtLeast, PlaysOp::AtMost, PlaysOp::Exactly] {
        for n in [2, 3, 4] {
            check(
                Condition::Plays { op, n },
                match op {
                    PlaysOp::AtLeast => 3 >= n,
                    PlaysOp::AtMost => 3 <= n,
                    PlaysOp::Exactly => 3 == n,
                },
            );
        }
    }
    for op in [SkipsOp::AtLeast, SkipsOp::AtMost] {
        for n in [1, 2, 3] {
            check(
                Condition::Skips { op, n },
                if op == SkipsOp::AtLeast {
                    2 >= n
                } else {
                    2 <= n
                },
            );
        }
    }
    for (op, yes) in [
        (LastPlayedOp::WithinDays(2), true),
        (LastPlayedOp::WithinDays(1), false),
        (LastPlayedOp::NotWithinDays(2), false),
        (LastPlayedOp::NotWithinDays(1), true),
        (LastPlayedOp::Never, false),
    ] {
        check(Condition::LastPlayed { op }, yes);
    }
}
#[test]
fn stats_all_outcomes_and_thirty_second_boundary() {
    for outcome in [
        Outcome::InProgress,
        Outcome::Completed,
        Outcome::Skipped,
        Outcome::Stopped,
        Outcome::Error,
        Outcome::Interrupted,
    ] {
        for seconds in [0., 29.999, 30., 30.001] {
            let mut s = Stats::default();
            s.record(outcome, seconds, 42);
            let play = outcome == Outcome::Completed || seconds >= 30.;
            assert_eq!(s.plays, u64::from(play));
            assert_eq!(
                s.skips,
                u64::from(outcome == Outcome::Skipped && seconds < 30.)
            );
            assert_eq!(s.last_played, play.then_some(42));
        }
    }
}
#[test]
fn schema_and_validation_bounds() {
    let base = rules(Condition::Liked { value: true });
    assert_eq!(
        SmartPlaylist::from_json(&serde_json::to_string(&base).unwrap()).unwrap(),
        base
    );
    assert!(
        SmartPlaylist::from_json("{\"version\":2}")
            .unwrap_err()
            .0
            .contains("version")
    );
    assert!(
        SmartPlaylist::from_json(
            &serde_json::to_string(&base)
                .unwrap()
                .replace("liked", "future_kind")
        )
        .is_err()
    );
    for name in ["".into(), "a".repeat(101)] {
        assert!(
            SmartPlaylist {
                name,
                ..base.clone()
            }
            .normalized()
            .is_err()
        );
    }
    for limit in [0, 5001] {
        assert!(
            SmartPlaylist {
                limit: Some(limit),
                ..base.clone()
            }
            .normalized()
            .is_err()
        );
    }
    for c in [
        Condition::Artist {
            op: ArtistOp::Is,
            text: "é".repeat(201),
        },
        Condition::Title {
            op: TitleOp::Contains,
            text: "a".repeat(201),
        },
        Condition::Album {
            op: AlbumOp::Is,
            text: "a".repeat(201),
        },
        Condition::Duration {
            op: DurationOp::ShorterThan,
            seconds: 86401,
        },
        Condition::Plays {
            op: PlaysOp::Exactly,
            n: 100001,
        },
        Condition::Skips {
            op: SkipsOp::AtMost,
            n: 100001,
        },
        Condition::LastPlayed {
            op: LastPlayedOp::WithinDays(3651),
        },
        Condition::LastPlayed {
            op: LastPlayedOp::NotWithinDays(3651),
        },
        Condition::InPlaylist {
            playlist_id: "bad / id".into(),
            negate: false,
        },
    ] {
        assert!(rules(c).normalized().is_err());
    }
    let mut r = base;
    r.root.items = vec![r.root.items[0].clone(); 50];
    assert!(r.normalized().is_ok());
    r.root.items.push(r.root.items[0].clone());
    assert!(r.normalized().is_err());
    let mut r = SmartPlaylist::default();
    for depth in 2..=4 {
        r.root = Group {
            mode: Mode::All,
            items: vec![Node::Group(r.root)],
        };
        assert_eq!(r.normalized().is_ok(), depth <= 3);
    }
}
#[test]
fn groups_reasons_limits_quality_and_missing_dates() {
    let rows = vec![row(1), row(2)];
    let stats = HashMap::new();
    let q = Quality {
        index_complete: false,
        index_partial_sources: 3,
        history_enabled: false,
        recording_since: Some(12),
    };
    let mut r = SmartPlaylist::default();
    assert_eq!(
        evaluate(&rows, &stats, &r, 0, 0, q.clone()).unwrap().total,
        2
    );
    r.root.mode = Mode::Any;
    assert_eq!(
        evaluate(&rows, &stats, &r, 0, 0, q.clone()).unwrap().total,
        0
    );
    r.root.items = vec![
        Node::Condition(Condition::Liked { value: false }),
        Node::Group(Group {
            mode: Mode::All,
            items: vec![Node::Condition(Condition::LastPlayed {
                op: LastPlayedOp::Never,
            })],
        }),
    ];
    r.limit = Some(1);
    let e = evaluate(&rows, &stats, &r, 0, 0, q.clone()).unwrap();
    assert_eq!(e.total, 2);
    assert_eq!(e.matches.len(), 1);
    assert_eq!(e.quality, q);
    assert_eq!(e.matches[0].reason, "Never played");
    r.root.items = vec![Node::Condition(Condition::Title {
        op: TitleOp::NotContains,
        text: "x".repeat(200),
    })];
    let e = evaluate(&rows, &stats, &r, 0, 0, q).unwrap();
    let reason = &e.matches[0].reason;
    assert_eq!(reason.chars().count(), 80);
    assert!(reason.ends_with('…'));

    r.root.items = vec![Node::Condition(Condition::Liked { value: true }); 50];
    let e = evaluate(&rows, &stats, &r, 0, 0, Quality::default()).unwrap();
    let reason = &e.matches[0].reason;
    assert!(reason.chars().count() <= 80);
    assert!(reason.ends_with('…'));
    r.root.items.truncate(10);
    r.root.mode = Mode::Any;
    r.root
        .items
        .push(Node::Condition(Condition::Liked { value: false }));
    let e = evaluate(&rows, &stats, &r, 0, 0, Quality::default()).unwrap();
    assert_eq!(e.matches[0].reason.chars().count(), 77);
    assert!(!e.matches[0].reason.ends_with('…'));
}
#[test]
fn all_sorts_and_random_determinism() {
    let mut rows = vec![row(1), row(2), row(3)];
    rows[0].metadata.title = "Z".into();
    rows[1].metadata.title = "a".into();
    rows[2].metadata.title = "M".into();
    let stats = HashMap::from([
        (
            "00000000001".into(),
            Stats {
                plays: 3,
                skips: 0,
                last_played: Some(1),
            },
        ),
        (
            "00000000002".into(),
            Stats {
                plays: 1,
                skips: 0,
                last_played: Some(2),
            },
        ),
    ]);
    for (sort, expected) in [
        (Sort::MostPlayed, 1),
        (Sort::LeastPlayed, 3),
        (Sort::RecentlyPlayed, 2),
        (Sort::TitleAz, 2),
        (Sort::DurationAsc, 1),
        (Sort::DurationDesc, 3),
    ] {
        let r = SmartPlaylist {
            sort,
            ..Default::default()
        };
        assert_eq!(
            evaluate(&rows, &stats, &r, 0, 1, Quality::default())
                .unwrap()
                .matches[0]
                .track
                .video_id,
            format!("{expected:011}")
        );
    }
    let r = SmartPlaylist {
        sort: Sort::Random,
        ..Default::default()
    };
    let a = evaluate(&rows, &stats, &r, 0, 1, Quality::default()).unwrap();
    assert_eq!(
        a,
        evaluate(&rows, &stats, &r, 0, 1, Quality::default()).unwrap()
    );
    assert!(
        (2..10).any(|seed| a != evaluate(&rows, &stats, &r, 0, seed, Quality::default()).unwrap())
    );
}
#[test]
fn performance_25000_by_50() {
    let rows: Vec<_> = (0..25000).map(row).collect();
    let r = SmartPlaylist {
        root: Group {
            mode: Mode::All,
            items: vec![
                Node::Condition(Condition::Title {
                    op: TitleOp::Contains,
                    text: "ÉTÉ".into()
                });
                50
            ],
        },
        ..Default::default()
    };
    let start = std::time::Instant::now();
    let e = evaluate(&rows, &HashMap::new(), &r, 0, 1, Quality::default()).unwrap();
    let elapsed = start.elapsed();
    println!("25000 x 50 evaluation: {elapsed:?}");
    assert_eq!(e.total, 25000);
    assert!(elapsed < std::time::Duration::from_secs(10));
}
#[test]
fn last_played_exact_day_edges_and_missing_metadata() {
    let mut row = row(1);
    row.metadata.album = None;
    row.metadata.duration_s = None;
    row.metadata.artists.clear();
    let rows = [row];
    let now = 10 * 86400;
    for (last, within) in [
        (Some(now - 86400 - 1), false),
        (Some(now - 86400), true),
        (Some(now - 86400 + 1), true),
        (None, false),
    ] {
        let stats = HashMap::from([(
            "00000000001".into(),
            Stats {
                last_played: last,
                ..Default::default()
            },
        )]);
        for (op, yes) in [
            (LastPlayedOp::WithinDays(1), within),
            (LastPlayedOp::NotWithinDays(1), !within),
            (LastPlayedOp::Never, last.is_none()),
        ] {
            assert_eq!(
                evaluate(
                    &rows,
                    &stats,
                    &rules(Condition::LastPlayed { op }),
                    now,
                    0,
                    Quality::default()
                )
                .unwrap()
                .total
                    == 1,
                yes
            );
        }
    }
    for c in [
        Condition::Album {
            op: AlbumOp::Contains,
            text: String::new(),
        },
        Condition::Duration {
            op: DurationOp::ShorterThan,
            seconds: 86400,
        },
        Condition::Artist {
            op: ArtistOp::Contains,
            text: String::new(),
        },
    ] {
        assert_eq!(
            evaluate(
                &rows,
                &HashMap::new(),
                &rules(c),
                now,
                0,
                Quality::default()
            )
            .unwrap()
            .total,
            0
        );
    }
}
#[test]
fn inclusive_validation_maxima_and_nested_condition_count() {
    for c in [
        Condition::Title {
            op: TitleOp::Contains,
            text: "é".repeat(200),
        },
        Condition::Duration {
            op: DurationOp::LongerThan,
            seconds: 86400,
        },
        Condition::Plays {
            op: PlaysOp::AtMost,
            n: 100000,
        },
        Condition::Skips {
            op: SkipsOp::AtLeast,
            n: 100000,
        },
        Condition::LastPlayed {
            op: LastPlayedOp::NotWithinDays(3650),
        },
    ] {
        let r = SmartPlaylist {
            name: "n".repeat(100),
            limit: Some(5000),
            ..rules(c)
        };
        assert!(r.normalized().is_ok());
    }
    let child = Group {
        mode: Mode::All,
        items: vec![Node::Condition(Condition::Liked { value: true }); 26],
    };
    let r = SmartPlaylist {
        root: Group {
            mode: Mode::All,
            items: vec![Node::Group(child.clone()), Node::Group(child)],
        },
        ..Default::default()
    };
    assert!(r.normalized().is_err());
    let coverage = Coverage {
        complete: false,
        partial: 1,
        failed: 2,
        pending: 3,
        ..Default::default()
    };
    assert_eq!(
        Quality::new(&coverage, true, Some(1)),
        Quality {
            index_complete: false,
            index_partial_sources: 6,
            history_enabled: true,
            recording_since: Some(1)
        }
    );
}
#[test]
fn exposed_limits_match_normalized() {
    let condition = || Node::Condition(Condition::Liked { value: true });
    let group = |items: Vec<Node>| Group {
        mode: Mode::All,
        items,
    };
    let check = |root: Group| {
        SmartPlaylist {
            root,
            ..Default::default()
        }
        .normalized()
        .map(|_| ())
    };
    // Depth: the root is level 1.
    let mut deep = group(vec![condition()]);
    for _ in 1..MAX_DEPTH {
        deep = group(vec![Node::Group(deep)]);
    }
    assert!(check(deep.clone()).is_ok());
    assert!(check(group(vec![Node::Group(deep)])).is_err());
    // Conditions, counted across groups.
    let half = MAX_CONDITIONS / 2;
    let split = |extra: usize| {
        group(vec![
            Node::Group(group(vec![condition(); half])),
            Node::Group(group(vec![condition(); MAX_CONDITIONS - half + extra])),
        ])
    };
    assert!(check(split(0)).is_ok());
    assert!(check(split(1)).is_err());
    // Items per group, empty groups included.
    let empty = || Node::Group(group(vec![]));
    assert!(check(group(vec![empty(); MAX_GROUP_ITEMS])).is_ok());
    assert!(check(group(vec![empty(); MAX_GROUP_ITEMS + 1])).is_err());
}
#[test]
fn json_size_limit_is_max_json_bytes() {
    let json = serde_json::to_string(&SmartPlaylist::default()).unwrap();
    let padded = |n: usize| format!("{json}{}", " ".repeat(n - json.len()));
    assert!(SmartPlaylist::from_json(&padded(MAX_JSON_BYTES)).is_ok());
    assert_eq!(
        SmartPlaylist::from_json(&padded(MAX_JSON_BYTES + 1)),
        Err(Validation("Rules are too large".into()))
    );
}
