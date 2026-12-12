use super::*;
use crate::{discovery::DiscoveryPlay, history::library::Metadata, models::ArtistRef};
fn row(i: usize, artist: usize) -> IndexedTrack {
    IndexedTrack {
        metadata: Metadata {
            video_id: format!("{i:011}"),
            title: format!("Synthetic {i}"),
            artists: vec![ArtistRef {
                name: format!("Artist {artist}"),
                id: Some(format!("a{artist}")),
            }],
            album: None,
            album_id: None,
            duration_s: Some(180),
            thumbnail: None,
        },
        liked: i.is_multiple_of(2),
        in_library_songs: true,
        playlists: vec![],
    }
}
fn signals() -> Signals {
    Signals {
        history_enabled: true,
        ..Default::default()
    }
}
#[test]
fn timed_plan_fits_whole_songs_and_keeps_locks_even_over_budget() {
    let mut pool: Vec<_> = (0..5).map(|i| row(i, i)).collect();
    for (r, duration) in pool
        .iter_mut()
        .zip([Some(700), Some(510), Some(390), Some(0), None])
    {
        r.metadata.duration_s = duration;
    }
    let mut s = signals();
    s.target_s = Some(900);
    let picks = |s: &Signals| plan(&pool, s, &Knobs::default(), 0, &[], 20);
    let total = |s: &Signals| {
        picks(s)
            .iter()
            .map(|p| estimated_seconds(p.track.duration_s))
            .sum::<u32>()
    };
    assert_eq!(total(&s), 900);
    s.locked.insert(
        16,
        Planned {
            track: pool[0].metadata.track(),
            reason: "Locked".into(),
        },
    );
    assert_eq!(total(&s), 880);
    assert_eq!(picks(&s)[1].track.video_id, pool[0].metadata.video_id);
    s.target_s = Some(0);
    assert_eq!(total(&s), 700);
    s.locked.clear();
    assert!(picks(&s).is_empty());
    s.target_s = Some(350);
    assert_eq!(total(&s), 360);
    s.target_s = Some(270);
    assert_eq!(total(&s), 180, "equal distances favour the shorter mix");
}
#[test]
fn deterministic_permuted_pool_unique_excluded_and_short() {
    let mut pool: Vec<_> = (0..100).map(|i| row(i, i % 10)).collect();
    let mut s = signals();
    s.excluded.insert(pool[0].metadata.video_id.clone());
    let a = plan(&pool, &s, &Knobs::default(), 17, &[], 20);
    pool.reverse();
    assert_eq!(a, plan(&pool, &s, &Knobs::default(), 17, &[], 20));
    assert_eq!(a.len(), 20);
    assert!(a.iter().all(|p| !s.excluded.contains(&p.track.video_id)));
    assert_eq!(
        a.iter()
            .map(|p| &p.track.video_id)
            .collect::<HashSet<_>>()
            .len(),
        20
    );
    assert_ne!(a, plan(&pool, &s, &Knobs::default(), 18, &[], 20));
    assert!(plan(&[], &s, &Knobs::default(), 0, &[], 20).is_empty());
    assert_eq!(plan(&pool[..1], &s, &Knobs::default(), 0, &[], 20).len(), 1);
    assert!(
        plan_cancellable(
            &pool,
            &s,
            &Knobs::default(),
            0,
            &[],
            20,
            &AtomicBool::new(true)
        )
        .is_empty()
    );
}
#[test]
fn spacing_tail_locks_and_impossible_pool() {
    let pool: Vec<_> = (0..100).map(|i| row(i, i % 10)).collect();
    for gap in [2, 4, 8] {
        let knobs = Knobs {
            spacing: gap,
            ..Default::default()
        };
        let tail: Vec<_> = (0..8).map(|i| format!("a{i}")).collect();
        let planned = plan(&pool, &signals(), &knobs, 12, &tail, 20);
        let mut artists = tail;
        for p in planned {
            let key = artist_key(&p.track).unwrap();
            assert!(!artists.iter().rev().take(gap as usize).any(|a| a == &key));
            artists.push(key);
        }
    }
    let mut s = signals();
    let locked = Planned {
        track: pool[4].metadata.track(),
        reason: "Liked".into(),
    };
    s.locked.insert(5, locked.clone());
    let p = plan(&pool, &s, &Knobs::default(), 19, &[], 20);
    assert_eq!(p[5], locked);
    for (i, a) in p.iter().enumerate() {
        for b in p.iter().skip(i + 1).take(4) {
            assert_ne!(artist_key(&a.track), artist_key(&b.track));
        }
    }
    let pool: Vec<_> = (0..20).map(|i| row(i, 0)).collect();
    assert_eq!(plan(&pool, &s, &Knobs::default(), 0, &[], 20).len(), 20);
}
#[test]
fn weights_and_statistical_knob_effects() {
    let pool = vec![row(0, 0), row(1, 1)];
    let mut s = signals();
    s.stats.insert(
        pool[0].metadata.video_id.clone(),
        Stats {
            plays: 100,
            skips: 0,
            last_played: Some(0),
        },
    );
    s.discovery = DiscoverySignals::new(
        vec![(
            pool[0].metadata.video_id.clone(),
            DiscoveryPlay {
                plays: 100,
                last_played: 0,
            },
        )],
        0,
    );
    let count = |s: &Signals, k: &Knobs| {
        (0..2000)
            .filter(|seed| {
                plan(&pool, s, k, *seed, &[], 1)[0].track.video_id == pool[0].metadata.video_id
            })
            .count()
    };
    let neutral = Knobs {
        prefer_liked: false,
        skipped: Skipped::Include,
        ..Default::default()
    };
    let familiar = Knobs {
        discovery: 0,
        ..neutral.clone()
    };
    let discovery = Knobs {
        discovery: 4,
        ..neutral.clone()
    };
    assert!(count(&s, &familiar) > 1500);
    assert!(count(&s, &discovery) < 200);
    let s0 = signals();
    assert!(count(&s0, &Knobs::default()) > count(&s0, &neutral) + 100);
    s.stats.insert(
        pool[0].metadata.video_id.clone(),
        Stats {
            plays: 1,
            skips: 3,
            last_played: Some(0),
        },
    );
    let fewer = Knobs {
        skipped: Skipped::Fewer,
        ..neutral.clone()
    };
    assert!(count(&s, &fewer) < count(&s, &neutral) - 100);
    let exclude = Knobs {
        skipped: Skipped::Exclude,
        ..neutral.clone()
    };
    assert_eq!(count(&s, &exclude), 0);
    let mut boosted = s0.clone();
    boosted
        .boosted
        .insert(pool[0].metadata.video_id.clone(), "Workout".into());
    assert!(count(&boosted, &neutral) > count(&s0, &neutral) + 100);
    assert_eq!(
        plan(&pool[..1], &boosted, &neutral, 0, &[], 1)[0].reason,
        "Tagged: Workout"
    );
    assert_eq!(
        weight(&pool[0], &boosted, &familiar),
        weight(&pool[0], &s0, &familiar) * 1.5
    );
}
#[test]
fn reasons_fallback_and_boundaries() {
    let pool = vec![row(0, 0)];
    let mut s = signals();
    assert_eq!(
        plan(&pool, &s, &Knobs::default(), 0, &[], 1)[0].reason,
        "Liked"
    );
    s.has_plays = true;
    assert_eq!(
        plan(&pool, &s, &Knobs::default(), 0, &[], 1)[0].reason,
        "Rarely played · Liked"
    );
    s.history_enabled = false;
    assert_eq!(
        plan(&pool, &s, &Knobs::default(), 0, &[], 1)[0].reason,
        "From your library"
    );
    s.history_enabled = true;
    s.discovery.as_of = 90 * 86400;
    s.stats.insert(
        pool[0].metadata.video_id.clone(),
        Stats {
            plays: 2,
            skips: 0,
            last_played: Some(0),
        },
    );
    let p = plan(&pool, &s, &Knobs::default(), 0, &[], 1);
    assert!(p[0].reason.contains("3 months"));
    assert!(p[0].reason.chars().count() <= 60);
}

