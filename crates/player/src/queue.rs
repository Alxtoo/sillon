//! The play queue: pure logic, no I/O (spec §5.3).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use crate::DiscoverySignals;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use ytm_core::models::Track;

/// Autoplay radio kicks in when this many or fewer tracks follow the current one.
pub const RADIO_THRESHOLD: usize = 2;
pub const SNAPSHOT_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShuffleMode {
    Random,
    #[default]
    Balanced,
    Discovery,
}

impl ShuffleMode {
    pub fn id(self) -> &'static str {
        match self {
            Self::Random => "random",
            Self::Balanced => "balanced",
            Self::Discovery => "discovery",
        }
    }

    pub fn from_id(id: &str) -> Self {
        match id {
            "random" => Self::Random,
            "discovery" => Self::Discovery,
            _ => Self::Balanced,
        }
    }
}

pub use ytm_core::dj::artist_key;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueItem {
    /// Unique within the queue and stable across moves and shuffles.
    pub entry: u64,
    pub track: Track,
    /// Added by autoplay radio, not by the user.
    pub suggested: bool,
    #[serde(default)]
    pub dj: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Advance {
    /// The current track ended by itself.
    Natural,
    /// The user asked for the next track.
    Skip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Removed {
    NotFound,
    /// The current track was removed; the one after it (if any) is now current.
    Current,
    Other,
}

/// What is persisted between launches. Track metadata only: never stream URLs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueueSnapshot {
    pub version: u32,
    pub items: Vec<QueueItem>,
    pub current: Option<usize>,
    pub repeat: Repeat,
    pub unshuffled: Option<Vec<u64>>,
    pub next_entry: u64,
    pub position_s: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid queue snapshot: {0}")]
pub struct SnapshotError(pub &'static str);

#[derive(Debug, Clone)]
pub struct Queue {
    items: Vec<QueueItem>,
    current: Option<usize>,
    repeat: Repeat,
    /// The entry order from before shuffling; `Some` while shuffled.
    unshuffled: Option<Vec<u64>>,
    next_entry: u64,
    rng: u64,
    shuffle_mode: ShuffleMode,
    discovery: Arc<DiscoverySignals>,
}

impl Queue {
    pub fn new(seed: u64) -> Self {
        Self {
            items: Vec::new(),
            current: None,
            repeat: Repeat::Off,
            unshuffled: None,
            next_entry: 1,
            rng: seed,
            shuffle_mode: ShuffleMode::default(),
            discovery: Arc::default(),
        }
    }

    pub fn items(&self) -> &[QueueItem] {
        &self.items
    }

    pub fn current_index(&self) -> Option<usize> {
        self.current
    }

    pub fn current(&self) -> Option<&QueueItem> {
        self.current.map(|i| &self.items[i])
    }

    pub fn position_of(&self, entry: u64) -> Option<usize> {
        self.items.iter().position(|i| i.entry == entry)
    }

    pub fn repeat(&self) -> Repeat {
        self.repeat
    }

    pub fn set_repeat(&mut self, repeat: Repeat) {
        self.repeat = repeat;
    }

    pub fn is_shuffled(&self) -> bool {
        self.unshuffled.is_some()
    }

    pub fn shuffle_mode(&self) -> ShuffleMode {
        self.shuffle_mode
    }

    pub fn set_shuffle_mode(&mut self, mode: ShuffleMode) {
        self.shuffle_mode = mode;
    }

    pub(crate) fn discovery_signals(&self) -> Arc<DiscoverySignals> {
        self.discovery.clone()
    }

    /// Updating familiarity never changes queue order or snapshot state.
    pub fn set_discovery_signals(&mut self, signals: Arc<DiscoverySignals>) {
        self.discovery = signals;
    }

    fn wrap(&mut self, tracks: Vec<Track>, suggested: bool) -> Vec<QueueItem> {
        tracks
            .into_iter()
            .map(|track| {
                let entry = self.next_entry;
                self.next_entry = self
                    .next_entry
                    .checked_add(1)
                    .expect("queue entry counter exhausted");
                QueueItem {
                    entry,
                    track,
                    suggested,
                    dj: false,
                }
            })
            .collect()
    }

    fn current_entry(&self) -> Option<u64> {
        self.current().map(|i| i.entry)
    }

    fn refocus(&mut self, entry: Option<u64>) {
        self.current = entry.and_then(|e| self.position_of(e));
    }

    /// Replaces the queue and makes `tracks[start]` (clamped) current.
    pub fn play_now(&mut self, tracks: Vec<Track>, start: usize) -> Option<&QueueItem> {
        self.items = self.wrap(tracks, false);
        self.unshuffled = None;
        self.current = (!self.items.is_empty()).then(|| start.min(self.items.len() - 1));
        self.current()
    }

    /// Inserts right after the current track (at the front when nothing is current).
    pub fn play_next(&mut self, tracks: Vec<Track>) {
        let at = self.current.map_or(0, |c| c + 1);
        let anchor = self.current_entry();
        let new = self.wrap(tracks, false);
        if let Some(order) = &mut self.unshuffled {
            let pos = anchor
                .and_then(|a| order.iter().position(|&e| e == a))
                .map_or(0, |p| p + 1);
            order.splice(pos..pos, new.iter().map(|i| i.entry));
        }
        self.items.splice(at..at, new);
    }

    /// Appends after the user's upcoming tracks but before radio suggestions.
    pub fn add(&mut self, tracks: Vec<Track>) {
        let anchor = self.current_entry();
        let from = self.current.map_or(0, |c| c + 1).min(self.items.len());
        let at = self.items[from..]
            .iter()
            .position(|i| i.suggested || i.dj)
            .map_or(self.items.len(), |p| from + p);
        let suggested: HashSet<u64> = self
            .items
            .iter()
            .filter(|i| i.suggested || i.dj)
            .map(|i| i.entry)
            .collect();
        let new = self.wrap(tracks, false);
        if let Some(order) = &mut self.unshuffled {
            let from = anchor
                .and_then(|a| order.iter().position(|&e| e == a))
                .map_or(0, |p| p + 1);
            let pos = order[from..]
                .iter()
                .position(|e| suggested.contains(e))
                .map_or(order.len(), |p| from + p);
            order.splice(pos..pos, new.iter().map(|i| i.entry));
        }
        self.items.splice(at..at, new);
    }

    /// Moves the item at `from` to index `to`; the current track stays current.
    pub fn move_item(&mut self, from: usize, to: usize) -> bool {
        if from >= self.items.len() || to >= self.items.len() {
            return false;
        }
        let current = self.current_entry();
        let item = self.items.remove(from);
        self.items.insert(to, item);
        self.refocus(current);
        true
    }

    pub fn remove(&mut self, entry: u64) -> Removed {
        let Some(idx) = self.position_of(entry) else {
            return Removed::NotFound;
        };
        self.items.remove(idx);
        if let Some(order) = &mut self.unshuffled {
            order.retain(|&e| e != entry);
        }
        match self.current {
            Some(c) if c == idx => {
                self.current = (idx < self.items.len()).then_some(idx);
                Removed::Current
            }
            Some(c) if c > idx => {
                self.current = Some(c - 1);
                Removed::Other
            }
            _ => Removed::Other,
        }
    }

    /// Explicit DJ takeover preserves the played prefix, current track and queued DJ picks.
    pub fn remove_upcoming_non_dj(&mut self) {
        let from = self.current.map_or(0, |c| c + 1);
        let removed: HashSet<_> = self.items[from..]
            .iter()
            .filter(|i| !i.dj)
            .map(|i| i.entry)
            .collect();
        self.items.retain(|i| !removed.contains(&i.entry));
        if let Some(order) = &mut self.unshuffled {
            order.retain(|e| !removed.contains(e));
        }
    }

    /// Keeps only the current track.
    pub fn clear(&mut self) {
        match self.current() {
            Some(item) => {
                self.items = vec![item.clone()];
                self.current = Some(0);
            }
            None => self.items.clear(),
        }
        if self.unshuffled.is_some() {
            self.unshuffled = Some(self.items.iter().map(|i| i.entry).collect());
        }
    }

    /// Current track first, everything else ordered by the configured policy.
    pub fn shuffle(&mut self) {
        if self.unshuffled.is_some() {
            return;
        }
        self.unshuffled = Some(self.items.iter().map(|i| i.entry).collect());
        let current = self.current.map(|c| self.items.remove(c));
        let mut rest = std::mem::take(&mut self.items);
        match self.shuffle_mode {
            ShuffleMode::Random => {
                if rest.iter().any(|i| i.dj) {
                    let (mut user, mut suggested): (Vec<_>, Vec<_>) =
                        rest.into_iter().partition(|i| !i.dj && !i.suggested);
                    randomize(&mut user, &mut self.rng);
                    randomize(&mut suggested, &mut self.rng);
                    rest = user.into_iter().chain(suggested).collect();
                } else {
                    randomize(&mut rest, &mut self.rng);
                }
            }
            ShuffleMode::Balanced | ShuffleMode::Discovery => {
                let (user, suggested) = rest
                    .into_iter()
                    .partition(|i: &QueueItem| !i.suggested && !i.dj);
                let discovery = (self.shuffle_mode == ShuffleMode::Discovery
                    && !self.discovery.is_empty())
                .then_some(self.discovery.as_ref());
                let user = balance(user, current.as_ref(), &mut self.rng, discovery);
                let suggested = balance(suggested, None, &mut self.rng, discovery);
                rest = user.into_iter().chain(suggested).collect();
            }
        }
        self.current = current.as_ref().map(|_| 0);
        self.items = current.into_iter().chain(rest).collect();
    }

    pub fn unshuffle(&mut self) {
        let Some(order) = self.unshuffled.take() else {
            return;
        };
        let current = self.current_entry();
        let rank: HashMap<u64, usize> = order.iter().enumerate().map(|(i, &e)| (e, i)).collect();
        self.items
            .sort_by_key(|i| rank.get(&i.entry).copied().unwrap_or(usize::MAX));
        self.refocus(current);
    }

    /// What a natural end of the current track leads to (used for prefetch).
    pub fn peek_next(&self) -> Option<&QueueItem> {
        let c = self.current?;
        match self.repeat {
            Repeat::One => self.items.get(c),
            Repeat::All => self.items.get((c + 1) % self.items.len()),
            Repeat::Off => self.items.get(c + 1),
        }
    }

    /// Moves to the next track. Returns `None` (current unchanged) at the end of a non-repeating queue.
    pub fn advance(&mut self, how: Advance) -> Option<&QueueItem> {
        let c = self.current?;
        let next = match (how, self.repeat) {
            (Advance::Natural, Repeat::One) => Some(c),
            (_, Repeat::All) | (Advance::Skip, Repeat::One) => Some((c + 1) % self.items.len()),
            (_, Repeat::Off) => (c + 1 < self.items.len()).then_some(c + 1),
        };
        self.current = Some(next?);
        self.current()
    }

    pub fn previous(&mut self) -> Option<&QueueItem> {
        let c = self.current?;
        let p = if c > 0 {
            c - 1
        } else if self.repeat == Repeat::All {
            self.items.len() - 1
        } else {
            return None;
        };
        self.current = Some(p);
        self.current()
    }

    pub fn jump_to(&mut self, entry: u64) -> Option<&QueueItem> {
        self.current = Some(self.position_of(entry)?);
        self.current()
    }

    pub fn upcoming_len(&self) -> usize {
        self.current.map_or(0, |c| self.items.len() - c - 1)
    }

    pub fn needs_radio(&self) -> bool {
        self.repeat == Repeat::Off
            && self.current.is_some()
            && self.upcoming_len() <= RADIO_THRESHOLD
    }

    /// The radio is seeded from the last track in the queue.
    pub fn radio_seed(&self) -> Option<&str> {
        self.items.last().map(|i| i.track.video_id.as_str())
    }

    /// Appends radio picks, skipping any video already in the queue. Returns how many were added.
    pub fn append_suggestions(&mut self, tracks: Vec<Track>) -> usize {
        let mut known: HashSet<String> = self
            .items
            .iter()
            .map(|i| i.track.video_id.clone())
            .collect();
        let fresh: Vec<Track> = tracks
            .into_iter()
            .filter(|t| known.insert(t.video_id.clone()))
            .collect();
        let new = self.wrap(fresh, true);
        if let Some(order) = &mut self.unshuffled {
            order.extend(new.iter().map(|i| i.entry));
        }
        let added = new.len();
        self.items.extend(new);
        added
    }

    /// DJ planning never reorders existing entries, even when shuffle is active.
    pub fn append_dj(&mut self, tracks: Vec<Track>) -> usize {
        let start = self.items.len();
        let added = self.append_suggestions(tracks);
        for item in &mut self.items[start..] {
            item.suggested = false;
            item.dj = true;
        }
        added
    }

    pub fn stop_dj(&mut self) {
        for item in &mut self.items {
            item.dj = false;
        }
    }

    /// Restore only the edited order. Keep the live ID allocator, radio arrivals and playback.
    pub(crate) fn undo_edit(&mut self, before: QueueSnapshot) {
        let known: HashSet<_> = before.items.iter().map(|i| &i.track.video_id).collect();
        let fresh: Vec<_> = self
            .items
            .drain(..)
            .filter(|i| {
                i.suggested && i.entry >= before.next_entry && !known.contains(&i.track.video_id)
            })
            .collect();
        self.items = before.items;
        self.current = before.current;
        self.unshuffled = before.unshuffled;
        if let Some(order) = &mut self.unshuffled {
            order.extend(fresh.iter().map(|i| i.entry));
        }
        self.items.extend(fresh);
    }

    pub fn snapshot(&self, position_s: f64) -> QueueSnapshot {
        QueueSnapshot {
            version: SNAPSHOT_VERSION,
            items: self.items.clone(),
            current: self.current,
            repeat: self.repeat,
            unshuffled: self.unshuffled.clone(),
            next_entry: self.next_entry,
            position_s,
        }
    }

    pub fn restore(s: QueueSnapshot, seed: u64) -> Result<Self, SnapshotError> {
        if s.version != SNAPSHOT_VERSION {
            return Err(SnapshotError("unknown version"));
        }
        if s.current.is_some_and(|c| c >= s.items.len()) {
            return Err(SnapshotError("current out of range"));
        }
        if !(s.position_s.is_finite() && s.position_s >= 0.0) {
            return Err(SnapshotError("bad position"));
        }
        if s.next_entry > u64::MAX / 2 {
            return Err(SnapshotError("entry counter out of range"));
        }
        let entries: HashSet<u64> = s.items.iter().map(|i| i.entry).collect();
        if entries.len() != s.items.len() || entries.iter().any(|&e| e >= s.next_entry) {
            return Err(SnapshotError("bad entry ids"));
        }
        if let Some(order) = &s.unshuffled {
            let set: HashSet<u64> = order.iter().copied().collect();
            if set != entries || order.len() != entries.len() {
                return Err(SnapshotError("shuffle order does not match items"));
            }
        }
        Ok(Self {
            items: s.items,
            current: s.current,
            repeat: s.repeat,
            unshuffled: s.unshuffled,
            next_entry: s.next_entry,
            rng: seed,
            shuffle_mode: ShuffleMode::default(),
            discovery: Arc::default(),
        })
    }
}

fn randomize<T>(items: &mut [T], rng: &mut u64) {
    for i in (1..items.len()).rev() {
        let j = (splitmix64(rng) % (i as u64 + 1)) as usize;
        items.swap(i, j);
    }
}

/// Remaining-count sampling in O(log k), with reversible exclusions for one choice.
struct Weights {
    counts: Vec<usize>,
    tree: Vec<usize>,
    total: usize,
}

impl Weights {
    fn new(counts: Vec<usize>) -> Self {
        let mut weights = Self {
            tree: vec![0; counts.len() + 1],
            total: 0,
            counts: vec![0; counts.len()],
        };
        for (index, count) in counts.into_iter().enumerate() {
            weights.set(index, count);
        }
        weights
    }

    fn set(&mut self, index: usize, count: usize) {
        let old = std::mem::replace(&mut self.counts[index], count);
        self.total = self.total - old + count;
        let mut i = index + 1;
        while i < self.tree.len() {
            self.tree[i] = self.tree[i] - old + count;
            i += i.isolate_lowest_one();
        }
    }

    fn pick(&self, total: usize, rng: &mut u64) -> usize {
        let mut rank = (splitmix64(rng) % total as u64) as usize;
        let mut index = 0;
        let mut step = self.counts.len().next_power_of_two();
        while step > 0 {
            let next = index + step;
            if next < self.tree.len() && self.tree[next] <= rank {
                rank -= self.tree[next];
                index = next;
            }
            step /= 2;
        }
        index
    }
}

struct VideoBucket {
    items: Vec<QueueItem>,
    artist: usize,
    tie: u64,
    ready: usize,
    unit_weight: usize,
    slot: usize,
}

impl VideoBucket {
    fn priority(&self, index: usize) -> (usize, u64, usize) {
        (self.items.len(), self.tie, index)
    }
}

struct ArtistPool {
    known: bool,
    weight: usize,
    video_indices: Vec<usize>,
    available_weights: Option<Weights>,
    count: usize,
    position: usize,
    gap: usize,
    available: BTreeSet<(usize, u64, usize)>,
    waiting: BTreeSet<(usize, usize)>,
}

// Missing metadata uses its video_id bucket, disjoint from every real artist key.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SpacingKey {
    Artist(usize),
    Video(usize),
}

impl ArtistPool {
    fn release(&mut self, videos: &[VideoBucket]) {
        while let Some(&(ready, video)) = self.waiting.first() {
            if ready > self.position {
                break;
            }
            self.waiting.pop_first();
            self.available.insert(videos[video].priority(video));
            if let Some(weights) = &mut self.available_weights {
                let bucket = &videos[video];
                weights.set(bucket.slot, bucket.items.len() * bucket.unit_weight);
            }
        }
    }

    fn pick(&mut self, excluded: Option<usize>, videos: &[VideoBucket], rng: &mut u64) -> usize {
        if let Some(weights) = &mut self.available_weights {
            let blocked = excluded
                .filter(|&v| self.video_indices.get(videos[v].slot) == Some(&v))
                .map(|v| (videos[v].slot, weights.counts[videos[v].slot]));
            if let Some((slot, _)) = blocked {
                weights.set(slot, 0);
            }
            let chosen =
                (weights.total > 0).then(|| self.video_indices[weights.pick(weights.total, rng)]);
            if let Some((slot, weight)) = blocked {
                weights.set(slot, weight);
            }
            if let Some(video) = chosen {
                return video;
            }
        }
        self.available
            .iter()
            .rev()
            .map(|&(_, _, video)| video)
            .find(|&video| Some(video) != excluded)
            .or_else(|| {
                self.waiting
                    .iter()
                    .map(|&(_, video)| video)
                    .find(|&video| Some(video) != excluded)
            })
            .expect("selected artist has an eligible video")
    }
}

fn balance(
    items: Vec<QueueItem>,
    current: Option<&QueueItem>,
    rng: &mut u64,
    discovery: Option<&DiscoverySignals>,
) -> Vec<QueueItem> {
    let len = items.len();
    // Reversal pairs positions i and len-1-i; an anchor becomes a terminal constraint.
    // Discovery deliberately has a direction: reversing would cancel its early-position bias.
    // Empty signals take the exact Balanced path, including all PRNG draws.
    let reverse = splitmix64(rng) & 1 != 0 && discovery.is_none();
    let mut groups: BTreeMap<_, BTreeMap<_, Vec<QueueItem>>> = BTreeMap::new();
    for item in items {
        groups
            .entry(artist_key(&item.track))
            .or_default()
            .entry(item.track.video_id.clone())
            .or_default()
            .push(item);
    }
    let current_key = current.and_then(|i| artist_key(&i.track));
    let current_video = current.map(|i| i.track.video_id.as_str());
    let mut previous_key = None;
    let mut previous_video = None;
    let mut artists = Vec::new();
    let mut videos = Vec::new();
    let mut artist_max = BTreeSet::new();
    let mut video_max = BTreeSet::new();
    for (key, group) in groups {
        let index = artists.len();
        let count = group.values().map(Vec::len).sum::<usize>();
        let max = group.values().map(Vec::len).max().unwrap();
        let gap = (count / max).max(2);
        let mut pool = ArtistPool {
            known: key.is_some(),
            weight: 0,
            video_indices: Vec::new(),
            available_weights: None,
            count,
            position: 0,
            gap,
            available: BTreeSet::new(),
            waiting: BTreeSet::new(),
        };
        if key.is_some() && key == current_key {
            previous_key = Some(SpacingKey::Artist(index));
        }
        if pool.known {
            artist_max.insert((count, SpacingKey::Artist(index)));
        }
        for (id, mut items) in group {
            randomize(&mut items, rng);
            let video = videos.len();
            let anchored = current_video == Some(id.as_str());
            if anchored && key == current_key {
                previous_video = Some(video);
                if key.is_none() && current_key.is_none() {
                    previous_key = Some(SpacingKey::Video(video));
                }
            }
            // Fixed-point weights reuse the integer Fenwick sampler with < 1e-6 error.
            let unit_weight =
                discovery.map_or(1, |s| (s.weight(&id) * 1_000_000.).round() as usize);
            let bucket = VideoBucket {
                unit_weight,
                slot: pool.video_indices.len(),
                items,
                artist: index,
                tie: splitmix64(rng),
                ready: if anchored && !reverse { gap - 1 } else { 0 },
            };
            video_max.insert((bucket.items.len(), video));
            if !pool.known {
                artist_max.insert((bucket.items.len(), SpacingKey::Video(video)));
            }
            if anchored && !reverse {
                pool.waiting.insert((bucket.ready, video));
            } else {
                pool.available.insert(bucket.priority(video));
            }
            pool.weight += bucket.items.len() * bucket.unit_weight;
            pool.video_indices.push(video);
            videos.push(bucket);
        }
        if discovery.is_some() {
            pool.available_weights = Some(Weights::new(
                pool.video_indices
                    .iter()
                    .map(|&v| {
                        let b = &videos[v];
                        if b.ready == 0 {
                            b.items.len() * b.unit_weight
                        } else {
                            0
                        }
                    })
                    .collect(),
            ));
        }
        artists.push(pool);
    }
    let terminal_key = if reverse { previous_key.take() } else { None };
    let terminal_video = if reverse { previous_video.take() } else { None };
    let artist_priority = |count, key| 2 * count + usize::from(terminal_key == Some(key));
    let video_priority = |count, video| 2 * count + usize::from(terminal_video == Some(video));
    artist_max = artist_max
        .into_iter()
        .map(|(count, key)| (artist_priority(count, key), key))
        .collect();
    video_max = video_max
        .into_iter()
        .map(|(count, video)| (video_priority(count, video), video))
        .collect();
    let mut weights = Weights::new(artists.iter().map(|a| a.weight).collect());
    let mut result = Vec::with_capacity(len);
    for remaining in (1..=len).rev() {
        let dominant = artist_max
            .last()
            .copied()
            .filter(|&(priority, _)| ytm_core::dj::spacing_dominant(priority, remaining))
            .map(|(_, key)| key);
        // The minimum is max(0, 2*count - remaining - 1 + [previous=key] + [terminal=key]).
        // Only the excess key can spend repeats; every other key must separate it.
        let forced = dominant.filter(|&key| previous_key != Some(key));
        let forced_artist = match forced {
            Some(SpacingKey::Artist(a)) => Some(a),
            _ => None,
        };
        let excluded_artist = match previous_key.filter(|&key| dominant != Some(key)) {
            Some(SpacingKey::Artist(a)) => Some(a),
            _ => None,
        };
        let eligible = |a| forced_artist.is_none_or(|f| f == a) && excluded_artist != Some(a);
        // With consistent metadata a forced video belongs to the forced/allowed artist.
        // shortcut: conflicting metadata gets best-effort video spacing; reconcile it before requiring more.
        let forced_video = match forced {
            Some(SpacingKey::Video(v)) => Some(v),
            _ => video_max
                .last()
                .copied()
                .filter(|&(priority, v)| {
                    ytm_core::dj::spacing_dominant(priority, remaining)
                        && previous_video != Some(v)
                        && eligible(videos[v].artist)
                })
                .map(|(_, v)| v),
        };

        let video = if let Some(v) = forced_video {
            v
        } else {
            let blocked = previous_video.filter(|&v| {
                eligible(videos[v].artist)
                    && !videos[v].items.is_empty()
                    && video_priority(videos[v].items.len(), v) <= remaining
            });
            let mut total = weights.total;
            if let Some(a) = excluded_artist {
                total -= artists[a].weight;
                weights.set(a, 0);
            }
            if let Some(v) = blocked {
                let a = videos[v].artist;
                weights.set(
                    a,
                    artists[a].weight - videos[v].items.len() * videos[v].unit_weight,
                );
                total -= videos[v].items.len() * videos[v].unit_weight;
            }
            let can_avoid = forced_artist.map_or(total > 0, |a| weights.counts[a] > 0);
            if !can_avoid && let Some(v) = blocked {
                let a = videos[v].artist;
                weights.set(a, artists[a].weight);
                total += videos[v].items.len() * videos[v].unit_weight;
            }
            let a = forced_artist.unwrap_or_else(|| weights.pick(total, rng));
            if let Some(a) = excluded_artist {
                weights.set(a, artists[a].weight);
            }
            if let Some(v) = blocked {
                weights.set(videos[v].artist, artists[videos[v].artist].weight);
            }
            artists[a].release(&videos);
            artists[a].pick(blocked.filter(|_| can_avoid), &videos, rng)
        };
        let bucket = &mut videos[video];
        let a = bucket.artist;
        let pool = &mut artists[a];
        pool.available.remove(&bucket.priority(video));
        pool.waiting.remove(&(bucket.ready, video));
        video_max.remove(&(video_priority(bucket.items.len(), video), video));
        let key = if pool.known {
            SpacingKey::Artist(a)
        } else {
            SpacingKey::Video(video)
        };
        artist_max.remove(&(
            artist_priority(
                if pool.known {
                    pool.count
                } else {
                    bucket.items.len()
                },
                key,
            ),
            key,
        ));
        result.push(bucket.items.pop().unwrap());
        pool.count -= 1;
        pool.weight -= bucket.unit_weight;
        weights.set(a, pool.weight);
        if let Some(weights) = &mut pool.available_weights {
            weights.set(bucket.slot, 0);
        }
        if pool.known && pool.count > 0 {
            artist_max.insert((artist_priority(pool.count, key), key));
        }
        if !bucket.items.is_empty() {
            video_max.insert((video_priority(bucket.items.len(), video), video));
            if !pool.known {
                artist_max.insert((artist_priority(bucket.items.len(), key), key));
            }
            bucket.ready = pool.position + pool.gap;
            pool.waiting.insert((bucket.ready, video));
        }
        pool.position += 1;
        previous_key = Some(key);
        previous_video = Some(video);
    }
    if reverse {
        result.reverse();
    }
    result
}

/// Small deterministic PRNG for shuffling (no extra dependency).
fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: &str) -> Track {
        Track {
            video_id: id.to_string(),
            title: format!("Title {id}"),
            artists: vec![],
            album: None,
            duration_s: Some(200),
            thumbnail: None,
        }
    }

    fn ids(q: &Queue) -> Vec<&str> {
        q.items()
            .iter()
            .map(|i| i.track.video_id.as_str())
            .collect()
    }

    fn cur(q: &Queue) -> Option<&str> {
        q.current().map(|i| i.track.video_id.as_str())
    }

    fn queue(list: &[&str], start: usize) -> Queue {
        let mut q = Queue::new(7);
        q.set_shuffle_mode(ShuffleMode::Random);
        q.play_now(list.iter().map(|id| t(id)).collect(), start);
        q
    }

    #[test]
    fn play_now_replaces_and_clamps_start() {
        let mut q = queue(&["a", "b"], 0);
        q.play_now(vec![t("x"), t("y")], 9);
        assert_eq!(ids(&q), ["x", "y"]);
        assert_eq!(cur(&q), Some("y"));
        q.play_now(vec![], 0);
        assert_eq!(cur(&q), None);
    }

    #[test]
    fn entries_are_unique_and_stable() {
        let mut q = queue(&["a", "b"], 0);
        q.add(vec![t("a")]);
        let entries: Vec<u64> = q.items().iter().map(|i| i.entry).collect();
        assert_eq!(entries.len(), 3);
        assert_eq!(
            entries
                .iter()
                .copied()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            3
        );
        let original = q.items().to_vec();
        assert!(q.move_item(2, 0));
        for item in &original {
            assert_eq!(&q.items()[q.position_of(item.entry).unwrap()], item);
        }
        q.shuffle();
        for item in original {
            assert_eq!(&q.items()[q.position_of(item.entry).unwrap()], &item);
        }
    }

    #[test]
    fn play_next_goes_right_after_current() {
        let mut q = queue(&["a", "b", "c"], 1);
        q.play_next(vec![t("x"), t("y")]);
        assert_eq!(ids(&q), ["a", "b", "x", "y", "c"]);
        assert_eq!(cur(&q), Some("b"));
    }

    #[test]
    fn add_goes_before_suggestions() {
        let mut q = queue(&["a", "b"], 0);
        q.append_suggestions(vec![t("s1"), t("s2")]);
        q.add(vec![t("x")]);
        assert_eq!(ids(&q), ["a", "b", "x", "s1", "s2"]);
        assert!(!q.items()[2].suggested);
        assert!(q.items()[3].suggested);
    }

    #[test]
    fn move_keeps_the_current_track_current() {
        let mut q = queue(&["a", "b", "c", "d"], 1);
        assert!(q.move_item(3, 0));
        assert_eq!(ids(&q), ["d", "a", "b", "c"]);
        assert_eq!(cur(&q), Some("b"));
        assert!(!q.move_item(0, 9));
    }

    #[test]
    fn remove_upcoming_current_and_last() {
        let mut q = queue(&["a", "b", "c"], 1);
        let c = q.items()[2].entry;
        assert_eq!(q.remove(c), Removed::Other);
        assert_eq!(cur(&q), Some("b"));
        let b = q.items()[1].entry;
        assert_eq!(q.remove(b), Removed::Current);
        assert_eq!(cur(&q), None, "b was last; nothing follows");
        let mut q = queue(&["a", "b", "c"], 0);
        let a = q.items()[0].entry;
        assert_eq!(q.remove(a), Removed::Current);
        assert_eq!(cur(&q), Some("b"));
        assert_eq!(q.remove(999), Removed::NotFound);
    }

    #[test]
    fn remove_before_current_shifts_index() {
        let mut q = queue(&["a", "b", "c"], 2);
        let a = q.items()[0].entry;
        assert_eq!(q.remove(a), Removed::Other);
        assert_eq!(cur(&q), Some("c"));
    }

    #[test]
    fn clear_keeps_only_current() {
        let mut q = queue(&["a", "b", "c"], 1);
        q.clear();
        assert_eq!(ids(&q), ["b"]);
        assert_eq!(cur(&q), Some("b"));
    }

    #[test]
    fn shuffle_puts_current_first_and_unshuffle_restores() {
        let list: Vec<String> = (0..20).map(|i| format!("t{i}")).collect();
        let refs: Vec<&str> = list.iter().map(String::as_str).collect();
        let mut q = queue(&refs, 5);
        q.shuffle();
        assert!(q.is_shuffled());
        assert_eq!(cur(&q), Some("t5"));
        assert_eq!(q.current_index(), Some(0));
        let unshuffled_rest: Vec<&str> = refs.iter().copied().filter(|s| *s != "t5").collect();
        assert_ne!(
            ids(&q)[1..],
            unshuffled_rest[..],
            "order should change with 19 items"
        );
        let mut sorted = ids(&q).iter().map(|s| s.to_string()).collect::<Vec<_>>();
        sorted.sort();
        let mut expected = list.clone();
        expected.sort();
        assert_eq!(sorted, expected, "same items");
        q.unshuffle();
        assert!(!q.is_shuffled());
        assert_eq!(ids(&q), refs);
        assert_eq!(cur(&q), Some("t5"));
    }

    #[test]
    fn items_added_while_shuffled_keep_their_place_after_unshuffle() {
        let mut q = queue(&["a", "b", "c"], 0);
        q.shuffle();
        q.play_next(vec![t("x")]);
        q.add(vec![t("y")]);
        q.unshuffle();
        assert_eq!(ids(&q), ["a", "x", "b", "c", "y"]);
    }

    #[test]
    fn same_seed_same_shuffle() {
        let mut a = queue(&["a", "b", "c", "d", "e", "f"], 0);
        let mut b = queue(&["a", "b", "c", "d", "e", "f"], 0);
        a.shuffle();
        b.shuffle();
        assert_eq!(ids(&a), ids(&b));
    }

    #[test]
    fn random_keeps_the_original_seeded_fisher_yates_order() {
        let mut q = queue(&["a", "b", "c", "d", "e", "f"], 0);
        q.shuffle();
        assert_eq!(ids(&q), ["a", "f", "c", "e", "b", "d"]);
    }

    #[test]
    fn advance_respects_repeat_modes() {
        let mut q = queue(&["a", "b"], 1);
        assert!(q.advance(Advance::Natural).is_none(), "repeat off ends");
        assert_eq!(cur(&q), Some("b"), "current unchanged when nothing follows");
        q.set_repeat(Repeat::All);
        assert_eq!(
            q.advance(Advance::Natural)
                .map(|i| i.track.video_id.as_str()),
            Some("a")
        );
        q.set_repeat(Repeat::One);
        assert_eq!(
            q.advance(Advance::Natural)
                .map(|i| i.track.video_id.as_str()),
            Some("a")
        );
        assert_eq!(
            q.advance(Advance::Skip).map(|i| i.track.video_id.as_str()),
            Some("b")
        );
    }

    #[test]
    fn peek_matches_natural_advance() {
        for repeat in [Repeat::Off, Repeat::All, Repeat::One] {
            for start in 0..3 {
                let mut q = queue(&["a", "b", "c"], start);
                q.set_repeat(repeat);
                let peeked = q.peek_next().map(|i| i.entry);
                let advanced = q.advance(Advance::Natural).map(|i| i.entry);
                assert_eq!(peeked, advanced, "{repeat:?} from {start}");
            }
        }
    }

    #[test]
    fn previous_and_jump() {
        let mut q = queue(&["a", "b", "c"], 0);
        assert!(q.previous().is_none());
        q.set_repeat(Repeat::All);
        assert_eq!(q.previous().map(|i| i.track.video_id.as_str()), Some("c"));
        let a = q.items()[0].entry;
        assert_eq!(q.jump_to(a).map(|i| i.track.video_id.as_str()), Some("a"));
        assert!(q.jump_to(999).is_none());
    }

    #[test]
    fn radio_threshold_and_seed() {
        let mut q = queue(&["a", "b", "c", "d"], 0);
        assert_eq!(q.upcoming_len(), 3);
        assert!(!q.needs_radio());
        q.advance(Advance::Skip);
        assert!(q.needs_radio());
        assert_eq!(q.radio_seed(), Some("d"));
        q.set_repeat(Repeat::All);
        assert!(!q.needs_radio(), "repeat all never runs out");
        assert!(!Queue::new(1).needs_radio(), "nothing playing");
    }

    #[test]
    fn suggestions_skip_known_and_duplicate_ids() {
        let mut q = queue(&["a", "b"], 0);
        let added = q.append_suggestions(vec![t("a"), t("c"), t("c"), t("d")]);
        assert_eq!(added, 2);
        assert_eq!(ids(&q), ["a", "b", "c", "d"]);
        assert!(q.items()[2].suggested && q.items()[3].suggested);
        assert_eq!(q.append_suggestions(vec![t("b")]), 0);
    }

    #[test]
    fn snapshot_round_trip() {
        let mut q = queue(&["a", "b", "c"], 1);
        q.shuffle();
        q.set_repeat(Repeat::All);
        let snap = q.snapshot(42.5);
        let json = serde_json::to_string(&snap).unwrap();
        let back: QueueSnapshot = serde_json::from_str(&json).unwrap();
        let mut r = Queue::restore(back, 9).unwrap();
        assert_eq!(ids(&r), ids(&q));
        assert_eq!(cur(&r), cur(&q));
        assert_eq!(r.repeat(), Repeat::All);
        r.add(vec![t("z")]);
        let entries: std::collections::HashSet<u64> = r.items().iter().map(|i| i.entry).collect();
        assert_eq!(
            entries.len(),
            r.items().len(),
            "new entries don't collide with restored ones"
        );
        r.unshuffle();
        assert_eq!(&ids(&r)[..3], ["a", "b", "c"]);
    }

    #[test]
    fn restore_bounds_entry_counter() {
        let mut snapshot = queue(&["a"], 0).snapshot(0.0);
        for counter in [u64::MAX, u64::MAX / 2 + 1] {
            snapshot.next_entry = counter;
            assert_eq!(
                Queue::restore(snapshot.clone(), 7).unwrap_err(),
                SnapshotError("entry counter out of range")
            );
        }
        snapshot.next_entry = u64::MAX / 2;
        let mut q = Queue::restore(snapshot, 7).unwrap();
        q.add(vec![t("b")]);
        assert_eq!(q.items()[1].entry, u64::MAX / 2);
        assert_ne!(q.items()[0].entry, q.items()[1].entry);
    }

    #[test]
    fn shuffled_add_after_current_suggestion_stays_upcoming() {
        let mut q = queue(&["a"], 0);
        q.append_suggestions(vec![t("s1"), t("s2")]);
        q.advance(Advance::Natural);
        assert_eq!(cur(&q), Some("s1"));
        q.shuffle();
        q.add(vec![t("x")]);
        let x = q
            .items()
            .iter()
            .find(|i| i.track.video_id == "x")
            .unwrap()
            .entry;
        q.unshuffle();
        assert_eq!(ids(&q), ["a", "s1", "x", "s2"]);
        assert!(q.position_of(x).unwrap() > q.current_index().unwrap());
        assert_eq!(
            q.advance(Advance::Natural)
                .map(|i| i.track.video_id.as_str()),
            Some("x")
        );
    }

    #[test]
    fn restore_rejects_inconsistent_snapshots() {
        let q = queue(&["a", "b"], 0);
        let good = q.snapshot(0.0);
        let mut s = good.clone();
        s.current = Some(5);
        assert!(Queue::restore(s, 1).is_err());
        let mut s = good.clone();
        s.version = 99;
        assert!(Queue::restore(s, 1).is_err());
        let mut s = good.clone();
        s.items[1].entry = s.items[0].entry;
        assert!(Queue::restore(s, 1).is_err());
        let mut s = good.clone();
        s.unshuffled = Some(vec![12345]);
        assert!(Queue::restore(s, 1).is_err());
        let mut s = good;
        s.position_s = f64::NAN;
        assert!(Queue::restore(s, 1).is_err());
    }
}

