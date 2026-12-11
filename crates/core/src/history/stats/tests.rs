use super::*;
struct Calendar {
    offset: i64,
}
impl LocalCalendar for Calendar {
    fn date(&self, unix: i64) -> CivilDate {
        CivilDate::from_ordinal((unix + self.offset).div_euclid(86400))
    }
}
fn row(t: i64, seconds: f64, outcome: &str) -> Record<'_> {
    Record {
        video_id: "00000000001",
        title: "Song",
        artist: "Artist",
        artist_id: None,
        album: None,
        duration_s: Some(120.),
        started_at: t,
        played_s: seconds,
        outcome,
    }
}
#[test]
fn definitions_rates_clamp_and_firsts() {
    let mut agg = Aggregator::new(&Calendar { offset: 0 }, 100);
    for outcome in [
        "completed",
        "skipped",
        "stopped",
        "error",
        "interrupted",
        "in_progress",
    ] {
        agg.push(row(0, 29.9, outcome));
        agg.push(row(1, 30., outcome));
    }
    agg.push(row(2, 99999., "stopped"));
    agg.push(row(3, -1., "skipped"));
    let s = agg.finish();
    let t = &s.periods[3].totals;
    assert_eq!(
        (t.plays, t.skips, t.completed, t.first, t.repeats),
        (8, 2, 2, 1, 7)
    );
    assert!((t.seconds - (6. * 59.9 + 21600.)).abs() < 0.001);
    assert_eq!(t.completion_rate(), Some(0.25));
    assert_eq!(t.skip_rate(), Some(0.2));
    let empty = aggregate([], &Calendar { offset: 0 }, 0);
    assert_eq!(empty.periods[0].totals.completion_rate(), None);
    assert_eq!(empty.periods[0].totals.skip_rate(), None);
    let corrupt = aggregate(
        [
            row(0, f64::NEG_INFINITY, "error"),
            row(1, f64::INFINITY, "error"),
            row(2, f64::NAN, "error"),
        ],
        &Calendar { offset: 0 },
        3,
    );
    assert_eq!(corrupt.periods[3].totals.seconds, 21600.);
}
#[test]
fn same_second_plays_have_exactly_one_first_listen() {
    let stats = aggregate(
        [
            row(100, 0.1, "skipped"),
            row(100, 0.1, "completed"),
            row(100, 0.1, "completed"),
            row(100, 30., "stopped"),
        ],
        &Calendar { offset: 0 },
        100,
    );
    for p in &stats.periods {
        assert_eq!(
            (p.totals.plays, p.totals.first, p.totals.repeats),
            (3, 1, 2)
        );
    }
}
#[test]
fn period_edges_empty_days_monday_and_month_merge() {
    let now = CivilDate {
        year: 2026,
        month: 10,
        day: 19,
    }
    .ordinal()
        * 86400;
    let s = aggregate(
        [
            row(now - 365 * 86400, 30., "stopped"),
            row(now - 364 * 86400, 30., "stopped"),
            row(now - 30 * 86400, 30., "stopped"),
            row(now - 29 * 86400, 30., "stopped"),
            row(now - 7 * 86400, 30., "stopped"),
            row(now - 6 * 86400, 30., "stopped"),
            row(now, 30., "stopped"),
        ],
        &Calendar { offset: 0 },
        now,
    );
    assert_eq!(s.periods.each_ref().map(|p| p.totals.plays), [2, 4, 6, 7]);
    assert_eq!(
        s.periods.each_ref().map(|p| p.buckets.len()),
        [7, 30, 53, 13]
    );
    assert!(
        s.periods[2]
            .buckets
            .iter()
            .all(|b| b.label.starts_with("Week of Mon"))
    );
    assert_eq!(s.periods[0].buckets[1].seconds, 0.);
    assert_eq!(s.periods[0].totals.first, 0);
    assert_eq!(s.periods[0].totals.repeats, 2);
    let old = CivilDate {
        year: 2010,
        month: 1,
        day: 1,
    }
    .ordinal()
        * 86400;
    let s = aggregate(
        [row(old, 60., "completed"), row(now, 30., "completed")],
        &Calendar { offset: 0 },
        now,
    );
    assert_eq!(s.periods[3].buckets.len(), 60);
    assert_eq!(s.periods[3].buckets[0].label, "Before Dec 2021");
    assert_eq!(s.periods[3].buckets[0].seconds, 60.);
    let exactly_sixty = CivilDate {
        year: 2021,
        month: 11,
        day: 1,
    }
    .ordinal()
        * 86400;
    let s = aggregate(
        [row(exactly_sixty, 30., "completed")],
        &Calendar { offset: 0 },
        now,
    );
    assert_eq!(s.periods[3].buckets.len(), 60);
    assert_eq!(s.periods[3].buckets[0].label, "Nov 2021");
}
#[test]
fn midnight_dst_and_half_hour_offset() {
    // Offset changes at UTC 01:00: a 23h spring day and 25h autumn day.
    struct Dst;
    let spring = CivilDate {
        year: 2026,
        month: 3,
        day: 29,
    }
    .ordinal()
        * 86400
        + 3600;
    let autumn = CivilDate {
        year: 2026,
        month: 10,
        day: 25,
    }
    .ordinal()
        * 86400
        + 3600;
    impl LocalCalendar for Dst {
        fn date(&self, unix: i64) -> CivilDate {
            let spring = CivilDate {
                year: 2026,
                month: 3,
                day: 29,
            }
            .ordinal()
                * 86400
                + 3600;
            let autumn = CivilDate {
                year: 2026,
                month: 10,
                day: 25,
            }
            .ordinal()
                * 86400
                + 3600;
            Calendar {
                offset: if (spring..autumn).contains(&unix) {
                    7200
                } else {
                    3600
                },
            }
            .date(unix)
        }
    }
    for (start, end) in [
        (spring - 7200, spring + 21 * 3600),
        (autumn - 3 * 3600, autumn + 22 * 3600),
    ] {
        assert_eq!(Dst.date(start).ordinal() + 1, Dst.date(end).ordinal());
        let s = aggregate(
            [
                row(start - 1, 21600., "completed"),
                row(start, 30., "completed"),
                row(end - 1, 30., "completed"),
                row(end, 30., "completed"),
            ],
            &Dst,
            end,
        );
        assert_eq!(s.periods[0].buckets[5].seconds, 60.);
        assert_eq!(s.periods[0].buckets[4].seconds, 21600.);
        assert_eq!(s.current_streak, 3);
    }
    let cal = Calendar { offset: 19800 };
    let midnight = 86400 - 19800;
    let s = aggregate(
        [
            row(midnight - 1, 60., "completed"),
            row(midnight, 30., "completed"),
        ],
        &cal,
        midnight,
    );
    assert_eq!(s.periods[0].buckets[5].seconds, 60.);
    assert_eq!(s.periods[0].buckets[6].seconds, 30.);
}
#[test]
fn streak_today_yesterday_broken_and_longest() {
    for (now, current) in [(5, 3), (6, 3), (7, 0)] {
        let s = aggregate(
            [0, 1, 3, 4, 5].map(|d| row(d * 86400, 30., "completed")),
            &Calendar { offset: 0 },
            now * 86400,
        );
        assert_eq!(s.current_streak, current);
        assert_eq!(s.longest_streak, 3);
    }
}
#[test]
fn midnight_rollback_revisits_previous_day_without_breaking_streak() {
    struct MidnightFold;
    impl LocalCalendar for MidnightFold {
        fn date(&self, unix: i64) -> CivilDate {
            Calendar {
                offset: if unix >= 2 * 86400 + 1800 { -3600 } else { 0 },
            }
            .date(unix)
        }
    }
    let stamps = [0, 2 * 86400 + 900, 2 * 86400 + 1800, 2 * 86400 + 3600];
    assert_eq!(stamps.map(|t| MidnightFold.date(t).ordinal()), [0, 2, 1, 2]);
    let stats = aggregate(
        stamps.map(|t| row(t, 30., "completed")),
        &MidnightFold,
        2 * 86400 + 7200,
    );
    assert_eq!((stats.current_streak, stats.longest_streak), (3, 3));
}
#[test]
fn ranks_top_ten_and_artist_identity() {
    let ids: Vec<_> = (0..12).map(|i| format!("{i:011}")).collect();
    let mut agg = Aggregator::new(&Calendar { offset: 0 }, 1000);
    for (i, id) in ids.iter().enumerate() {
        let mut r = row(i as i64, 30. + i as f64, "completed");
        r.video_id = id;
        r.artist = if i % 2 == 0 { " ÉTOILE " } else { "étoile" };
        agg.push(r);
    }
    let mut r = row(20, 30., "completed");
    r.video_id = &ids[0];
    r.artist = "Spelling";
    r.artist_id = Some("UCid");
    agg.push(r);
    let mut r = row(21, 30., "completed");
    r.video_id = &ids[1];
    r.artist = "Latest";
    r.artist_id = Some("UCid");
    agg.push(r);
    let s = agg.finish();
    let p = &s.periods[3];
    assert_eq!(p.tracks.len(), 10);
    assert_eq!(p.tracks[0].track.video_id, ids[1]);
    assert_eq!(p.tracks[1].track.video_id, ids[0]);
    assert_eq!(p.tracks[2].track.video_id, ids[11]);
    assert_eq!(p.totals.artists, 2);
    assert_eq!(p.artists[0].name, "étoile");
    assert_eq!(p.artists[1].name, "Latest");
    let s = aggregate(
        [
            Record {
                video_id: "a",
                ..row(0, 30., "completed")
            },
            Record {
                video_id: "b",
                ..row(1, 30., "completed")
            },
        ],
        &Calendar { offset: 0 },
        1,
    );
    assert_eq!(s.periods[0].tracks[0].track.video_id, "b");
}
#[test]
fn two_hundred_thousand_records() {
    let ids: Vec<_> = (0..1000).map(|i| format!("{i:011}")).collect();
    let start = std::time::Instant::now();
    let s = aggregate(
        (0..200000).map(|i| Record {
            video_id: &ids[i % ids.len()],
            ..row(i as i64, 180., "completed")
        }),
        &Calendar { offset: 0 },
        200000,
    );
    let elapsed = start.elapsed();
    eprintln!("200k stats: {elapsed:?}");
    assert_eq!(s.periods[3].totals.plays, 200000);
    assert_eq!(s.periods[3].totals.songs, 1000);
    assert!(elapsed < std::time::Duration::from_secs(if cfg!(debug_assertions) { 15 } else { 1 }));
}
#[test]
fn civil_roundtrip_leap_year_and_negative_epoch() {
    for day in -30000..30000 {
        assert_eq!(CivilDate::from_ordinal(day).ordinal(), day);
    }
}