#[test]
fn empty_account_reasons_use_metadata_and_existing_history_keeps_measured_reasons() {
    let mut pool = vec![row(0, 0), row(1, 1), row(3, 3)];
    pool[2].in_library_songs = false;
    let mut s = signals();
    // Skip-only records are not measured plays.
    s.stats.insert(
        pool[1].metadata.video_id.clone(),
        Stats {
            skips: 1,
            ..Default::default()
        },
    );
    let knobs = Knobs {
        prefer_liked: false,
        ..Default::default()
    };
    let reasons = |s: &Signals| {
        plan(&pool, s, &knobs, 0, &[], 20)
            .into_iter()
            .map(|p| (p.track.video_id, p.reason))
            .collect::<HashMap<_, _>>()
    };
    let empty = reasons(&s);
    assert_eq!(empty[&pool[0].metadata.video_id], "Liked");
    assert_eq!(empty[&pool[1].metadata.video_id], "From your library");
    assert_eq!(empty[&pool[2].metadata.video_id], "Not played yet");
    let mut reserved = signals();
    reserved.locked.insert(
        0,
        Planned {
            track: pool[0].metadata.track(),
            reason: "Rarely played".into(),
        },
    );
    assert_eq!(
        plan(&[], &reserved, &knobs, 0, &[], 1)[0].reason,
        "Not played yet"
    );
    s.has_plays = true; // A play outside this pool still counts for the account.
    assert!(reasons(&s).values().all(|r| r == "Rarely played"));
    s.stats.insert(
        pool[0].metadata.video_id.clone(),
        Stats {
            plays: 5,
            ..Default::default()
        },
    );
    let familiar = Knobs {
        discovery: 0,
        ..knobs
    };
    assert_eq!(
        plan(&pool[..1], &s, &familiar, 0, &[], 1)[0].reason,
        "Often played"
    );
}