#[cfg(test)]
mod balanced_tests {
    use super::*;
    use ytm_core::models::ArtistRef;

    fn track(id: usize, artist: Option<usize>) -> Track {
        Track {
            video_id: format!("video-{id}"),
            title: format!("Synthetic {id}"),
            artists: artist
                .into_iter()
                .map(|a| ArtistRef {
                    id: Some(format!("artist-{a}")),
                    name: format!("Artist {a}"),
                })
                .collect(),
            album: None,
            duration_s: None,
            thumbnail: None,
        }
    }

    fn adjacent(items: &[QueueItem]) -> usize {
        items
            .windows(2)
            .filter(|w| {
                let key = artist_key(&w[0].track);
                key == artist_key(&w[1].track)
                    && (key.is_some() || w[0].track.video_id == w[1].track.video_id)
            })
            .count()
    }

    fn permutation(before: &[QueueItem], after: &[QueueItem]) {
        let mut before = before.to_vec();
        let mut after = after.to_vec();
        before.sort_by_key(|i| i.entry);
        after.sort_by_key(|i| i.entry);
        assert_eq!(before, after);
    }

    #[test]
    fn review_feasible_artists_without_current() {
        let mut q = Queue::new(7);
        q.add(
            [0, 1, 1]
                .into_iter()
                .enumerate()
                .map(|(i, a)| track(i, Some(a)))
                .collect(),
        );
        q.shuffle();
        assert_eq!(adjacent(q.items()), 0);
    }