#[test]
fn empty_artist_ids_share_text_group_and_never_navigate() {
    let stats = aggregate(
        [Some(""), Some(" \t "), None]
            .into_iter()
            .enumerate()
            .map(|(i, id)| Record {
                artist_id: id,
                artist: if i == 0 { " ARTIST " } else { "Artist" },
                ..row(i as i64, 30., "completed")
            }),
        &Calendar { offset: 0 },
        3,
    );
    for p in &stats.periods {
        assert_eq!(p.totals.artists, 1);
        assert_eq!(p.artists[0].id, None);
        assert_eq!(p.artists[0].name, "Artist");
        assert_eq!(p.artists[0].count.plays, 3);
        assert_eq!(p.tracks[0].track.artists[0].id, None);
    }
}

#[test]
fn artist_id_and_text_namespaces_remain_distinct() {
    let s = aggregate(
        [
            Record {
                artist_id: Some("same"),
                artist: "Old spelling",
                ..row(0, 30., "completed")
            },
            Record {
                artist_id: None,
                artist: " SAME ",
                ..row(1, 30., "completed")
            },
            Record {
                artist_id: Some(" same "),
                artist: "Latest spelling",
                ..row(2, 30., "completed")
            },
        ],
        &Calendar { offset: 0 },
        2,
    );
    for p in &s.periods {
        assert_eq!(p.totals.artists, 2);
        assert_eq!(p.artists[0].id.as_deref(), Some("same"));
        assert_eq!(p.artists[0].name, "Latest spelling");
        assert_eq!(p.artists[0].count.plays, 2);
        assert_eq!(p.artists[1].id, None);
        assert_eq!(p.artists[1].name, "SAME");
        assert_eq!(p.artists[1].count.plays, 1);
    }
}

