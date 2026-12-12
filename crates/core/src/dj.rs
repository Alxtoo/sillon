//! Pure, bounded, seeded Smart DJ planner over the local library index.
use crate::{
    discovery::DiscoverySignals, history::library::IndexedTrack, models::Track, smart::Stats,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::atomic::{AtomicBool, Ordering},
};
#[path = "dj_spacing.rs"]
mod spacing;
pub use spacing::minimum_repeats;

/// Balanced feasibility: an excess bucket must be used before another separator.
pub fn spacing_dominant(priority: usize, remaining: usize) -> bool {
    minimum_repeats(priority / 2, remaining, true, !priority.is_multiple_of(2)) > 0
}

pub fn artist_key(track: &Track) -> Option<String> {
    let artist = track.artists.first()?;
    artist.id.clone().or_else(|| {
        let name = artist.name.trim().to_lowercase();
        (!name.is_empty()).then_some(name)
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Skipped {
    Include,
    #[default]
    Fewer,
    Exclude,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Knobs {
    pub discovery: u8,
    pub second_half_discovery: Option<u8>,
    pub spacing: u8,
    pub skipped: Skipped,
    pub prefer_liked: bool,
    pub preferred_tags: Vec<String>,
    pub tag_pool: bool,
    pub pool_tags: Vec<String>,
}
impl Default for Knobs {
    fn default() -> Self {
        Self {
            discovery: 2,
            second_half_discovery: None,
            spacing: 4,
            skipped: Skipped::Fewer,
            prefer_liked: true,
            preferred_tags: vec![],
            tag_pool: false,
            pool_tags: vec![],
        }
    }
}
impl Knobs {
    pub fn normalize(&mut self) {
        self.discovery = self.discovery.min(4);
        self.second_half_discovery = self.second_half_discovery.map(|v| v.min(4));
        if ![2, 4, 8].contains(&self.spacing) {
            self.spacing = 4;
        }
        for tags in [&mut self.preferred_tags, &mut self.pool_tags] {
            let mut seen = HashSet::new();
            tags.retain_mut(|tag| {
                *tag = tag.trim().to_lowercase();
                !tag.is_empty() && !tag.chars().any(char::is_control) && seen.insert(tag.clone())
            });
            tags.truncate(3);
        }
    }
}
#[derive(Clone, Debug, Default)]
pub struct Signals {
    /// Remaining time after previously queued DJ picks, before preview locks.
    pub target_s: Option<u32>,
    pub discovery: DiscoverySignals,
    pub stats: HashMap<String, Stats>,
    pub excluded: HashSet<String>,
    /// Matching video IDs and their deterministic display tag for the reason.
    pub boosted: HashMap<String, String>,
    pub history_enabled: bool,
    /// Includes account plays outside the indexed candidate universe.
    pub has_plays: bool,
    pub locked: BTreeMap<usize, Planned>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planned {
    pub track: Track,
    pub reason: String,
}
pub const UNKNOWN_DURATION_S: u32 = 180;

pub fn estimated_seconds(duration: Option<u32>) -> u32 {
    duration.filter(|&s| s > 0).unwrap_or(UNKNOWN_DURATION_S)
}

// Each bit identifies one of the first 64 viable weighted candidates. Keep a shortest
// selection for each attainable second so a long tail of short tracks cannot exceed the cap.
fn timed_selection(durations: &[u32], target: u32, slots: usize) -> u64 {
    let target = target.min(3600) as usize;
    let mut reachable = vec![None; 2 * target + 1];
    reachable[0] = Some(0u64);
    for (i, &duration) in durations.iter().enumerate() {
        let duration = duration as usize;
        for sum in (duration..reachable.len()).rev() {
            if let Some(previous) = reachable[sum - duration]
                && (previous.count_ones() as usize) < slots
                && reachable[sum].is_none_or(|old| old.count_ones() > previous.count_ones() + 1)
            {
                reachable[sum] = Some(previous | (1 << i));
            }
        }
        if let Some(exact) = reachable[target] {
            return exact;
        }
    }
    reachable
        .into_iter()
        .enumerate()
        .filter_map(|(sum, selection)| selection.map(|mask| (sum.abs_diff(target), mask)))
        .min_by_key(|&(distance, _)| distance)
        .unwrap()
        .1
}

fn skip_rate(s: Stats) -> f64 {
    s.skips as f64 / s.plays.saturating_add(s.skips).max(1) as f64
}
pub fn weight(row: &IndexedTrack, signals: &Signals, knobs: &Knobs) -> f64 {
    let id = &row.metadata.video_id;
    let stats = signals.stats.get(id).copied().unwrap_or_default();
    let familiar = (1. + (stats.plays as f64).ln_1p()).min(8.);
    let t = f64::from(knobs.discovery.min(4)) / 4.;
    let mut w = (1. - t) * familiar + t * signals.discovery.weight(id);
    if knobs.skipped == Skipped::Fewer {
        w *= (1. - skip_rate(stats)).max(0.2);
    }
    if knobs.prefer_liked && row.liked {
        w *= 1.5;
    }
    if signals.boosted.contains_key(id) {
        w *= 1.5;
    }
    w
}
fn reason(row: &IndexedTrack, signals: &Signals, knobs: &Knobs, has_plays: bool) -> String {
    if !signals.history_enabled {
        return "From your library".into();
    }
    if let Some(tag) = signals.boosted.get(&row.metadata.video_id) {
        return format!("Tagged: {tag}").chars().take(60).collect();
    }
    if !has_plays {
        return if row.liked {
            "Liked"
        } else if row.in_library_songs || !row.playlists.is_empty() {
            "From your library"
        } else {
            "Not played yet"
        }
        .into();
    }
    let stats = signals
        .stats
        .get(&row.metadata.video_id)
        .copied()
        .unwrap_or_default();
    let age = stats
        .last_played
        .map(|t| signals.discovery.as_of.saturating_sub(t).max(0) / 86400);
    let main = if knobs.discovery < 2 && stats.plays > 1 {
        "Often played".to_owned()
    } else if let Some(days) = age.filter(|d| *d > 60) {
        format!("Haven't heard in {} months", days / 30)
    } else if stats.plays <= 1 {
        "Rarely played".into()
    } else {
        "From your library".into()
    };
    if knobs.prefer_liked && row.liked {
        format!("{main} · Liked")
    } else {
        main
    }
}
fn random(seed: u64, id: &str) -> f64 {
    let mut x = seed ^ 0xcbf2_9ce4_8422_2325;
    for b in id.bytes() {
        x = (x ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    ((x >> 11) as f64 + 1.) / ((1u64 << 53) as f64 + 1.)
}
pub fn plan(
    pool: &[IndexedTrack],
    signals: &Signals,
    knobs: &Knobs,
    seed: u64,
    history_tail: &[String],
    n: usize,
) -> Vec<Planned> {
    plan_cancellable(
        pool,
        signals,
        knobs,
        seed,
        history_tail,
        n,
        &AtomicBool::new(false),
    )
}

/// Weighted exponential priorities, then Balanced-style feasibility before preference.
/// At most 25k candidates and 20 picks; relax to the best feasible spacing.
pub fn plan_cancellable(
    pool: &[IndexedTrack],
    signals: &Signals,
    knobs: &Knobs,
    seed: u64,
    history_tail: &[String],
    n: usize,
    cancel: &AtomicBool,
) -> Vec<Planned> {
    let mut seen = HashSet::new();
    let has_plays = signals.has_plays || signals.stats.values().any(|s| s.plays > 0);
    let reserved: HashSet<_> = signals
        .locked
        .values()
        .map(|p| p.track.video_id.as_str())
        .collect();
    let mut candidates = Vec::new();
    for row in pool.iter().take(25_000) {
        if cancel.load(Ordering::Relaxed) {
            return vec![];
        }
        let id = &row.metadata.video_id;
        let stats = signals.stats.get(id).copied().unwrap_or_default();
        if signals.excluded.contains(id)
            || reserved.contains(id.as_str())
            || !seen.insert(id)
            || (knobs.skipped == Skipped::Exclude && stats.skips >= 2 && skip_rate(stats) >= 0.5)
        {
            continue;
        }
        let key = row.metadata.artists.first().and_then(|a| {
            a.id.clone().or_else(|| {
                let name = a.name.trim().to_lowercase();
                (!name.is_empty()).then_some(name)
            })
        });
        candidates.push((
            row,
            key,
            -random(seed, id).ln() / weight(row, signals, knobs),
        ));
    }
    candidates.sort_unstable_by(|a, b| {
        a.2.total_cmp(&b.2)
            .then(a.0.metadata.video_id.cmp(&b.0.metadata.video_id))
    });
    let mut locks: Vec<_> = signals
        .locked
        .iter()
        .filter(|(slot, p)| {
            let stats = signals
                .stats
                .get(&p.track.video_id)
                .copied()
                .unwrap_or_default();
            **slot < n.min(20)
                && !signals.excluded.contains(&p.track.video_id)
                && !(knobs.skipped == Skipped::Exclude
                    && stats.skips >= 2
                    && skip_rate(stats) >= 0.5)
        })
        .map(|(slot, p)| {
            let mut p = p.clone();
            if let Some(row) = pool
                .iter()
                .take(25_000)
                .find(|r| r.metadata.video_id == p.track.video_id)
            {
                p.track = row.metadata.track();
                p.reason = reason(row, signals, knobs, has_plays);
            } else if !signals.history_enabled {
                p.reason = "From your library".into();
            } else if !has_plays {
                p.reason = "Not played yet".into();
            }
            (*slot, p)
        })
        .collect();
    if let Some(target) = signals.target_s {
        let free = locks.iter().fold(target, |s, (_, p)| {
            s.saturating_sub(estimated_seconds(p.track.duration_s))
        });
        candidates.retain(|(row, _, _)| {
            estimated_seconds(row.metadata.duration_s) <= free.saturating_mul(2)
        });
        candidates.truncate(64);
        let durations: Vec<_> = candidates
            .iter()
            .map(|(row, _, _)| estimated_seconds(row.metadata.duration_s))
            .collect();
        let mut selected = timed_selection(&durations, free, n.min(20) - locks.len());
        candidates.retain(|_| {
            let keep = selected & 1 != 0;
            selected >>= 1;
            keep
        });
    }
    let len = n.min(20).min(candidates.len() + locks.len());
    let lock_count = locks.len();
    for (i, (slot, _)) in locks.iter_mut().enumerate() {
        // Exhaustion compacts only unreachable slots, preserving lock order.
        *slot = (*slot).min(len - (lock_count - i));
    }
    let mut groups = HashMap::new();
    let mut keys = Vec::new();
    let mut buckets = Vec::new();
    let mut group = |key: Option<String>, id: &str| {
        let index = groups.len();
        *groups
            .entry((key.is_some(), key.clone().unwrap_or_else(|| id.into())))
            .or_insert_with(|| {
                keys.push(key);
                buckets.push(spacing::Bucket {
                    count: 0,
                    ready: 0,
                    locks: 0,
                });
                index
            })
    };
    let candidate_groups: Vec<_> = candidates
        .iter()
        .map(|(r, key, _)| group(key.clone(), &r.metadata.video_id))
        .collect();
    let lock_groups: Vec<_> = locks
        .iter()
        .map(|(_, p)| group(artist_key(&p.track), &p.track.video_id))
        .collect();
    for &g in &candidate_groups {
        buckets[g].count += 1;
    }
    for ((slot, _), &g) in locks.iter().zip(&lock_groups) {
        buckets[g].locks |= 1 << slot;
    }
    let mut selected = None;
    // Use the largest feasible cooldown; if even adjacency is impossible, spend
    // the minimum repeats permitted by Balanced's excess-artist lower bound.
    for gap in (1..=usize::from(knobs.spacing.clamp(1, 8))).rev() {
        for (b, key) in buckets.iter_mut().zip(&keys) {
            b.ready = key
                .as_ref()
                .and_then(|k| history_tail.iter().rev().take(8).position(|a| a == k))
                .map_or(0, |distance| gap.saturating_sub(distance));
        }
        let mut feasibility = spacing::Feasibility::new(gap, cancel);
        let max_repeats = if gap == 1 { len } else { 0 };
        for repeats in 0..=max_repeats {
            if feasibility.possible(&buckets, len, repeats) {
                selected = Some((feasibility, repeats));
                break;
            }
            if cancel.load(Ordering::Relaxed) {
                return vec![];
            }
        }
        if selected.is_some() {
            break;
        }
    }
    let Some((mut feasibility, mut repeats)) = selected else {
        return vec![];
    };
    let mut second_knobs = knobs.clone();
    second_knobs.discovery = knobs.second_half_discovery.unwrap_or(knobs.discovery);
    let mut second_order: Vec<_> = (0..candidates.len()).collect();
    if knobs.second_half_discovery.is_some() {
        let priorities: Vec<_> = candidates
            .iter()
            .map(|(row, _, _)| {
                -random(seed, &row.metadata.video_id).ln() / weight(row, signals, &second_knobs)
            })
            .collect();
        second_order.sort_unstable_by(|&a, &b| {
            priorities[a].total_cmp(&priorities[b]).then(
                candidates[a]
                    .0
                    .metadata
                    .video_id
                    .cmp(&candidates[b].0.metadata.video_id),
            )
        });
    }
    let first_order: Vec<_> = (0..candidates.len()).collect();
    let mut used = vec![false; candidates.len()];
    let mut out = Vec::with_capacity(len);
    for slot in 0..len {
        if cancel.load(Ordering::Relaxed) {
            return vec![];
        }
        let second_half = slot >= len.div_ceil(2);
        let active_knobs = if second_half { &second_knobs } else { knobs };
        if let Some((i, (_, p))) = locks.iter().enumerate().find(|(_, (s, _))| *s == slot) {
            repeats -= feasibility.advance(&mut buckets, lock_groups[i]);
            let mut p = p.clone();
            if let Some(row) = pool
                .iter()
                .take(25_000)
                .find(|r| r.metadata.video_id == p.track.video_id)
            {
                p.reason = reason(row, signals, active_knobs, has_plays);
            }
            out.push(p);
            continue;
        }
        let mut tried = HashSet::new();
        let order = if second_half {
            &second_order
        } else {
            &first_order
        };
        for &i in order {
            let row = candidates[i].0;
            let g = candidate_groups[i];
            if used[i] || !tried.insert(g) || (buckets[g].ready > 0 && repeats == 0) {
                continue;
            }
            let mut next = buckets.clone();
            let cost = feasibility.advance(&mut next, g);
            if feasibility.possible(&next, len - slot - 1, repeats - cost) {
                repeats -= cost;
                buckets = next;
                used[i] = true;
                out.push(Planned {
                    track: row.metadata.track(),
                    reason: reason(row, signals, active_knobs, has_plays),
                });
                break;
            }
            if cancel.load(Ordering::Relaxed) {
                return vec![];
            }
        }
    }
    if cancel.load(Ordering::Relaxed) {
        vec![]
    } else {
        out
    }
}

#[cfg(test)]
#[path = "dj_tests.rs"]
mod tests;