    #[test]
    fn review_feasible_artists_with_current() {
        let mut q = Queue::new(7);
        q.play_now(
            [0, 1, 2, 2]
                .into_iter()
                .enumerate()
                .map(|(i, a)| track(i, Some(a)))
                .collect(),
            0,
        );
        q.shuffle();
        assert_eq!(q.current().unwrap().entry, 1);
        assert_eq!(adjacent(q.items()), 0);
    }

    #[test]
    fn review_feasible_current_to_first_artist_boundary() {
        for seed in 0..16 {
            let mut q = Queue::new(seed);
            q.play_now(
                [0, 0, 0, 1, 1]
                    .into_iter()
                    .enumerate()
                    .map(|(i, a)| track(i, Some(a)))
                    .collect(),
                0,
            );
            q.shuffle();
            assert_eq!(adjacent(q.items()), 0, "seed {seed}");
        }
    }

    #[test]
    fn review_feasible_duplicate_gap_with_consistent_metadata() {
        let mut q = Queue::new(1);
        q.play_now(
            [0, 1, 2, 0, 0]
                .into_iter()
                .map(|v| track(v, Some(0)))
                .collect(),
            0,
        );
        q.shuffle();
        let positions: Vec<_> = q
            .items()
            .iter()
            .enumerate()
            .filter_map(|(i, t)| (t.track.video_id == "video-0").then_some(i))
            .collect();
        assert_eq!(positions.windows(2).map(|w| w[1] - w[0]).min(), Some(2));
    }