#[test]
fn locks_obey_session_and_knob_exclusions_and_refresh_reasons() {
    let pool = vec![row(0, 0), row(1, 1)];
    let mut s = signals();
    s.locked.insert(
        0,
        Planned {
            track: pool[0].metadata.track(),
            reason: "Old reason".into(),
        },
    );
    s.history_enabled = false;
    assert_eq!(
        plan(&pool, &s, &Knobs::default(), 0, &[], 2)[0].reason,
        "From your library"
    );
    s.excluded.insert(pool[0].metadata.video_id.clone());
    assert!(
        plan(&pool, &s, &Knobs::default(), 0, &[], 2)
            .iter()
            .all(|p| p.track.video_id != pool[0].metadata.video_id)
    );
    s.excluded.clear();
    s.stats.insert(
        pool[0].metadata.video_id.clone(),
        Stats {
            plays: 2,
            skips: 2,
            last_played: Some(0),
        },
    );
    for skipped in [Skipped::Include, Skipped::Fewer, Skipped::Exclude] {
        let knobs = Knobs {
            skipped,
            ..Default::default()
        };
        assert_eq!(
            plan(&pool, &s, &knobs, 0, &[], 2)
                .iter()
                .any(|p| p.track.video_id == pool[0].metadata.video_id),
            skipped != Skipped::Exclude
        );
    }
}
#[test]
fn release_25k_under_50ms() {
    for skewed in [false, true] {
        let pool: Vec<_> = (0..25_000)
            .map(|i| row(i, if skewed && i < 24_990 { 0 } else { i }))
            .collect();
        let mut s = signals();
        if skewed {
            s.locked.insert(
                10,
                Planned {
                    track: pool[0].metadata.track(),
                    reason: "Rarely played · Liked".into(),
                },
            );
        }
        for history in [false, true] {
            if history {
                for (i, row) in pool
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| !i.is_multiple_of(3))
                {
                    s.stats.insert(
                        row.metadata.video_id.clone(),
                        Stats {
                            plays: (i % 101 + 1) as u64,
                            skips: (i % 4) as u64,
                            last_played: Some(i as i64),
                        },
                    );
                }
                s.discovery = DiscoverySignals::new(
                    s.stats
                        .iter()
                        .map(|(id, stats)| {
                            (
                                id.clone(),
                                DiscoveryPlay {
                                    plays: stats.plays as u32,
                                    last_played: stats.last_played.unwrap(),
                                },
                            )
                        })
                        .collect(),
                    100_000,
                );
                s.has_plays = true;
            }
            for ramp in [None, Some(4)] {
                let knobs = Knobs {
                    second_half_discovery: ramp,
                    ..Default::default()
                };
                let mut samples = Vec::new();
                for seed in 0..10 {
                    let start = std::time::Instant::now();
                    let p = plan(&pool, &s, &knobs, seed, &["a0".into()], 20);
                    samples.push(start.elapsed());
                    assert_eq!(p.len(), 20);
                    if skewed {
                        assert_eq!(p[10].track, pool[0].metadata.track());
                    }
                }
                samples.sort_unstable();
                eprintln!(
                    "DJ 25k skewed={skewed}, history={history}, ramp={ramp:?}, n=20, ten seeds min/median/worst: {:?}/{:?}/{:?}",
                    samples[0], samples[5], samples[9]
                );
                if !cfg!(debug_assertions) {
                    assert!(samples[9] < std::time::Duration::from_millis(50));
                }
            }
        }
    }
}

