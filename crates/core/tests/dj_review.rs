use std::collections::HashSet;
use ytm_core::{
    dj::{self, Knobs, Planned, Signals},
    history::library::{IndexedTrack, Metadata},
    models::ArtistRef,
};

fn row(i: usize, artist: &str) -> IndexedTrack {
    IndexedTrack {
        metadata: Metadata {
            video_id: format!("{i:011}"),
            title: format!("Synthetic {i}"),
            artists: vec![ArtistRef {
                name: artist.into(),
                id: Some(artist.into()),
            }],
            album: None,
            album_id: None,
            duration_s: None,
            thumbnail: None,
        },
        liked: false,
        in_library_songs: true,
        playlists: vec![],
    }
}

#[test]
fn truncated_plan_keeps_balanced_feasibility() {
    // Picking A B A C A is feasible; the surplus fourth A can remain unused.
    let pool: Vec<_> = ["A", "A", "A", "A", "B", "C"]
        .into_iter()
        .enumerate()
        .map(|(i, a)| row(i, a))
        .collect();
    let knobs = Knobs {
        spacing: 2,
        prefer_liked: false,
        ..Default::default()
    };
    for seed in 0..100 {
        let plan = dj::plan(&pool, &Signals::default(), &knobs, seed, &[], 5);
        let artists: Vec<_> = plan
            .iter()
            .map(|p| dj::artist_key(&p.track).unwrap())
            .collect();
        assert!(
            artists.windows(2).all(|w| w[0] != w[1]),
            "seed={seed}, artists={artists:?}; A B A C A is feasible"
        );
    }
}

#[test]
fn real_preview_and_topup_sizes_keep_feasible_adjacency() {
    let mut failed = false;
    for n in [10, 20] {
        let pool: Vec<_> = (0..n + n / 2)
            .map(|i| {
                row(
                    i,
                    &if i < n {
                        "A".into()
                    } else {
                        format!("Artist {i}")
                    },
                )
            })
            .collect();
        let plan = dj::plan(&pool, &Signals::default(), &Knobs::default(), 0, &[], n);
        let artists: Vec<_> = plan
            .iter()
            .map(|p| dj::artist_key(&p.track).unwrap())
            .collect();
        println!("n={n}, artists={artists:?}");
        failed |= artists.windows(2).any(|w| w[0] == w[1]);
    }
    assert!(
        !failed,
        "alternating A with the available other artists gives zero adjacency at both production plan sizes"
    );
}

#[test]
fn low_spacing_is_preserved_when_a_complete_order_exists() {
    let pool: Vec<_> = ["A", "A", "B", "B", "C"]
        .into_iter()
        .enumerate()
        .map(|(i, a)| row(i, a))
        .collect();
    let knobs = Knobs {
        spacing: 2,
        prefer_liked: false,
        ..Default::default()
    };
    for seed in 0..100 {
        let plan = dj::plan(&pool, &Signals::default(), &knobs, seed, &[], 20);
        let artists: Vec<_> = plan
            .iter()
            .map(|p| dj::artist_key(&p.track).unwrap())
            .collect();
        for (i, a) in artists.iter().enumerate() {
            assert!(
                artists[..i].iter().rev().take(2).all(|b| b != a),
                "seed={seed}, artists={artists:?}; A B C A B is feasible"
            );
        }
    }
}

#[test]
fn exhaustion_does_not_silently_move_a_locked_slot() {
    let pool: Vec<_> = (0..6).map(|i| row(i, &format!("Artist {i}"))).collect();
    let mut signals = Signals::default();
    let locked = Planned {
        track: pool[5].metadata.track(),
        reason: "From your library".into(),
    };
    signals.locked.insert(5, locked.clone());
    signals.excluded = HashSet::from([pool[0].metadata.video_id.clone()]);
    let plan = dj::plan(&pool, &signals, &Knobs::default(), 0, &[], 20);
    let actual = plan
        .iter()
        .position(|p| p.track.video_id == locked.track.video_id);
    println!("locked slot 5, actual={actual:?}, returned={}", plan.len());
    // R59-3 amendment: an unreachable lock compacts, stays locked, and the VM
    // discloses the move (covered by exhausted_locks_move_up_with_notice...).
    assert_eq!(actual, Some(4));
}

#[test]
fn blend_and_skip_boundary_checks() {
    use ytm_core::{
        discovery::{DiscoveryPlay, DiscoverySignals},
        dj::Skipped,
        smart::Stats,
    };
    let candidate = row(0, "A");
    let mut signals = Signals::default();
    signals.stats.insert(
        candidate.metadata.video_id.clone(),
        Stats {
            plays: 5,
            skips: 0,
            last_played: Some(0),
        },
    );
    signals.discovery = DiscoverySignals::new(
        vec![(
            candidate.metadata.video_id.clone(),
            DiscoveryPlay {
                plays: 5,
                last_played: 0,
            },
        )],
        0,
    );
    for step in 0..=4 {
        let knobs = Knobs {
            discovery: step,
            skipped: Skipped::Include,
            prefer_liked: false,
            ..Default::default()
        };
        let t = f64::from(step) / 4.;
        let expected = (1. - t) * (1. + 5_f64.ln_1p())
            + t * signals.discovery.weight(&candidate.metadata.video_id);
        assert_eq!(dj::weight(&candidate, &signals, &knobs), expected);
    }
    let knobs = Knobs {
        skipped: Skipped::Exclude,
        ..Default::default()
    };
    for (plays, skips, expected_len) in [(0, 1, 1), (2, 2, 0), (3, 2, 1), (0, 2, 0)] {
        signals.stats.insert(
            candidate.metadata.video_id.clone(),
            Stats {
                plays,
                skips,
                last_played: None,
            },
        );
        assert_eq!(
            dj::plan(
                std::slice::from_ref(&candidate),
                &signals,
                &knobs,
                0,
                &[],
                1
            )
            .len(),
            expected_len
        );
    }
}