    type Label = (Option<usize>, usize);

    fn optimum(items: &[Label], previous: Option<Label>) -> (usize, usize) {
        fn visit(
            items: &[Label],
            used: usize,
            previous: Option<Label>,
            score: (usize, usize),
            best: &mut (usize, usize),
        ) {
            if score >= *best {
                return;
            }
            if used.count_ones() as usize == items.len() {
                *best = score;
                return;
            }
            for (i, &item) in items.iter().enumerate() {
                if used & (1 << i) == 0 {
                    let artist = usize::from(
                        previous.is_some_and(|p| p.0 == item.0 && (p.0.is_some() || p.1 == item.1)),
                    );
                    let video = usize::from(previous.is_some_and(|p| p.1 == item.1));
                    visit(
                        items,
                        used | (1 << i),
                        Some(item),
                        (score.0 + artist, score.1 + video),
                        best,
                    );
                }
            }
        }
        let mut best = (usize::MAX, usize::MAX);
        visit(items, 0, previous, (0, 0), &mut best);
        best
    }

    fn check_optimum(items: &[Label], anchor: Option<Label>) {
        let best = optimum(items, anchor);
        for (seed, mode) in
            (0..32).flat_map(|s| [ShuffleMode::Balanced, ShuffleMode::Discovery].map(|m| (s, m)))
        {
            let mut q = Queue::new(seed);
            q.set_shuffle_mode(mode);
            q.set_discovery_signals(Arc::new(DiscoverySignals::new(
                (0..100)
                    .filter(|i| i % 2 == 0)
                    .map(|i| {
                        (
                            format!("video-{i}"),
                            crate::DiscoveryPlay {
                                plays: 1000,
                                last_played: 0,
                            },
                        )
                    })
                    .collect(),
                0,
            )));
            if let Some((a, v)) = anchor {
                q.play_now(vec![track(v, a)], 0);
            }
            q.add(items.iter().map(|&(a, v)| track(v, a)).collect());
            let before = q.items().to_vec();
            q.shuffle();
            assert_eq!(
                adjacent(q.items()),
                best.0,
                "items={items:?}, anchor={anchor:?}, seed={seed}"
            );
            if best.1 == 0 {
                assert!(
                    q.items()
                        .windows(2)
                        .all(|w| w[0].track.video_id != w[1].track.video_id),
                    "duplicate: items={items:?}, anchor={anchor:?}, seed={seed}, order={:?}",
                    q.items()
                        .iter()
                        .map(|i| &i.track.video_id)
                        .collect::<Vec<_>>()
                );
            }
            permutation(&before, q.items());
            assert_eq!(q.current_index(), anchor.map(|_| 0));
            if anchor.is_some() {
                assert_eq!(q.current(), before.first());
            }
        }
    }