#[test]
fn tag_keys_are_normalized_unique_and_bounded() {
    let mut knobs = Knobs {
        preferred_tags: vec![
            " Workout ".into(),
            "WORKOUT".into(),
            "Calm".into(),
            "Other".into(),
            "Extra".into(),
        ],
        pool_tags: vec![" ".into(), "bad\nkey".into(), "Calm".into()],
        ..Default::default()
    };
    knobs.normalize();
    assert_eq!(knobs.preferred_tags, ["workout", "calm", "other"]);
    assert_eq!(knobs.pool_tags, ["calm"]);
    // A valid 30-character display name can expand when converted to its tag key.
    knobs.preferred_tags = vec!["İ".repeat(30)];
    knobs.normalize();
    assert_eq!(knobs.preferred_tags, ["i\u{307}".repeat(30)]);
}

#[test]
fn ramp_changes_second_half_priorities_without_changing_first_half_or_constraints() {
    let mut pool: Vec<_> = (0..200).map(|i| row(i, i)).collect();
    let mut s = signals();
    for row in &pool[..100] {
        s.stats.insert(
            row.metadata.video_id.clone(),
            Stats {
                plays: 100,
                last_played: Some(0),
                ..Default::default()
            },
        );
    }
    s.discovery = DiscoverySignals::new(
        pool[..100]
            .iter()
            .map(|r| {
                (
                    r.metadata.video_id.clone(),
                    DiscoveryPlay {
                        plays: 100,
                        last_played: 0,
                    },
                )
            })
            .collect(),
        0,
    );
    let fixed = Knobs {
        discovery: 0,
        prefer_liked: false,
        ..Default::default()
    };
    let ramp = Knobs {
        second_half_discovery: Some(4),
        ..fixed.clone()
    };
    let mut fixed_new = 0;
    let mut ramp_new = 0;
    for seed in 0..100 {
        let a = plan(&pool, &s, &fixed, seed, &[], 20);
        let b = plan(&pool, &s, &ramp, seed, &[], 20);
        assert_eq!(a[..10], b[..10]);
        assert_eq!(
            b.iter()
                .map(|p| &p.track.video_id)
                .collect::<HashSet<_>>()
                .len(),
            20
        );
        fixed_new += a[10..]
            .iter()
            .filter(|p| !s.stats.contains_key(&p.track.video_id))
            .count();
        ramp_new += b[10..]
            .iter()
            .filter(|p| !s.stats.contains_key(&p.track.video_id))
            .count();
    }
    assert!(ramp_new > fixed_new * 2, "{ramp_new} vs {fixed_new}");
    s.locked.insert(
        14,
        Planned {
            track: pool[3].metadata.track(),
            reason: String::new(),
        },
    );
    let result = plan(&pool, &s, &ramp, 19, &[], 20);
    assert_eq!(result[14].track, pool[3].metadata.track());
    pool.reverse();
    assert_eq!(result, plan(&pool, &s, &ramp, 19, &[], 20));
    let repeated_artists: Vec<_> = (0..100).map(|i| row(i, i % 10)).collect();
    let result = plan(&repeated_artists, &signals(), &ramp, 17, &[], 20);
    for (i, p) in result.iter().enumerate() {
        for next in result.iter().skip(i + 1).take(4) {
            assert_ne!(artist_key(&p.track), artist_key(&next.track));
        }
    }
}