// Independent exhaustive oracle: every eligible subset and order of small pools.
fn oracle(
    pool: &[IndexedTrack],
    signals: &Signals,
    tail: &[String],
    n: usize,
    gap: usize,
) -> Option<usize> {
    fn visit(
        pool: &[IndexedTrack],
        s: &Signals,
        tail: &mut Vec<String>,
        used: &mut [bool],
        n: usize,
        gap: usize,
        slot: usize,
    ) -> Option<usize> {
        if slot == n {
            return Some(0);
        }
        let mut best = None;
        for (i, row) in pool.iter().enumerate() {
            if used[i] || s.excluded.contains(&row.metadata.video_id) {
                continue;
            }
            if let Some(lock) = s.locked.get(&slot) {
                if lock.track.video_id != row.metadata.video_id {
                    continue;
                }
            } else if s
                .locked
                .values()
                .any(|p| p.track.video_id == row.metadata.video_id)
            {
                continue;
            }
            let key = dj::artist_key(&row.metadata.track()).unwrap();
            let conflict = tail.iter().rev().take(gap).any(|a| a == &key);
            if conflict && gap > 1 {
                continue;
            }
            used[i] = true;
            tail.push(key);
            if let Some(cost) = visit(pool, s, tail, used, n, gap, slot + 1) {
                let cost = cost + usize::from(conflict);
                best = Some(best.map_or(cost, |old: usize| old.min(cost)));
            }
            tail.pop();
            used[i] = false;
        }
        best
    }
    visit(
        pool,
        signals,
        &mut tail.to_vec(),
        &mut vec![false; pool.len()],
        n,
        gap,
        0,
    )
}

#[test]
fn subsets_tail_and_locks_match_exhaustive_feasibility() {
    for counts in [
        [4, 1, 1],
        [2, 2, 1],
        [3, 2, 1],
        [2, 2, 2],
        [5, 1, 0],
        [6, 0, 0],
    ] {
        let pool: Vec<_> = counts
            .iter()
            .enumerate()
            .flat_map(|(a, &count)| std::iter::repeat_n(a, count))
            .enumerate()
            .map(|(i, a)| row(i, ["A", "B", "C"][a]))
            .collect();
        for n in 1..=pool.len() {
            for tail in [vec![], vec!["A".into()], vec!["A".into(), "B".into()]] {
                for lock_slots in [vec![], vec![n - 1], (0..n).step_by(2).collect()] {
                    let mut s = Signals::default();
                    for (i, slot) in lock_slots.into_iter().enumerate() {
                        s.locked.insert(
                            slot,
                            Planned {
                                track: pool[i].metadata.track(),
                                reason: "From your library".into(),
                            },
                        );
                    }
                    let (gap, optimum) = if oracle(&pool, &s, &tail, n, 2) == Some(0) {
                        (2, 0)
                    } else {
                        (1, oracle(&pool, &s, &tail, n, 1).unwrap())
                    };
                    for seed in 0..3 {
                        let plan = dj::plan(
                            &pool,
                            &s,
                            &Knobs {
                                spacing: 2,
                                ..Default::default()
                            },
                            seed,
                            &tail,
                            n,
                        );
                        assert_eq!(plan.len(), n);
                        let mut history = tail.clone();
                        let mut conflicts = 0;
                        for (slot, p) in plan.iter().enumerate() {
                            if let Some(lock) = s.locked.get(&slot) {
                                assert_eq!(p.track, lock.track);
                            }
                            let key = dj::artist_key(&p.track).unwrap();
                            conflicts +=
                                usize::from(history.iter().rev().take(gap).any(|a| a == &key));
                            history.push(key);
                        }
                        assert_eq!(
                            conflicts,
                            optimum,
                            "counts={counts:?}, n={n}, tail={tail:?}, locks={:?}, seed={seed}",
                            s.locked.keys()
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn multiple_exhausted_locks_keep_order_and_reachable_slots() {
    let pool: Vec<_> = (0..6).map(|i| row(i, &format!("Artist {i}"))).collect();
    let mut s = Signals::default();
    for slot in [1, 4, 5] {
        s.locked.insert(
            slot,
            Planned {
                track: pool[slot].metadata.track(),
                reason: "From your library".into(),
            },
        );
    }
    for removed in [vec![], vec![0], vec![0, 2], vec![0, 2, 3]] {
        s.excluded = removed
            .iter()
            .map(|&i| pool[i].metadata.video_id.clone())
            .collect();
        let p = dj::plan(&pool, &s, &Knobs::default(), 0, &[], 20);
        let positions: Vec<_> = s
            .locked
            .values()
            .map(|lock| {
                p.iter()
                    .position(|p| p.track.video_id == lock.track.video_id)
                    .unwrap()
            })
            .collect();
        assert_eq!(
            positions,
            vec![1.min(p.len() - 3), p.len() - 2, p.len() - 1]
        );
    }
}