    #[test]
    fn balanced_matches_brute_force_artist_optimum() {
        fn multisets(items: &mut Vec<Label>, from: usize) {
            check_optimum(items, None);
            for artist in 0..=4 {
                check_optimum(items, Some((Some(artist), 99)));
            }
            if items.len() < 7 {
                for artist in from..4 {
                    items.push((Some(artist), items.len()));
                    multisets(items, artist);
                    items.pop();
                }
            }
        }
        multisets(&mut Vec::new(), 0);
    }

    #[test]
    fn balanced_matches_brute_force_duplicate_and_missing_artist_optimum() {
        fn multisets(items: &mut Vec<Label>, from: usize, known: bool) {
            check_optimum(items, None);
            for video in 0..3 {
                check_optimum(items, Some((known.then_some(0), video)));
            }
            if items.len() < 7 {
                for video in from..3 {
                    items.push((known.then_some(0), video));
                    multisets(items, video, known);
                    items.pop();
                }
            }
        }
        for known in [true, false] {
            multisets(&mut Vec::new(), 0, known);
        }
        for items in [
            vec![
                (Some(0), 0),
                (Some(0), 0),
                (Some(0), 0),
                (Some(0), 0),
                (Some(0), 1),
                (Some(0), 1),
                (Some(1), 2),
            ],
            vec![
                (Some(0), 0),
                (Some(0), 0),
                (Some(0), 1),
                (Some(1), 2),
                (Some(1), 2),
                (None, 3),
                (None, 3),
            ],
            vec![
                (None, 0),
                (None, 0),
                (None, 0),
                (Some(0), 1),
                (Some(0), 1),
                (Some(1), 2),
                (Some(1), 2),
            ],
        ] {
            check_optimum(&items, None);
            for &anchor in &items {
                check_optimum(&items, Some(anchor));
            }
        }
    }