#[test]
fn top_ten_artist_cap_and_every_tie_break() {
    let ids: Vec<_> = (0..16).map(|i| format!("artist-{i:02}")).collect();
    let mut agg = Aggregator::new(&Calendar { offset: 0 }, 100);
    for id in &ids {
        agg.push(Record {
            artist_id: Some(id),
            ..row(0, 30., "completed")
        });
    }
    // Plays outrank seconds, which outrank recency, which outranks identity.
    agg.push(Record {
        artist_id: Some(&ids[15]),
        ..row(1, 0., "completed")
    });
    agg.push(Record {
        artist_id: Some(&ids[14]),
        ..row(2, 10., "stopped")
    });
    agg.push(Record {
        artist_id: Some(&ids[13]),
        ..row(3, 0., "stopped")
    });
    let s = agg.finish();
    for p in &s.periods {
        assert_eq!(p.totals.artists, 16);
        assert_eq!(p.artists.len(), 10);
        assert_eq!(
            p.artists
                .iter()
                .map(|a| a.id.as_deref().unwrap())
                .collect::<Vec<_>>(),
            [15, 14, 13, 0, 1, 2, 3, 4, 5, 6].map(|i| ids[i].as_str())
        );
    }
    let s = aggregate(
        ["Zulu", "Alpha"].map(|artist| Record {
            artist,
            ..row(0, 30., "completed")
        }),
        &Calendar { offset: 0 },
        0,
    );
    assert_eq!(
        s.periods[3]
            .artists
            .iter()
            .map(|a| a.name.as_str())
            .collect::<Vec<_>>(),
        ["Alpha", "Zulu"]
    );
}

