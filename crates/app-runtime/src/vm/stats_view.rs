use ytm_core::history::stats::Stats;
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub period: usize,
    pub ready: bool,
    pub empty: bool,
    pub notes: Vec<String>,
    pub can_export: bool,
    pub error: bool,
    pub tiles: Vec<(String, String)>,
    /// Secondary line under each headline tile (`tiles[..4]`); empty when there is nothing to say.
    pub details: Vec<String>,
    /// Share (0..=1) behind each tile that is a rate, aligned with `tiles`; drawn as a meter.
    pub meters: Vec<Option<f32>>,
    pub bars: Vec<(String, f32)>,
    pub labels: [String; 3],
    pub maximum: String,
    pub summary: String,
    pub recap: Option<Recap>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Recap {
    pub title: String,
    pub insight: String,
    pub songs: Vec<String>,
}

pub fn time(seconds: f64) -> String {
    let minutes = (seconds / 60.).floor() as u64;
    if seconds > 0. && seconds < 60. {
        "<1 min".into()
    } else if minutes < 60 {
        format!("{minutes} min")
    } else {
        format!("{} h {} min", minutes / 60, minutes % 60)
    }
}
pub fn quantity(n: u64, singular: &str, plural: &str) -> String {
    format!("{n} {}", if n == 1 { singular } else { plural })
}
fn rate(value: Option<f64>) -> String {
    value
        .map(|v| format!("{:.0} %", v * 100.))
        .unwrap_or_else(|| "—".into())
}
impl View {
    pub fn from_stats(stats: &Stats, period: usize, can_export: bool) -> Self {
        if stats.recording_since.is_none() {
            return Self {
                period,
                can_export,
                empty: true,
                ..Default::default()
            };
        }
        let p = stats.period(period);
        let t = &p.totals;
        let share = |n: u64| (t.plays > 0).then(|| n as f64 / t.plays as f64);
        let unit = match period {
            0 | 1 | 4 | 5 => "day",
            2 => "week",
            _ => "month",
        };
        let n = p.buckets.len();
        // A pooled "Before …" bar spans several months: count them for the average and keep it
        // out of "Busiest".
        let pooled = usize::from(p.pooled_months > 0);
        let units = n - pooled + p.pooled_months as usize;
        // Headline tiles (0..4) carry a caption; habit tiles (4..8) a meter.
        let mut tiles = vec![
            ("Listening time".into(), time(t.seconds)),
            (
                (if t.plays == 1 { "Play" } else { "Plays" }).into(),
                t.plays.to_string(),
            ),
            (
                "Songs · Artists".into(),
                format!("{} · {}", t.songs, t.artists),
            ),
            (
                "Streak".into(),
                quantity(stats.current_streak, "day", "days"),
            ),
            ("Played to the end".into(), rate(t.completion_rate())),
            ("Skipped".into(), rate(t.skip_rate())),
            (
                (if t.first == 1 {
                    "First listen"
                } else {
                    "First listens"
                })
                .into(),
                t.first.to_string(),
            ),
            (
                (if t.repeats == 1 { "Repeat" } else { "Repeats" }).into(),
                t.repeats.to_string(),
            ),
        ];
        let mut details = vec![
            if units > 0 && t.seconds > 0. {
                format!("{} a {unit} on average", time(t.seconds / units as f64))
            } else {
                String::new()
            },
            t.completion_rate()
                .map(|r| format!("{} played to the end", rate(Some(r))))
                .unwrap_or_default(),
            format!(
                "{} heard for the first time",
                quantity(t.first, "song", "songs")
            ),
            format!("Longest {}", quantity(stats.longest_streak, "day", "days")),
        ];
        let recap = p.month.map(|month| {
            let days = p.buckets.iter().filter(|b| b.seconds > 0.).count();
            tiles[3] = ("Listening days".into(), days.to_string());
            details[3] = format!("Out of {n} {}", if n == 1 { "day" } else { "days" });
            let insight = match (p.tracks.first(), p.artists.first()) {
                (Some(song), Some(artist)) => format!(
                    "Your top artist was {} ({}). Your most played song was {} ({}).",
                    if artist.name.is_empty() { "Unknown artist" } else { &artist.name },
                    quantity(artist.count.plays, "play", "plays"),
                    song.track.title,
                    quantity(song.count.plays, "play", "plays")
                ),
                _ => "No qualifying plays in this period. Finish a song or listen for at least 30 seconds to count a play.".into(),
            };
            Recap {
                title: format!("Your {} recap{}", month.month_label(), if period == 4 { " so far" } else { "" }),
                insight,
                songs: p.tracks.iter().map(|t| t.track.video_id.clone()).collect(),
            }
        });
        let mut meters = vec![None; 4];
        meters.extend(
            [
                t.completion_rate(),
                t.skip_rate(),
                share(t.first),
                share(t.repeats),
            ]
            .map(|r| r.map(|r| r.clamp(0., 1.) as f32)),
        );
        let maximum = p.buckets.iter().map(|b| b.seconds).fold(0., f64::max);
        let labels = if n > 0 {
            [
                p.buckets[0].label.clone(),
                p.buckets[n / 2].label.clone(),
                p.buckets[n - 1].label.clone(),
            ]
        } else {
            Default::default()
        };
        let summary = p.buckets[pooled..]
            .iter()
            .max_by(|a, b| a.seconds.total_cmp(&b.seconds))
            .filter(|b| b.seconds > 0.)
            .map(|b| format!("Busiest {unit}: {}: {}", b.label, time(b.seconds)))
            .or_else(|| {
                // Only the pooled bar has time: report it as what it is.
                p.buckets[..pooled]
                    .iter()
                    .find(|b| b.seconds > 0.)
                    .map(|b| format!("{}: {}", b.label, time(b.seconds)))
            })
            .unwrap_or_else(|| "No listening time in this period".into());
        Self {
            period,
            ready: true,
            empty: false,
            notes: vec![format!(
                "Stats since {}; plays before that weren't recorded",
                stats.recording_since.unwrap().iso()
            )],
            can_export,
            error: false,
            tiles,
            details,
            meters,
            bars: p
                .buckets
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    let span = if i < pooled {
                        format!(" ({})", quantity(p.pooled_months.into(), "month", "months"))
                    } else {
                        String::new()
                    };
                    (
                        format!("{}{span}: {}", b.label, time(b.seconds)),
                        if maximum > 0. {
                            (b.seconds / maximum) as f32
                        } else {
                            0.
                        },
                    )
                })
                .collect(),
            labels,
            maximum: time(maximum),
            summary,
            recap,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ytm_core::history::stats::{CivilDate, LocalCalendar, Record, aggregate};
    #[test]
    fn durations_and_quantities_at_boundaries() {
        for (seconds, expected) in [
            (0., "0 min"),
            (1., "<1 min"),
            (40., "<1 min"),
            (59., "<1 min"),
            (60., "1 min"),
            (3599., "59 min"),
            (3600., "1 h 0 min"),
            (3660., "1 h 1 min"),
        ] {
            assert_eq!(time(seconds), expected);
        }
        assert_eq!(quantity(0, "play", "plays"), "0 plays");
        assert_eq!(quantity(1, "play", "plays"), "1 play");
        assert_eq!(quantity(2, "day", "days"), "2 days");
    }
    #[test]
    fn view_formats_tiles_bars_year_labels_and_streaks() {
        struct Utc;
        impl LocalCalendar for Utc {
            fn date(&self, t: i64) -> CivilDate {
                CivilDate::from_ordinal(t.div_euclid(86400))
            }
        }
        let now = CivilDate {
            year: 2026,
            month: 1,
            day: 1,
        }
        .ordinal()
            * 86400;
        let stats = aggregate(
            [Record {
                video_id: "a",
                title: "Song",
                artist: "Artist",
                artist_id: None,
                album: None,
                duration_s: None,
                started_at: now - 86400,
                played_s: 40.,
                outcome: "completed",
            }],
            &Utc,
            now,
        );
        let view = View::from_stats(&stats, 0, true);
        assert!(
            view.tiles
                .contains(&("Listening time".into(), "<1 min".into()))
        );
        assert_eq!(view.details[0], "<1 min a day on average");
        assert_eq!(view.details[1], "100 % played to the end");
        assert_eq!(view.details[2], "1 song heard for the first time");
        assert!(view.tiles.contains(&("Play".into(), "1".into())));
        assert_eq!(view.maximum, "<1 min");
        assert!(
            view.bars
                .iter()
                .any(|(s, _)| s == "Wed 31 Dec 2025: <1 min")
        );
        assert!(view.labels[0].ends_with("2025"));
        assert!(view.summary.contains("Wed 31 Dec 2025: <1 min"));
        let december = View::from_stats(&stats, 5, true);
        assert_eq!(december.bars.len(), 31);
        let recap = december.recap.unwrap();
        assert_eq!(recap.title, "Your Dec 2025 recap");
        assert!(recap.insight.contains("Artist (1 play)"));
        assert_eq!(recap.songs, ["a"]);
        let january = View::from_stats(&stats, 4, true);
        assert_eq!(january.bars.len(), 1);
        assert!(january.recap.unwrap().songs.is_empty());
        assert!(view.recap.is_none());
        // The streak is not tied to the period, so every range shows it.
        for period in 0..4 {
            let view = View::from_stats(&stats, period, true);
            assert!(view.tiles.contains(&("Streak".into(), "1 day".into())));
            assert_eq!(view.details[3], "Longest 1 day");
        }
    }
    #[test]
    fn recaps_use_local_leap_month_boundaries_and_keep_first_listens_global() {
        struct Local;
        impl LocalCalendar for Local {
            fn date(&self, t: i64) -> CivilDate {
                CivilDate::from_ordinal((t + 3600).div_euclid(86400))
            }
        }
        let march = CivilDate {
            year: 2024,
            month: 3,
            day: 1,
        }
        .ordinal()
            * 86400
            - 3600;
        let record = |id, started_at| Record {
            video_id: id,
            title: id,
            artist: "Artist",
            artist_id: None,
            album: None,
            duration_s: None,
            started_at,
            played_s: 30.,
            outcome: "completed",
        };
        let stats = aggregate(
            [
                record("outside", march - 29 * 86400 - 1),
                record("first", march - 29 * 86400),
                record("last", march - 2),
                record("first", march - 1),
                record("first", march),
            ],
            &Local,
            march,
        );
        assert_eq!(stats.recaps[1].buckets.len(), 29);
        assert_eq!(stats.recaps[1].totals.plays, 3);
        assert_eq!(stats.periods[1].totals.plays, 4);
        assert_eq!(stats.recaps[0].totals.repeats, 1);
        let feb = View::from_stats(&stats, 5, false);
        assert_eq!(feb.tiles[3], ("Listening days".into(), "2".into()));
        assert_eq!(feb.recap.unwrap().songs, ["first", "last"]);
    }