    #[test]
    fn balanced_matches_brute_force_mixed_video_optimum() {
        fn multisets(items: &mut Vec<Label>, from: usize, catalog: &[Label]) {
            check_optimum(items, None);
            for &anchor in catalog {
                check_optimum(items, Some(anchor));
            }
            if items.len() < 7 {
                for video in from..catalog.len() {
                    items.push(catalog[video]);
                    multisets(items, video, catalog);
                    items.pop();
                }
            }
        }
        for last_artist in [Some(1), None] {
            multisets(
                &mut Vec::new(),
                0,
                &[(Some(0), 0), (Some(0), 1), (Some(1), 2), (last_artist, 3)],
            );
        }
    }

    #[test]
    fn missing_artist_keys_group_copies_without_aliasing_real_artist_keys() {
        for seed in 0..32 {
            let mut q = Queue::new(seed);
            q.play_now(vec![track(0, None)], 0);
            let mut blank = track(0, None);
            blank.artists.push(ArtistRef {
                id: None,
                name: "  ".into(),
            });
            let mut known = track(1, Some(0));
            known.artists[0].id = Some("video-0".into());
            q.add(vec![blank, known]);
            let before = q.items().to_vec();
            q.shuffle();
            permutation(&before, q.items());
            assert_eq!(adjacent(q.items()), 0);
            assert_eq!(q.items()[1].track.video_id, "video-1");
        }
    }

    #[test]
    fn suggestion_partition_matches_brute_force_without_a_boundary_constraint() {
        for seed in 0..32 {
            for artists in [vec![0, 0, 1], vec![0, 0, 0, 1, 1], vec![0, 1, 2, 2]] {
                let mut q = Queue::new(seed);
                q.play_now(vec![track(99, Some(0)), track(98, Some(1))], 0);
                q.append_suggestions(
                    artists
                        .iter()
                        .enumerate()
                        .map(|(v, &a)| track(v, Some(a)))
                        .collect(),
                );
                let before = q.items().to_vec();
                q.shuffle();
                let items: Vec<_> = artists
                    .iter()
                    .enumerate()
                    .map(|(v, &a)| (Some(a), v))
                    .collect();
                let best = optimum(&items, None);
                assert_eq!(adjacent(&q.items()[2..]), best.0);
                assert!(q.items()[2..].iter().all(|i| i.suggested));
                permutation(&before, q.items());
            }
        }
    }

    #[test]
    fn dominant_artist_is_centered_in_expectation() {
        let mut sum = 0;
        for seed in 0..256 {
            let mut q = Queue::new(seed);
            q.add(
                (0..100)
                    .map(|i| track(i, Some(if i < 80 { 0 } else { 1 + i % 4 })))
                    .collect(),
            );
            q.shuffle();
            assert_eq!(adjacent(q.items()), 59);
            sum += q
                .items()
                .iter()
                .enumerate()
                .filter(|(_, i)| artist_key(&i.track).as_deref() == Some("artist-0"))
                .map(|(p, _)| p)
                .sum::<usize>();
        }
        let mean = sum as f64 / (256.0 * 80.0);
        assert!((47.0..52.0).contains(&mean), "dominant mean {mean}");
    }

    fn positional_means(
        counts: &[usize],
        seeds: u64,
        anchor: bool,
        suggested: bool,
    ) -> (Vec<f64>, Vec<f64>) {
        let tracks: Vec<_> = counts
            .iter()
            .enumerate()
            .flat_map(|(a, &count)| std::iter::repeat_n(a, count))
            .enumerate()
            .map(|(v, a)| track(v, Some(a)))
            .collect();
        let mut sums = vec![0.0; counts.len()];
        let mut squares = sums.clone();
        for seed in 0..seeds {
            let mut q = Queue::new(seed);
            if anchor {
                q.play_now(vec![track(999, Some(0))], 0);
            }
            if suggested {
                q.append_suggestions(tracks.clone());
            } else {
                q.add(tracks.clone());
            }
            q.shuffle();
            let mut positions = vec![0; counts.len()];
            for (position, item) in q.items()[usize::from(anchor)..].iter().enumerate() {
                let artist: usize = item.track.artists[0]
                    .id
                    .as_ref()
                    .unwrap()
                    .strip_prefix("artist-")
                    .unwrap()
                    .parse()
                    .unwrap();
                positions[artist] += position;
            }
            for (a, sum) in positions.into_iter().enumerate() {
                let mean = sum as f64 / counts[a] as f64;
                sums[a] += mean;
                squares[a] += mean * mean;
            }
        }
        let means: Vec<_> = sums.iter().map(|sum| sum / seeds as f64).collect();
        let errors: Vec<_> = squares
            .iter()
            .zip(&means)
            .map(|(sum, mean)| {
                ((sum / seeds as f64 - mean * mean).max(0.0) / (seeds - 1) as f64).sqrt()
            })
            .collect();
        println!(
            "FAIRNESS counts={counts:?} seeds={seeds} anchor={anchor} suggested={suggested} means={means:?} standard_errors={errors:?}"
        );
        (means, errors)
    }

    fn assert_centered(counts: &[usize], seeds: u64, tolerance: f64) {
        let center = (counts.iter().sum::<usize>() - 1) as f64 / 2.0;
        let (means, errors) = positional_means(counts, seeds, false, false);
        for (mean, error) in means.into_iter().zip(errors) {
            assert!(
                4.0 * error <= tolerance,
                "tolerance below four standard errors: {error}"
            );
            assert!(
                (mean - center).abs() < tolerance,
                "mean={mean}, center={center}"
            );
        }
    }

    #[test]
    fn fairness_sixty_forty() {
        assert_centered(&[60, 40], 4096, 0.5);
    }

    #[test]
    fn fairness_forty_thirty_thirty() {
        assert_centered(&[40, 30, 30], 4096, 0.5);
    }

    #[test]
    fn fairness_forty_fifteen() {
        assert_centered(&[40, 15, 15, 15, 15], 4096, 0.5);
    }

    #[test]
    fn fairness_two_one_one() {
        assert_centered(&[2, 1, 1], 32768, 0.03);
    }

