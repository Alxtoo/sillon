//! Account-free synthetic shuffle diagnostics. Dispatched before paths or logging are initialized.
use std::collections::HashMap;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use std::sync::Arc;
use ytm_core::models::{ArtistRef, Track};
use ytm_player::{DiscoveryPlay, DiscoverySignals};
use ytm_player::{Queue, QueueItem, ShuffleMode, queue::artist_key};

#[derive(Debug, PartialEq)]
struct Metrics {
    adjacent_artists: usize,
    min_duplicate_gap: Option<usize>,
    median_duplicate_gap: Option<f64>,
    users_before_suggestions: bool,
}

// Gaps are index distances between successive copies (adjacent copies have gap 1).
fn metrics(items: &[QueueItem]) -> Metrics {
    let mut last = HashMap::new();
    let mut gaps = Vec::new();
    let mut adjacent_artists = 0;
    let mut previous = None;
    let mut saw_suggestion = false;
    let mut users_before_suggestions = true;
    for (index, item) in items.iter().enumerate() {
        let artist = artist_key(&item.track);
        adjacent_artists += usize::from(artist.is_some() && artist == previous);
        previous = artist;
        if let Some(prior) = last.insert(&item.track.video_id, index) {
            gaps.push(index - prior);
        }
        if item.suggested {
            saw_suggestion = true;
        } else if saw_suggestion {
            users_before_suggestions = false;
        }
    }
    gaps.sort_unstable();
    Metrics {
        adjacent_artists,
        min_duplicate_gap: gaps.first().copied(),
        median_duplicate_gap: (!gaps.is_empty())
            .then(|| (gaps[(gaps.len() - 1) / 2] as f64 + gaps[gaps.len() / 2] as f64) / 2.),
        users_before_suggestions,
    }
}

struct Options {
    mode: ShuffleMode,
    seed: u64,
    tracks: usize,
    artists: usize,
    dupes: usize,
    suggested: usize,
    show: usize,
    synthetic_signals: bool,
}

impl Options {
    fn parse(args: &[&str]) -> Result<Self> {
        let mut options = Self {
            mode: ShuffleMode::Balanced,
            seed: 1,
            tracks: 200,
            artists: 12,
            dupes: 6,
            suggested: 20,
            show: 20,
            synthetic_signals: false,
        };
        for pair in args.chunks(2) {
            let [flag, value] = pair else {
                bail!("every shuffle-sim option needs a value")
            };
            match *flag {
                "--mode" => {
                    if !matches!(*value, "random" | "balanced" | "discovery") {
                        bail!("mode must be random, balanced or discovery")
                    }
                    options.mode = ShuffleMode::from_id(value);
                }
                "--signals" => {
                    options.synthetic_signals = match *value {
                        "synthetic" => true,
                        "none" => false,
                        _ => bail!("signals must be synthetic or none"),
                    };
                }
                "--seed" => {
                    options.seed = value.parse().context("seed must be an unsigned integer")?
                }
                "--tracks" => {
                    options.tracks = value
                        .parse()
                        .context("tracks must be an unsigned integer")?
                }
                "--artists" => {
                    options.artists = value
                        .parse()
                        .context("artists must be an unsigned integer")?
                }
                "--dupes" => {
                    options.dupes = value.parse().context("dupes must be an unsigned integer")?
                }
                "--suggested" => {
                    options.suggested = value
                        .parse()
                        .context("suggested must be an unsigned integer")?
                }
                "--show" => {
                    options.show = value.parse().context("show must be an unsigned integer")?
                }
                _ => bail!("unknown shuffle-sim option: {flag}"),
            }
        }
        if options.artists == 0 {
            bail!("artists must be greater than zero")
        }
        if options.dupes > options.tracks.saturating_sub(1) {
            bail!("dupes must leave at least one original user track")
        }
        if options
            .tracks
            .checked_add(options.suggested)
            .is_none_or(|n| n > 1_000_000)
        {
            bail!("synthetic queues are limited to 1000000 items")
        }
        Ok(options)
    }
}

fn synthetic(id: usize, artists: usize) -> Track {
    // One artist owns roughly a third of the originals; the rest share the remainder.
    let artist = if artists == 1 || id.is_multiple_of(3) {
        0
    } else {
        1 + id % (artists - 1)
    };
    Track {
        video_id: format!("synthetic-{id}"),
        title: format!("Synthetic track {id}"),
        artists: vec![ArtistRef {
            id: Some(format!("artist-{artist}")),
            name: format!("Artist {artist}"),
        }],
        album: None,
        duration_s: None,
        thumbnail: None,
    }
}