    #[test]
    fn each_range_counts_only_its_plays_and_meters_follow_rates() {
        struct Utc;
        impl LocalCalendar for Utc {
            fn date(&self, t: i64) -> CivilDate {
                CivilDate::from_ordinal(t.div_euclid(86400))
            }
        }
        let now = CivilDate {
            year: 2026,
            month: 6,
            day: 15,
        }
        .ordinal()
            * 86400
            + 43200;
        let record = |id, days_ago: i64, outcome| Record {
            video_id: id,
            title: id,
            artist: "Artist",
            artist_id: None,
            album: None,
            duration_s: Some(200.),
            started_at: now - days_ago * 86400,
            played_s: 200.,
            outcome,
        };
        let stats = aggregate(
            [
                record("w", 2, "completed"),
                record("m", 20, "completed"),
                record("y", 200, "skipped"),
                record("a", 600, "completed"),
            ],
            &Utc,
            now,
        );
        for (period, plays) in ["1", "2", "3", "4"].into_iter().enumerate() {
            let view = View::from_stats(&stats, period, true);
            let tile = |name: &str| {
                view.tiles
                    .iter()
                    .find(|(label, _)| label.starts_with(name))
                    .map(|(_, value)| value.clone())
            };
            assert_eq!(tile("Play").as_deref(), Some(plays), "period {period}");
            assert_eq!(view.meters.len(), view.tiles.len());
            assert_eq!(view.meters[..4], [None; 4]);
            assert!(
                view.meters[4..8]
                    .iter()
                    .all(|m| m.is_some_and(|m| (0. ..=1.).contains(&m)))
            );
            assert_eq!(view.tiles.len(), 8);
            assert_eq!(view.details.len(), 4);
            // Four distinct songs, each heard once: all first listens, no repeats.
            assert_eq!(tile("First listen").as_deref(), Some(plays));
            assert_eq!(tile("Repeat").as_deref(), Some("0"));
        }
        // All time: 3 completed out of 4 → 75 % completion meter.
        let all = View::from_stats(&stats, 3, true);
        assert!(
            (all.meters[4].unwrap() - 0.75).abs() < 1e-6,
            "{:?}",
            all.meters
        );
        assert!(
            View::from_stats(&Stats::default(), 0, true)
                .meters
                .is_empty()
        );
    }
    /// VR-R1-004: ten years of history pool the oldest months into one bar; the average uses
    /// the real month span and "Busiest" never names the pooled bar.
    #[test]
    fn all_time_average_spans_real_months_and_busiest_skips_the_pooled_bar() {
        struct Utc;
        impl LocalCalendar for Utc {
            fn date(&self, t: i64) -> CivilDate {
                CivilDate::from_ordinal(t.div_euclid(86400))
            }
        }
        let at = |year, month| {
            CivilDate {
                year,
                month,
                day: 15,
            }
            .ordinal()
                * 86400
                + 43200
        };
        let now = at(2026, 6);
        let record = |started_at, hours: f64| Record {
            video_id: "a",
            title: "Song",
            artist: "Artist",
            artist_id: None,
            album: None,
            duration_s: None,
            started_at,
            played_s: hours * 3600.,
            outcome: "completed",
        };
        // Jul 2016 … Jun 2026 = 120 months; 120 h in all, 100 h of it before the cutoff
        // (5 h plays: one play counts at most 6 h).
        let stats = aggregate(
            std::iter::repeat_n(at(2016, 7), 20)
                .chain(std::iter::repeat_n(at(2024, 3), 3))
                .chain([at(2026, 6)])
                .map(|t| record(t, 5.)),
            &Utc,
            now,
        );
        assert_eq!(stats.periods[3].pooled_months, 120 - 59);
        let view = View::from_stats(&stats, 3, true);
        assert_eq!(view.details[0], "1 h 0 min a month on average");
        assert_eq!(view.summary, "Busiest month: Mar 2024: 15 h 0 min");
        assert!(view.bars[0].0.starts_with("Before "), "{:?}", view.bars[0]);
        assert!(view.bars[0].0.contains("(61 months)"), "{:?}", view.bars[0]);
        assert_eq!(view.bars.len(), 60);
        // Short history: no pooling, one bucket per month.
        let recent = aggregate([record(at(2026, 4), 3.)], &Utc, now);
        assert_eq!(recent.periods[3].pooled_months, 0);
        let view = View::from_stats(&recent, 3, true);
        assert_eq!(view.details[0], "1 h 0 min a month on average");
        // Only pooled time: say what the bar is, not "Busiest".
        let old = aggregate([record(at(2018, 1), 2.)], &Utc, now);
        assert!(
            View::from_stats(&old, 3, true)
                .summary
                .starts_with("Before "),
        );
    }
}