    #[test]
    fn fairness_anchored_against_uniform_optimal_orders() {
        fn enumerate(
            counts: &mut [usize; 3],
            order: &mut Vec<usize>,
            sums: &mut [usize; 3],
        ) -> usize {
            if counts.iter().all(|&c| c == 0) {
                for (position, &artist) in order.iter().enumerate() {
                    sums[artist] += position;
                }
                return 1;
            }
            let mut ways = 0;
            for artist in 0..3 {
                if counts[artist] > 0 && order.last().copied().unwrap_or(0) != artist {
                    counts[artist] -= 1;
                    order.push(artist);
                    ways += enumerate(counts, order, sums);
                    order.pop();
                    counts[artist] += 1;
                }
            }
            ways
        }
        let counts = [3, 3, 4];
        let mut sums = [0; 3];
        let mut remaining = counts;
        let ways = enumerate(&mut remaining, &mut Vec::new(), &mut sums);
        assert_eq!(ways, 182);
        let baseline: Vec<_> = sums
            .iter()
            .zip(counts)
            .map(|(&sum, count)| sum as f64 / (ways * count) as f64)
            .collect();
        println!("ANCHORED_UNIFORM ways={ways} means={baseline:?}");
        let (means, errors) = positional_means(&counts, 16384, true, false);
        for ((mean, expected), error) in means.into_iter().zip(baseline).zip(errors) {
            assert!(4.0 * error < 0.1);
            assert!(
                (mean - expected).abs() < 0.1,
                "mean={mean}, expected={expected}"
            );
        }
    }

    #[test]
    fn fairness_anchored_thirty_thirty_forty() {
        // Count each zero-collision artist order once, accumulating its positional sums.
        type Totals = (f64, [f64; 3]);
        fn completions(
            counts: [usize; 3],
            previous: usize,
            memo: &mut BTreeMap<([usize; 3], usize), Totals>,
        ) -> Totals {
            if counts == [0; 3] {
                return (1.0, [0.0; 3]);
            }
            if let Some(&value) = memo.get(&(counts, previous)) {
                return value;
            }
            let mut total = (0.0, [0.0; 3]);
            for artist in 0..3 {
                if counts[artist] == 0 || previous == artist {
                    continue;
                }
                let mut rest = counts;
                rest[artist] -= 1;
                let (ways, sums) = completions(rest, artist, memo);
                total.0 += ways;
                for a in 0..3 {
                    total.1[a] += sums[a] + ways * rest[a] as f64;
                }
            }
            memo.insert((counts, previous), total);
            total
        }
        let counts = [30, 30, 40];
        let (ways, sums) = completions(counts, 0, &mut BTreeMap::new());
        assert!(ways > 0.0);
        let baseline = std::array::from_fn::<_, 3, _>(|a| sums[a] / (ways * counts[a] as f64));
        println!("ANCHORED_UNIFORM counts={counts:?} means={baseline:?}");
        let (means, errors) = positional_means(&counts, 4096, true, false);
        for ((mean, expected), error) in means.into_iter().zip(baseline).zip(errors) {
            assert!(4.0 * error < 0.5);
            assert!(
                (mean - expected).abs() < 0.5,
                "mean={mean}, expected={expected}"
            );
        }
    }

    #[test]
    fn fairness_suggestions_are_unanchored() {
        let (means, errors) = positional_means(&[40, 15, 15, 15, 15], 4096, true, true);
        for (mean, error) in means.into_iter().zip(errors) {
            assert!(4.0 * error < 0.5);
            assert!((mean - 49.5).abs() < 0.5, "suggestion mean={mean}");
        }
    }

    #[test]
    fn conflicting_video_metadata_preserves_entries_and_artist_optimum() {
        for items in [
            vec![(Some(0), 0), (Some(1), 0), (Some(2), 1)],
            vec![
                (Some(0), 0),
                (Some(0), 1),
                (Some(1), 0),
                (Some(1), 1),
                (Some(2), 2),
            ],
            vec![
                (None, 0),
                (Some(0), 0),
                (None, 0),
                (Some(0), 0),
                (Some(1), 1),
            ],
        ] {
            for anchor in std::iter::once(None).chain(items.iter().copied().map(Some)) {
                let best = optimum(&items, anchor);
                for seed in 0..32 {
                    let mut q = Queue::new(seed);
                    if let Some((a, v)) = anchor {
                        q.play_now(vec![track(v, a)], 0);
                    }
                    q.add(items.iter().map(|&(a, v)| track(v, a)).collect());
                    let before = q.items().to_vec();
                    q.shuffle();
                    permutation(&before, q.items());
                    assert_eq!(
                        adjacent(q.items()),
                        best.0,
                        "items={items:?}, anchor={anchor:?}, seed={seed}"
                    );
                }
            }
        }
    }

    #[test]
    fn both_modes_handle_empty_single_and_no_current() {
        for mode in [
            ShuffleMode::Random,
            ShuffleMode::Balanced,
            ShuffleMode::Discovery,
        ] {
            let mut q = Queue::new(1);
            q.set_shuffle_mode(mode);
            q.shuffle();
            assert!(q.items().is_empty());
            assert_eq!(q.current_index(), None);
            q.unshuffle();
            q.play_now(vec![track(0, Some(0))], 0);
            let before = q.snapshot(0.);
            q.shuffle();
            assert_eq!(q.current_index(), Some(0));
            assert_eq!(q.items(), before.items);
            q.unshuffle();
            assert_eq!(q.snapshot(0.), before);
            let mut q = Queue::new(2);
            q.set_shuffle_mode(mode);
            q.add((0..24).map(|i| track(i, Some(i % 4))).collect());
            let before = q.snapshot(0.);
            q.shuffle();
            assert_eq!(q.current_index(), None);
            permutation(&before.items, q.items());
            if mode == ShuffleMode::Balanced {
                assert_eq!(adjacent(q.items()), 0);
            }
            q.unshuffle();
            assert_eq!(q.snapshot(0.), before);
        }
    }

    #[test]
    fn balanced_mixed_queue_preserves_entries_current_and_user_priority() {
        for mode in [ShuffleMode::Balanced, ShuffleMode::Discovery] {
            for seed in 0..64 {
                let mut q = Queue::new(seed);
                q.set_shuffle_mode(mode);
                q.set_discovery_signals(Arc::new(DiscoverySignals::new(
                    vec![(
                        "video-0".into(),
                        crate::DiscoveryPlay {
                            plays: 1000,
                            last_played: 0,
                        },
                    )],
                    0,
                )));
                q.play_now((0..60).map(|i| track(i, Some(i % 6))).collect(), 13);
                q.append_suggestions((60..90).map(|i| track(i, Some(i % 6))).collect());
                // A user move can mix radio with user entries before the shuffle.
                q.move_item(70, 3);
                let before = q.snapshot(12.);
                let current = q.current().unwrap().clone();
                q.shuffle();
                assert_eq!(q.current_index(), Some(0));
                assert_eq!(q.current(), Some(&current));
                assert_eq!(adjacent(&q.items()[..60]), 0, "seed {seed}");
                assert_eq!(adjacent(&q.items()[60..]), 0, "seed {seed}");
                assert!(q.items()[..60].iter().all(|i| !i.suggested));
                assert!(q.items()[60..].iter().all(|i| i.suggested));
                permutation(&before.items, q.items());
                q.unshuffle();
                assert_eq!(q.snapshot(12.), before);
            }
        }
    }

    #[test]
    fn impossible_artist_spacing_relaxes_and_preserves_every_item() {
        for seed in 0..64 {
            for dominant in [80, 100] {
                let mut q = Queue::new(seed);
                q.play_now(
                    (0..100)
                        .map(|i| track(i, Some(if i < dominant { 0 } else { i })))
                        .collect(),
                    0,
                );
                let before = q.items().to_vec();
                q.shuffle();
                permutation(&before, q.items());
                // At least dominant - others - 1 collisions are unavoidable.
                let minimum = dominant - (100 - dominant) - 1;
                assert!(
                    adjacent(q.items()) == minimum,
                    "seed {seed}, dominant {dominant}: {}",
                    adjacent(q.items())
                );
            }
        }
    }

    #[test]
    fn repeated_videos_are_spread_with_and_without_artist_metadata() {
        for seed in 0..64 {
            for known_artist in [true, false] {
                let mut q = Queue::new(seed);
                q.add(
                    (0..60)
                        .map(|i| track(if i < 6 { 0 } else { i }, known_artist.then_some(i % 6)))
                        .collect(),
                );
                // Copies have the same metadata, as repeated tracks do.
                for item in &mut q.items[..6] {
                    item.track = track(0, known_artist.then_some(0));
                }
                q.shuffle();
                let positions: Vec<_> = q
                    .items()
                    .iter()
                    .enumerate()
                    .filter_map(|(i, t)| (t.track.video_id == "video-0").then_some(i))
                    .collect();
                assert_eq!(positions.len(), 6);
                assert!(
                    positions.windows(2).all(|w| w[1] - w[0] >= 4),
                    "seed {seed}: {positions:?}"
                );
            }
        }
    }