pub fn run(args: &[&str]) -> Result<()> {
    let options = Options::parse(args)?;
    let mut queue = Queue::new(options.seed);
    queue.set_shuffle_mode(options.mode);
    let originals = options.tracks - options.dupes;
    queue.play_now(
        (0..options.tracks)
            .map(|i| synthetic(if i < originals { i } else { 0 }, options.artists))
            .collect(),
        0,
    );
    queue.append_suggestions(
        (options.tracks..options.tracks + options.suggested)
            .map(|i| synthetic(i, options.artists))
            .collect(),
    );
    let signals = Arc::new(if options.synthetic_signals {
        synthetic_signals(options.tracks + options.suggested)
    } else {
        DiscoverySignals::default()
    });
    queue.set_discovery_signals(signals.clone());
    let started = Instant::now();
    queue.shuffle();
    let elapsed = started.elapsed();
    for (i, item) in queue.items().iter().take(options.show).enumerate() {
        println!(
            "{i}: artist={} id={} suggested={}",
            item.track.artists[0].name, item.track.video_id, item.suggested
        );
    }
    let result = metrics(queue.items());
    println!(
        "mode={} adjacent_same_artist={} min_duplicate_gap={} median_duplicate_gap={} users_before_suggestions={} elapsed_ms={:.3}",
        options.mode.id(),
        result.adjacent_artists,
        result
            .min_duplicate_gap
            .map_or_else(|| "n/a".into(), |n| n.to_string()),
        result
            .median_duplicate_gap
            .map_or_else(|| "n/a".into(), |n| n.to_string()),
        result.users_before_suggestions,
        elapsed.as_secs_f64() * 1000.
    );
    if options.mode == ShuffleMode::Discovery {
        println!("{}", familiarity_metrics(queue.items(), &signals));
    }
    Ok(())
}

// Even IDs are never played; odd IDs have 1000 recent plays. Entirely synthetic.
fn synthetic_signals(count: usize) -> DiscoverySignals {
    DiscoverySignals::new(
        (0..count)
            .filter(|i| i % 2 == 1)
            .map(|i| {
                (
                    format!("synthetic-{i}"),
                    DiscoveryPlay {
                        plays: 1000,
                        last_played: 1_000_000,
                    },
                )
            })
            .collect(),
        1_000_000,
    )
}
fn familiarity_metrics(items: &[QueueItem], signals: &DiscoverySignals) -> String {
    let mut sums = [0usize; 2];
    let mut counts = [0usize; 2];
    for (pos, item) in items.iter().enumerate() {
        let group = usize::from(signals.get(&item.track.video_id).is_some());
        sums[group] += pos;
        counts[group] += 1;
    }
    let mean = |i| {
        if counts[i] == 0 {
            "n/a".to_owned()
        } else {
            format!("{:.3}", sums[i] as f64 / counts[i] as f64)
        }
    };
    format!(
        "never_played_mean_position={} often_played_mean_position={}",
        mean(0),
        mean(1)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metrics_measure_known_gaps_artist_pairs_and_suggestion_order() {
        let empty = metrics(&[]);
        assert_eq!(
            empty,
            Metrics {
                adjacent_artists: 0,
                min_duplicate_gap: None,
                median_duplicate_gap: None,
                users_before_suggestions: true
            }
        );
        let mut q = Queue::new(0);
        q.add(
            [0, 3, 0, 1, 2, 0]
                .into_iter()
                .map(|i| synthetic(i, 3))
                .collect(),
        );
        q.append_suggestions(vec![synthetic(9, 3)]);
        assert_eq!(
            metrics(q.items()),
            Metrics {
                adjacent_artists: 3,
                min_duplicate_gap: Some(2),
                median_duplicate_gap: Some(2.5),
                users_before_suggestions: true
            }
        );
        q.move_item(6, 0);
        assert!(!metrics(q.items()).users_before_suggestions);
        let mut items = q.items().to_vec();
        for item in &mut items {
            item.track.artists.clear();
        }
        assert_eq!(metrics(&items).adjacent_artists, 0);
    }

    #[test]
    fn discovery_options_synthetic_signals_and_output() {
        let opts = Options::parse(&["--mode", "discovery", "--signals", "synthetic"]).unwrap();
        assert_eq!(opts.mode, ShuffleMode::Discovery);
        assert!(opts.synthetic_signals);
        assert!(Options::parse(&["--signals", "real"]).is_err());
        let signals = synthetic_signals(4);
        let mut q = Queue::new(1);
        q.add((0..4).map(|i| synthetic(i, 2)).collect());
        assert_eq!(
            familiarity_metrics(q.items(), &signals),
            "never_played_mean_position=1.000 often_played_mean_position=2.000"
        );
        assert_eq!(signals, synthetic_signals(4));
    }

    #[test]
    fn options_validate_before_creating_a_queue() {
        assert_eq!(Options::parse(&[]).unwrap().mode, ShuffleMode::Balanced);
        let o = Options::parse(&[
            "--mode",
            "random",
            "--seed",
            "99",
            "--tracks",
            "50",
            "--artists",
            "4",
            "--dupes",
            "3",
            "--suggested",
            "8",
            "--show",
            "0",
        ])
        .unwrap();
        assert_eq!(
            (
                o.mode,
                o.seed,
                o.tracks,
                o.artists,
                o.dupes,
                o.suggested,
                o.show
            ),
            (ShuffleMode::Random, 99, 50, 4, 3, 8, 0)
        );
        for args in [
            &["--mode", "future"][..],
            &["--seed"],
            &["--artists", "0"],
            &["--tracks", "-1"],
            &["--dupes", "200"],
            &["--tracks", "1000001"],
            &["--oops", "2"],
        ] {
            assert!(Options::parse(args).is_err(), "{args:?}");
        }
        assert!(Options::parse(&["--tracks", "0", "--dupes", "0", "--suggested", "0"]).is_ok());
    }
}
