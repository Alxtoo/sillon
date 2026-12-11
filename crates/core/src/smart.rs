//! Versioned local rules. The universe is the account's library index; radio-only tracks are excluded.
use crate::history::library::{Coverage, IndexedTrack};
use crate::models::Track;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmartPlaylist {
    pub version: u32,
    pub name: String,
    pub root: Group,
    pub sort: Sort,
    pub limit: Option<u32>,
}
impl Default for SmartPlaylist {
    fn default() -> Self {
        Self {
            version: 1,
            name: "New smart playlist".into(),
            root: Group {
                mode: Mode::All,
                items: vec![],
            },
            sort: Sort::TitleAz,
            limit: None,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    pub mode: Mode,
    pub items: Vec<Node>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    All,
    Any,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Node {
    Group(Group),
    Condition(Condition),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Condition {
    Liked { value: bool },
    InPlaylist { playlist_id: String, negate: bool },
    InLibrarySongs { value: bool },
    Artist { op: ArtistOp, text: String },
    Title { op: TitleOp, text: String },
    Album { op: AlbumOp, text: String },
    Duration { op: DurationOp, seconds: u32 },
    Plays { op: PlaysOp, n: u32 },
    Skips { op: SkipsOp, n: u32 },
    LastPlayed { op: LastPlayedOp },
}
macro_rules! options {
    ($name:ident { $($variant:ident),+ }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($variant),+ }
    };
}
options!(ArtistOp {
    Is,
    IsNot,
    Contains
});
options!(TitleOp {
    Contains,
    NotContains
});
options!(AlbumOp { Is, Contains });
options!(DurationOp {
    ShorterThan,
    LongerThan
});
options!(PlaysOp {
    AtLeast,
    AtMost,
    Exactly
});
options!(SkipsOp { AtLeast, AtMost });
options!(Sort {
    Random,
    MostPlayed,
    LeastPlayed,
    RecentlyPlayed,
    TitleAz,
    DurationAsc,
    DurationDesc
});
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LastPlayedOp {
    WithinDays(u32),
    NotWithinDays(u32),
    Never,
}
/// Limits [`SmartPlaylist::normalized`] enforces, exposed for editors (tests pin them to it).
pub const MAX_DEPTH: usize = 3;
pub const MAX_CONDITIONS: usize = 50;
pub const MAX_GROUP_ITEMS: usize = 50;
/// Largest serialized rules [`SmartPlaylist::from_json`] reads and the store writes.
pub const MAX_JSON_BYTES: usize = 64 * 1024;
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Validation(pub String);
fn invalid(message: &str) -> Validation {
    Validation(message.into())
}
impl SmartPlaylist {
    pub fn from_json(json: &str) -> Result<Self, Validation> {
        if json.len() > MAX_JSON_BYTES {
            return Err(invalid("Rules are too large"));
        }
        let value: serde_json::Value =
            serde_json::from_str(json).map_err(|_| invalid("Rules are not valid JSON"))?;
        if value.get("version").and_then(|v| v.as_u64()) != Some(1) {
            return Err(invalid("Unsupported smart playlist version"));
        }
        let rules: Self =
            serde_json::from_value(value).map_err(|_| invalid("Unknown or invalid condition"))?;
        rules.normalized()
    }
    pub fn normalized(&self) -> Result<Self, Validation> {
        if self.version != 1 {
            return Err(invalid("Unsupported smart playlist version"));
        }
        let mut rules = self.clone();
        rules.name = rules.name.trim().into();
        if !(1..=100).contains(&rules.name.chars().count()) {
            return Err(invalid("Name must be 1–100 characters"));
        }
        if rules.limit.is_some_and(|n| !(1..=5000).contains(&n)) {
            return Err(invalid("Limit must be 1–5000"));
        }
        validate_group(&mut rules.root, 1, &mut 0)?;
        Ok(rules)
    }
    pub fn nested(&self) -> bool {
        self.root.items.iter().any(|n| matches!(n, Node::Group(_)))
    }
}
fn validate_group(g: &mut Group, depth: usize, count: &mut usize) -> Result<(), Validation> {
    if depth > 3 {
        return Err(invalid("Rules may nest at most 3 groups deep"));
    }
    // Also bound empty groups, which otherwise evade the condition cap.
    if g.items.len() > 50 {
        return Err(invalid("At most 50 items per group"));
    }
    for node in &mut g.items {
        match node {
            Node::Group(child) => validate_group(child, depth + 1, count)?,
            Node::Condition(c) => {
                *count += 1;
                if *count > 50 {
                    return Err(invalid("At most 50 conditions"));
                }
                match c {
                    Condition::Artist { text, .. }
                    | Condition::Title { text, .. }
                    | Condition::Album { text, .. } => {
                        *text = text.trim().into();
                        if text.chars().count() > 200 {
                            return Err(invalid("Text must be at most 200 characters"));
                        }
                    }
                    Condition::InPlaylist { playlist_id, .. } => {
                        if crate::history::library::playlist_id(playlist_id).as_ref()
                            != Some(playlist_id)
                        {
                            return Err(invalid("Choose an indexed playlist"));
                        }
                    }
                    Condition::Duration { seconds, .. } if *seconds > 86400 => {
                        return Err(invalid("Duration must be at most 24 hours"));
                    }
                    Condition::Plays { n, .. } | Condition::Skips { n, .. } if *n > 100_000 => {
                        return Err(invalid("Count must be at most 100000"));
                    }
                    Condition::LastPlayed {
                        op: LastPlayedOp::WithinDays(n) | LastPlayedOp::NotWithinDays(n),
                    } if *n > 3650 => return Err(invalid("Days must be at most 3650")),
                    _ => {}
                }
            }
        }
    }
    Ok(())
}
/// Play = completed OR >=30 seconds, for every outcome. Skip = skipped AND <30 seconds.
/// Last played is the maximum started_at of qualifying plays (never checkpoint/end time).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub plays: u64,
    pub skips: u64,
    pub last_played: Option<i64>,
}
impl Stats {
    pub fn record(&mut self, outcome: crate::history::Outcome, played_s: f64, started_at: i64) {
        if outcome == crate::history::Outcome::Completed || played_s >= 30. {
            self.plays += 1;
            self.last_played = Some(self.last_played.map_or(started_at, |t| t.max(started_at)));
        } else if outcome == crate::history::Outcome::Skipped && played_s < 30. {
            self.skips += 1;
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Quality {
    pub index_complete: bool,
    pub index_partial_sources: usize,
    pub history_enabled: bool,
    pub recording_since: Option<i64>,
}
impl Quality {
    pub fn new(coverage: &Coverage, history_enabled: bool, recording_since: Option<i64>) -> Self {
        Self {
            index_complete: coverage.complete,
            index_partial_sources: coverage.partial + coverage.failed + coverage.pending,
            history_enabled,
            recording_since,
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Match {
    pub track: Track,
    pub reason: String,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Evaluation {
    pub matches: Vec<Match>,
    pub total: usize,
    pub quality: Quality,
}
struct Candidate<'a> {
    row: &'a IndexedTrack,
    stats: Stats,
    title: String,
    artists: Vec<String>,
    album: Option<String>,
    random: u64,
}
fn lowercase(g: &mut Group) {
    for n in &mut g.items {
        match n {
            Node::Group(g) => lowercase(g),
            Node::Condition(
                Condition::Artist { text, .. }
                | Condition::Title { text, .. }
                | Condition::Album { text, .. },
            ) => *text = text.to_lowercase(),
            _ => {}
        }
    }
}
fn satisfies(c: &Condition, t: &Candidate<'_>, now: i64) -> bool {
    match c {
        Condition::Liked { value } => t.row.liked == *value,
        Condition::InPlaylist {
            playlist_id,
            negate,
        } => t.row.playlists.contains(playlist_id) != *negate,
        Condition::InLibrarySongs { value } => t.row.in_library_songs == *value,
        Condition::Artist { op, text } => match op {
            ArtistOp::Is => t.artists.iter().any(|a| a == text),
            ArtistOp::IsNot => !t.artists.iter().any(|a| a == text),
            ArtistOp::Contains => t.artists.iter().any(|a| a.contains(text)),
        },
        Condition::Title { op, text } => t.title.contains(text) == (*op == TitleOp::Contains),
        Condition::Album { op, text } => t.album.as_ref().is_some_and(|a| match op {
            AlbumOp::Is => a == text,
            AlbumOp::Contains => a.contains(text),
        }),
        Condition::Duration { op, seconds } => {
            t.row.metadata.duration_s.is_some_and(|s| match op {
                DurationOp::ShorterThan => s < *seconds,
                DurationOp::LongerThan => s > *seconds,
            })
        }
        Condition::Plays { op, n } => match op {
            PlaysOp::AtLeast => t.stats.plays >= u64::from(*n),
            PlaysOp::AtMost => t.stats.plays <= u64::from(*n),
            PlaysOp::Exactly => t.stats.plays == u64::from(*n),
        },
        Condition::Skips { op, n } => match op {
            SkipsOp::AtLeast => t.stats.skips >= u64::from(*n),
            SkipsOp::AtMost => t.stats.skips <= u64::from(*n),
        },
        Condition::LastPlayed { op } => {
            let within = |n: u32| {
                t.stats
                    .last_played
                    .is_some_and(|t| t >= now.saturating_sub(i64::from(n) * 86400))
            };
            match op {
                LastPlayedOp::WithinDays(n) => within(*n),
                LastPlayedOp::NotWithinDays(n) => !within(*n),
                LastPlayedOp::Never => t.stats.last_played.is_none(),
            }
        }
    }
}
/// Empty All matches everything; empty Any matches nothing (the flat editor rejects a top-level one).
fn group_matches(g: &Group, t: &Candidate<'_>, now: i64) -> bool {
    let matches = |n: &Node| match n {
        Node::Group(g) => group_matches(g, t, now),
        Node::Condition(c) => satisfies(c, t, now),
    };
    match g.mode {
        Mode::All => g.items.iter().all(matches),
        Mode::Any => g.items.iter().any(matches),
    }
}
fn reason(c: &Condition, t: &Candidate<'_>, now: i64) -> String {
    match c {
        Condition::Liked { value } => if *value { "Liked" } else { "Not liked" }.into(),
        Condition::InPlaylist { negate, .. } => if *negate {
            "Outside selected playlist"
        } else {
            "In selected playlist"
        }
        .into(),
        Condition::InLibrarySongs { value } => if *value {
            "In library songs"
        } else {
            "Outside library songs"
        }
        .into(),
        Condition::Artist { op, text } => format!(
            "Artist {} '{text}'",
            match op {
                ArtistOp::Is => "is",
                ArtistOp::IsNot => "is not",
                ArtistOp::Contains => "contains",
            }
        ),
        Condition::Title { op, text } => format!(
            "Title {} '{text}'",
            if *op == TitleOp::Contains {
                "contains"
            } else {
                "does not contain"
            }
        ),
        Condition::Album { op, text } => format!(
            "Album {} '{text}'",
            if *op == AlbumOp::Is { "is" } else { "contains" }
        ),
        Condition::Duration { .. } => {
            let s = t.row.metadata.duration_s.unwrap_or(0);
            format!("{}:{:02}", s / 60, s % 60)
        }
        Condition::Plays { .. } => format!("{} plays", t.stats.plays),
        Condition::Skips { .. } => format!("{} skips", t.stats.skips),
        Condition::LastPlayed { .. } => t.stats.last_played.map_or_else(
            || "Never played".into(),
            |s| {
                format!(
                    "last played {} days ago",
                    now.saturating_sub(s).max(0) / 86400
                )
            },
        ),
    }
}
// Return whether a satisfied condition was omitted by the collection budget.
fn reasons(g: &Group, t: &Candidate<'_>, now: i64, out: &mut Vec<String>) -> bool {
    for node in &g.items {
        match node {
            Node::Group(g) if group_matches(g, t, now) => {
                if reasons(g, t, now, out) {
                    return true;
                }
            }
            Node::Condition(c) if satisfies(c, t, now) => {
                if out.iter().map(|s| s.chars().count() + 3).sum::<usize>() >= 80 {
                    return true;
                }
                out.push(reason(c, t, now));
            }
            _ => {}
        }
    }
    false
}
fn random_key(seed: u64, id: &str) -> u64 {
    let mut x = seed ^ 0xcbf2_9ce4_8422_2325;
    for b in id.bytes() {
        x = (x ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}
pub fn evaluate(
    rows: &[IndexedTrack],
    stats: &HashMap<String, Stats>,
    rules: &SmartPlaylist,
    now: i64,
    seed: u64,
    quality: Quality,
) -> Result<Evaluation, Validation> {
    let mut rules = rules.normalized()?;
    lowercase(&mut rules.root);
    let mut matches: Vec<_> = rows
        .iter()
        .map(|row| Candidate {
            row,
            stats: stats
                .get(&row.metadata.video_id)
                .copied()
                .unwrap_or_default(),
            title: row.metadata.title.to_lowercase(),
            artists: row
                .metadata
                .artists
                .iter()
                .map(|a| a.name.to_lowercase())
                .collect(),
            album: row.metadata.album.as_ref().map(|a| a.to_lowercase()),
            random: random_key(seed, &row.metadata.video_id),
        })
        .filter(|t| group_matches(&rules.root, t, now))
        .collect();
    let total = matches.len();
    matches.sort_unstable_by(|a, b| {
        let order = match rules.sort {
            Sort::Random => a.random.cmp(&b.random),
            Sort::MostPlayed => b.stats.plays.cmp(&a.stats.plays),
            Sort::LeastPlayed => a.stats.plays.cmp(&b.stats.plays),
            Sort::RecentlyPlayed => b.stats.last_played.cmp(&a.stats.last_played),
            Sort::TitleAz => a.title.cmp(&b.title),
            Sort::DurationAsc => a
                .row
                .metadata
                .duration_s
                .unwrap_or(u32::MAX)
                .cmp(&b.row.metadata.duration_s.unwrap_or(u32::MAX)),
            Sort::DurationDesc => b.row.metadata.duration_s.cmp(&a.row.metadata.duration_s),
        };
        order.then_with(|| a.row.metadata.video_id.cmp(&b.row.metadata.video_id))
    });
    matches.truncate(rules.limit.map_or(matches.len(), |n| n as usize));
    Ok(Evaluation {
        total,
        quality,
        matches: matches
            .into_iter()
            .map(|t| {
                let mut parts = vec![];
                let omitted = reasons(&rules.root, &t, now, &mut parts);
                let mut reason = if parts.is_empty() {
                    "All indexed songs".into()
                } else {
                    parts.join(" · ")
                };
                if omitted || reason.chars().count() > 80 {
                    reason = reason.chars().take(79).chain(['…']).collect();
                }
                Match {
                    track: t.row.metadata.track(),
                    reason,
                }
            })
            .collect(),
    })
}
#[cfg(test)]
mod tests;