    #[test]
    fn artist_keys_prefer_id_fold_names_and_do_not_match_missing_metadata() {
        let mut t = track(1, None);
        assert_eq!(artist_key(&t), None);
        t.artists = vec![ArtistRef {
            id: None,
            name: "   ".into(),
        }];
        assert_eq!(artist_key(&t), None);
        t.artists[0].name = "  MiXeD Ä  ".into();
        assert_eq!(artist_key(&t).as_deref(), Some("mixed ä"));
        t.artists[0].id = Some("StableID".into());
        assert_eq!(artist_key(&t).as_deref(), Some("StableID"));
        let mut q = Queue::new(1);
        q.add(
            (0..40)
                .map(|i| {
                    let mut t = track(i, None);
                    if i % 2 == 0 {
                        t.artists = vec![ArtistRef {
                            id: None,
                            name: " ".into(),
                        }];
                    }
                    t
                })
                .collect(),
        );
        q.shuffle();
        assert_eq!(adjacent(q.items()), 0);
    }

    #[test]
    fn discovery_empty_is_exact_balanced_for_seed_input_and_followup_shuffle() {
        for seed in 0..128 {
            for anchored in [true, false] {
                let mut balanced = Queue::new(seed);
                if anchored {
                    balanced.play_now(vec![track(99, Some(1))], 0);
                }
                balanced.add((0..50).map(|i| track(i % 31, Some(i % 31 % 7))).collect());
                balanced.append_suggestions((50..70).map(|i| track(i, Some(i % 7))).collect());
                let mut discovery = balanced.clone();
                discovery.set_shuffle_mode(ShuffleMode::Discovery);
                for _ in 0..3 {
                    balanced.shuffle();
                    discovery.shuffle();
                    assert_eq!(balanced.snapshot(0.), discovery.snapshot(0.));
                    balanced.unshuffle();
                    discovery.unshuffle();
                }
            }
        }
    }

    #[test]
    fn discovery_is_seeded_and_biases_tracks_even_within_one_artist() {
        for artists in [1, 10, 100] {
            let signals = Arc::new(DiscoverySignals::new(
                (50..100)
                    .map(|i| {
                        (
                            format!("video-{i}"),
                            crate::DiscoveryPlay {
                                plays: 1000,
                                last_played: 100,
                            },
                        )
                    })
                    .collect(),
                100,
            ));
            let shuffle = |seed| {
                let mut q = Queue::new(seed);
                q.set_shuffle_mode(ShuffleMode::Discovery);
                q.set_discovery_signals(signals.clone());
                q.add((0..100).map(|i| track(i, Some(i % artists))).collect());
                q.shuffle();
                q
            };
            assert_eq!(shuffle(42).items(), shuffle(42).items());
            assert_ne!(shuffle(42).items(), shuffle(43).items());
            let mut sum = [0usize; 2];
            for seed in 0..512 {
                let q = shuffle(seed);
                if artists > 1 {
                    assert_eq!(adjacent(q.items()), 0);
                }
                for (pos, item) in q.items().iter().enumerate() {
                    sum[usize::from(signals.get(&item.track.video_id).is_some())] += pos;
                }
            }
            let means = sum.map(|s| s as f64 / (512. * 50.));
            assert!(means[0] + 25. < means[1], "artists={artists}: {means:?}");
        }
    }

    #[test]
    fn balanced_seed_reproducibility_and_variety() {
        let shuffle = |seed| {
            let mut q = Queue::new(seed);
            q.play_now((0..48).map(|i| track(i, Some(i % 6))).collect(), 7);
            q.shuffle();
            q.items
        };
        assert_eq!(shuffle(42), shuffle(42));
        assert_ne!(shuffle(42), shuffle(43));
        assert_eq!(ShuffleMode::default(), ShuffleMode::Balanced);
        assert_eq!(ShuffleMode::from_id("future"), ShuffleMode::Balanced);
    }

    #[test]
    fn balanced_edits_keep_unshuffled_bookkeeping_and_snapshot_format() {
        for mode in [ShuffleMode::Balanced, ShuffleMode::Discovery] {
            let mut q = Queue::new(5);
            q.set_shuffle_mode(mode);
            q.set_discovery_signals(Arc::new(DiscoverySignals::new(
                vec![(
                    "video-0".into(),
                    crate::DiscoveryPlay {
                        plays: 1000,
                        last_played: 0,
                    },
                )],
                0,
            )));
            q.play_now((0..8).map(|i| track(i, Some(i % 3))).collect(), 2);
            q.append_suggestions(vec![track(8, Some(1))]);
            let original = q.snapshot(3.);
            q.shuffle();
            q.play_next(vec![track(9, Some(1))]);
            q.add(vec![track(10, Some(2))]);
            assert_eq!(q.items()[1].track.video_id, "video-9");
            assert_eq!(
                q.append_suggestions(vec![track(8, Some(1)), track(11, Some(2))]),
                1
            );
            let removed = original.items[5].entry;
            q.remove(removed);
            let snapshot = q.snapshot(3.);
            assert_eq!(snapshot.version, SNAPSHOT_VERSION);
            let encoded = serde_json::to_value(&snapshot).unwrap();
            assert!(encoded.get("shuffle_mode").is_none());
            let mut restored = Queue::restore(snapshot.clone(), 99).unwrap();
            assert_eq!(restored.snapshot(3.), snapshot);
            restored.unshuffle();
            q.unshuffle();
            assert_eq!(q.snapshot(3.), restored.snapshot(3.));
            let ids: Vec<_> = q
                .items()
                .iter()
                .map(|i| i.track.video_id.as_str())
                .collect();
            assert_eq!(
                ids,
                [
                    "video-0", "video-1", "video-2", "video-9", "video-3", "video-4", "video-6",
                    "video-7", "video-10", "video-8", "video-11"
                ]
            );
            q.shuffle();
            q.clear();
            q.unshuffle();
            assert_eq!(q.items().len(), 1);
            assert_eq!(q.current().unwrap().entry, original.items[2].entry);
        }
    }

    #[test]
    fn balanced_large_queue() {
        for mode in [ShuffleMode::Balanced, ShuffleMode::Discovery] {
            let mut q = Queue::new(123);
            q.set_shuffle_mode(mode);
            q.set_discovery_signals(Arc::new(DiscoverySignals::new(
                vec![(
                    "video-0".into(),
                    crate::DiscoveryPlay {
                        plays: 1000,
                        last_played: 0,
                    },
                )],
                0,
            )));
            q.play_now(
                (0..100_000)
                    .map(|i| track(i, Some(if i % 3 == 0 { 0 } else { 1 + i % 299 })))
                    .collect(),
                9,
            );
            q.shuffle();
            assert_eq!(q.items().len(), 100_000);
            assert_eq!(q.current().unwrap().track.video_id, "video-9");
            assert_eq!(adjacent(q.items()), 0);
        }
    }

    #[test]
    fn many_duplicates_relax_and_a_current_suggestion_still_stays_first() {
        let mut q = Queue::new(8);
        q.play_now((0..40).map(|_| track(0, Some(0))).collect(), 0);
        q.append_suggestions(vec![track(1, Some(0)), track(2, Some(0))]);
        let current = q.items()[40].entry;
        q.jump_to(current);
        let before = q.items().to_vec();
        q.shuffle();
        permutation(&before, q.items());
        assert_eq!(q.current().unwrap().entry, current);
        assert!(q.items()[1..41].iter().all(|i| !i.suggested));
        assert!(q.items()[41].suggested);
        assert_eq!(adjacent(q.items()), 41);
        let shuffled = q.items().to_vec();
        q.set_repeat(Repeat::One);
        assert_eq!(q.advance(Advance::Natural).unwrap().entry, current);
        assert_eq!(q.advance(Advance::Skip).unwrap().entry, shuffled[1].entry);
        q.set_repeat(Repeat::All);
        q.jump_to(shuffled.last().unwrap().entry);
        assert_eq!(q.advance(Advance::Natural).unwrap().entry, current);
        assert_eq!(q.items(), shuffled);
    }

    #[test]
    fn unequal_artist_groups_are_centered_in_expectation() {
        let mut positions = [0usize; 5];
        let mut counts = [0usize; 5];
        for seed in 0..128 {
            let mut q = Queue::new(seed);
            q.add(
                (0..100)
                    .map(|i| track(i, Some(if i < 40 { 0 } else { 1 + i % 4 })))
                    .collect(),
            );
            q.shuffle();
            for (position, item) in q.items().iter().enumerate() {
                let id = item.track.artists[0].id.as_ref().unwrap();
                let artist: usize = id.strip_prefix("artist-").unwrap().parse().unwrap();
                positions[artist] += position;
                counts[artist] += 1;
            }
        }
        for (sum, count) in positions.into_iter().zip(counts) {
            let mean = sum as f64 / count as f64;
            assert!((45.0..55.0).contains(&mean), "mean position {mean}");
        }
    }
}