#[test]
fn prior_year_day_and_week_labels_include_year() {
    let now = CivilDate {
        year: 2026,
        month: 1,
        day: 2,
    }
    .ordinal()
        * 86400;
    let s = aggregate([], &Calendar { offset: 0 }, now);
    assert_eq!(s.periods[0].buckets[0].label, "Sat 27 Dec 2025");
    assert_eq!(s.periods[0].buckets[6].label, "Fri 2 Jan");
    assert_eq!(
        s.periods[2].buckets.last().unwrap().label,
        "Week of Mon 29 Dec 2025"
    );
}

fn distinct_performance(
    records: usize,
    distinct: usize,
    distinct_artists: usize,
    spacing: i64,
    budget: std::time::Duration,
) {
    let ids: Vec<_> = (0..distinct).map(|i| format!("{i:011}")).collect();
    let artists: Vec<_> = (0..distinct_artists)
        .map(|i| format!("UC{i:022}"))
        .collect();
    let start = std::time::Instant::now();
    let s = aggregate(
        (0..records).map(|i| Record {
            video_id: &ids[i % distinct],
            title: "Synthetic",
            artist: "Synthetic artist",
            artist_id: (!artists.is_empty()).then(|| artists[i % artists.len()].as_str()),
            duration_s: Some(180.),
            ..row(i as i64 * spacing, 180., "completed")
        }),
        &Calendar { offset: 0 },
        records as i64 * spacing,
    );
    let elapsed = start.elapsed();
    eprintln!(
        "records={records} distinct={distinct} artists={} spacing={spacing}s elapsed={elapsed:?}",
        distinct_artists.max(1)
    );
    assert_eq!(s.periods[3].totals.songs, distinct);
    assert_eq!(s.periods[3].totals.artists, distinct_artists.max(1));
    assert_eq!(s.periods[3].totals.plays, records as u64);
    assert_eq!(s.periods[3].tracks.len(), 10);
    if records == 200000 && spacing == 180 {
        assert_eq!(
            s.periods.each_ref().map(|p| p.totals.plays),
            [3200, 14240, 175040, 200000]
        );
    }
    assert!(
        elapsed < budget,
        "aggregation took {elapsed:?}, budget {budget:?}"
    );
}

#[test]
fn many_distinct_tracks_smaller_debug_fixture() {
    distinct_performance(20000, 20000, 0, 180, std::time::Duration::from_secs(15));
}

#[test]
fn many_distinct_tracks_and_artists_smaller_debug_fixture() {
    distinct_performance(20000, 20000, 20000, 180, std::time::Duration::from_secs(15));
}

#[test]
#[ignore = "release performance: cargo test -p ytm-core --release release_performance -- --ignored --nocapture --test-threads=1"]
fn release_performance() {
    #[cfg(debug_assertions)]
    panic!("run with --release");
    #[cfg(not(debug_assertions))]
    for (distinct, artists, spacing) in [
        (1000, 0, 1),
        (200000, 0, 180),
        (200000, 200000, 180),
        (200000, 0, 1),
    ] {
        distinct_performance(
            200000,
            distinct,
            artists,
            spacing,
            std::time::Duration::from_millis(300),
        );
    }
}
