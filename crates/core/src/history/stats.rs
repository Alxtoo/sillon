//! Streaming listening statistics. Input is ordered by (started_at, id); a record belongs
//! to its start's local day, including plays crossing midnight. No full rows survive
//! the pass: counters/metadata scale with distinct tracks and artist identities.
use crate::models::{AlbumRef, ArtistRef, Track};
use rustc_hash::FxHashMap;
use std::{borrow::Cow, collections::BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct CivilDate {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}
impl CivilDate {
    /// Gregorian civil date expressed as days since 1970-01-01.
    pub fn ordinal(self) -> i64 {
        let y = i64::from(self.year) - i64::from(self.month <= 2);
        let era = y.div_euclid(400);
        let yo = y - era * 400;
        let m = i64::from(self.month) + if self.month > 2 { -3 } else { 9 };
        era * 146097 + yo * 365 + yo / 4 - yo / 100 + (153 * m + 2) / 5 + i64::from(self.day)
            - 1
            - 719468
    }
    pub fn from_ordinal(day: i64) -> Self {
        let z = day + 719468;
        let era = z.div_euclid(146097);
        let doe = z - era * 146097;
        let yo = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let doy = doe - (365 * yo + yo / 4 - yo / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = mp + if mp < 10 { 3 } else { -9 };
        Self {
            year: (yo + era * 400 + i64::from(m <= 2)) as i32,
            month: m as u32,
            day: d as u32,
        }
    }
    pub fn iso(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
    pub fn month_index(self) -> i64 {
        i64::from(self.year) * 12 + i64::from(self.month) - 1
    }
    pub fn from_month(month: i64) -> Self {
        Self {
            year: month.div_euclid(12) as i32,
            month: month.rem_euclid(12) as u32 + 1,
            day: 1,
        }
    }
    pub fn month_label(self) -> String {
        format!("{} {}", MONTHS[(self.month - 1) as usize], self.year)
    }
    pub fn day_label(self) -> String {
        format!(
            "{} {} {}",
            ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
                [(self.ordinal() + 3).rem_euclid(7) as usize],
            self.day,
            MONTHS[(self.month - 1) as usize]
        )
    }
    fn day_label_in(self, year: i32) -> String {
        let label = self.day_label();
        if self.year == year {
            label
        } else {
            format!("{label} {}", self.year)
        }
    }
}
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
pub trait LocalCalendar {
    fn date(&self, unix: i64) -> CivilDate;
    fn today(&self, now: i64) -> CivilDate {
        self.date(now)
    }
}

/// Only the columns needed by aggregation; a borrowed SQLite row can supply these.
pub struct Record<'a> {
    pub video_id: &'a str,
    pub title: &'a str,
    pub artist: &'a str,
    pub artist_id: Option<&'a str>,
    pub album: Option<&'a str>,
    pub duration_s: Option<f64>,
    pub started_at: i64,
    pub played_s: f64,
    pub outcome: &'a str,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Totals {
    pub seconds: f64,
    pub plays: u64,
    pub songs: usize,
    pub artists: usize,
    pub completed: u64,
    pub skips: u64,
    pub first: u64,
    pub repeats: u64,
}
impl Totals {
    pub fn completion_rate(&self) -> Option<f64> {
        ratio(self.completed, self.plays)
    }
    pub fn skip_rate(&self) -> Option<f64> {
        ratio(self.skips, self.plays + self.skips)
    }
}
fn ratio(n: u64, d: u64) -> Option<f64> {
    (d != 0).then(|| n as f64 / d as f64)
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Count {
    pub plays: u64,
    pub seconds: f64,
    pub recent: i64,
}
#[derive(Clone, Debug, PartialEq)]
pub struct TopTrack {
    pub track: Track,
    pub count: Count,
}
#[derive(Clone, Debug, PartialEq)]
pub struct TopArtist {
    pub name: String,
    pub id: Option<String>,
    pub count: Count,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Bucket {
    pub label: String,
    pub seconds: f64,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Period {
    /// First local day for a calendar-month recap. Rolling periods have no month.
    pub month: Option<CivilDate>,
    pub totals: Totals,
    pub buckets: Vec<Bucket>,
    pub tracks: Vec<TopTrack>,
    pub artists: Vec<TopArtist>,
    /// Calendar months pooled into `buckets[0]` ("Before …"); 0 when no bucket is pooled.
    pub pooled_months: u32,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    pub periods: [Period; 4],
    /// This month so far, then the previous calendar month.
    pub recaps: [Period; 2],
    pub recording_since: Option<CivilDate>,
    pub current_streak: u64,
    pub longest_streak: u64,
}
impl Stats {
    pub fn period(&self, index: usize) -> &Period {
        self.periods
            .get(index)
            .unwrap_or_else(|| &self.recaps[index - self.periods.len()])
    }
}
struct Song {
    track: Track,
    played: bool,
    counts: [Count; 6],
}
struct Artist {
    name: String,
    id: Option<String>,
    counts: [Count; 6],
}
pub struct Aggregator<'a, C> {
    calendar: &'a C,
    today: i64,
    starts: [i64; 3],
    week: i64,
    month: i64,
    result: Stats,
    // Dense storage keeps selection and destruction sequential at high cardinality.
    songs: Vec<Song>,
    artists: Vec<Artist>,
    song_indices: FxHashMap<String, usize>,
    artist_ids: FxHashMap<String, usize>,
    artist_names: FxHashMap<String, usize>,
    last_day: Option<i64>,
    pending_days: BTreeSet<i64>,
    streak: u64,
}
fn buckets(labels: impl Iterator<Item = String>) -> Vec<Bucket> {
    labels.map(|label| Bucket { label, seconds: 0. }).collect()
}
fn monday(day: i64) -> i64 {
    day - (day + 3).rem_euclid(7)
}
impl<'a, C: LocalCalendar> Aggregator<'a, C> {
    pub fn new(calendar: &'a C, now: i64) -> Self {
        let today = calendar.today(now);
        let day = today.ordinal();
        let starts = [day - 6, day - 29, day - 364];
        let week = monday(starts[2]);
        let month = today.month_index() - 59;
        let mut result = Stats::default();
        let mut end = day;
        for (offset, recap) in result.recaps.iter_mut().enumerate() {
            let first = CivilDate::from_month(today.month_index() - offset as i64);
            recap.month = Some(first);
            recap.buckets =
                buckets((first.ordinal()..=end).map(|d| CivilDate::from_ordinal(d).day_label()));
            end = first.ordinal() - 1;
        }
        for (i, start) in starts[..2].iter().enumerate() {
            result.periods[i].buckets = buckets(
                (*start..=day).map(|d| CivilDate::from_ordinal(d).day_label_in(today.year)),
            );
        }
        result.periods[2].buckets = buckets((week..=day).step_by(7).map(|d| {
            format!(
                "Week of {}",
                CivilDate::from_ordinal(d).day_label_in(today.year)
            )
        }));
        result.periods[3].buckets = buckets(
            std::iter::once(format!(
                "Before {}",
                CivilDate::from_month(month).month_label()
            ))
            .chain((month..=today.month_index()).map(|m| CivilDate::from_month(m).month_label())),
        );
        Self {
            calendar,
            today: day,
            starts,
            week,
            month,
            result,
            songs: Vec::new(),
            artists: Vec::new(),
            song_indices: FxHashMap::default(),
            artist_ids: FxHashMap::default(),
            artist_names: FxHashMap::default(),
            last_day: None,
            pending_days: BTreeSet::new(),
            streak: 0,
        }
    }
    pub fn push(&mut self, row: Record<'_>) {
        let artist_id = row.artist_id.map(str::trim).filter(|id| !id.is_empty());
        let date = self.calendar.date(row.started_at);
        let day = date.ordinal();
        // Future local days do not belong to periods ending today.
        if day > self.today {
            return;
        }
        self.result.recording_since =
            Some(self.result.recording_since.map_or(date, |d| d.min(date)));
        // Shared listening-stats definitions: completed OR >=30s is a play; skipped <30s is a skip.
        let play = row.outcome == "completed" || row.played_s >= 30.;
        let skip = row.outcome == "skipped" && row.played_s < 30.;
        let seconds = if row.played_s.is_nan() {
            0.
        } else {
            row.played_s.clamp(0., 21600.)
        };
        if play {
            // UTC is ordered, but a midnight timezone rollback can revisit a civil
            // day. Three pending dates cover real timezone offset changes (<48h),
            // without retaining an unbounded set of historical dates.
            self.pending_days.insert(day);
            if self.pending_days.len() > 3 {
                let oldest = self.pending_days.pop_first().unwrap();
                self.streak_day(oldest);
            }
        }
        let song_index = match self.song_indices.get(row.video_id) {
            Some(&index) => index,
            None => {
                let index = self.songs.len();
                self.song_indices.insert(row.video_id.to_owned(), index);
                self.songs.push(Song {
                    track: Track {
                        video_id: row.video_id.into(),
                        title: String::new(),
                        artists: vec![],
                        album: None,
                        duration_s: None,
                        thumbnail: None,
                    },
                    played: false,
                    counts: Default::default(),
                });
                index
            }
        };
        let song = &mut self.songs[song_index];
        // Ordered input makes exactly the first qualifying row the first listen,
        // even when distinct plays share the same whole-second timestamp.
        let first = play && !song.played;
        song.played |= play;
        song.track.title = row.title.into();
        song.track.artists = vec![ArtistRef {
            name: row.artist.into(),
            id: artist_id.map(str::to_owned),
        }];
        song.track.album = row.album.map(|name| AlbumRef {
            name: name.into(),
            id: None,
        });
        song.track.duration_s = row
            .duration_s
            .filter(|d| d.is_finite() && *d >= 0.)
            .map(|d| d as u32);
        // Keep ID and text namespaces separate; ID lookups need no temporary String.
        let (artist_indices, artist_key) = match artist_id {
            Some(id) => (&mut self.artist_ids, Cow::Borrowed(id)),
            None => (
                &mut self.artist_names,
                Cow::Owned(row.artist.trim().to_lowercase()),
            ),
        };
        let artist_index = match artist_indices.get(artist_key.as_ref()) {
            Some(&index) => index,
            None => {
                let index = self.artists.len();
                artist_indices.insert(artist_key.into_owned(), index);
                self.artists.push(Artist {
                    name: String::new(),
                    id: artist_id.map(str::to_owned),
                    counts: Default::default(),
                });
                index
            }
        };
        let artist = &mut self.artists[artist_index];
        artist.name = row.artist.trim().into();
        for (i, p) in self
            .result
            .periods
            .iter_mut()
            .chain(&mut self.result.recaps)
            .enumerate()
        {
            if (i < 3 && day < self.starts[i])
                || p.month
                    .is_some_and(|m| m.year != date.year || m.month != date.month)
            {
                continue;
            }
            p.totals.seconds += seconds;
            p.totals.plays += u64::from(play);
            p.totals.completed += u64::from(row.outcome == "completed");
            p.totals.skips += u64::from(skip);
            p.totals.first += u64::from(first);
            p.totals.repeats += u64::from(play && !first);
            for count in [&mut song.counts[i], &mut artist.counts[i]] {
                count.plays += u64::from(play);
                count.seconds += seconds;
                count.recent = row.started_at;
            }
            let bucket = match i {
                0 | 1 => (day - self.starts[i]) as usize,
                2 => ((day - self.week) / 7) as usize,
                3 => (date.month_index() - self.month + 1).max(0) as usize,
                _ => (date.day - 1) as usize,
            };
            p.buckets[bucket].seconds += seconds;
        }
    }
    pub fn finish(mut self) -> Stats {
        while let Some(day) = self.pending_days.pop_first() {
            self.streak_day(day);
        }
        if self.last_day.is_some_and(|d| d >= self.today - 1) {
            self.result.current_streak = self.streak;
        }
        let first_month = self
            .result
            .recording_since
            .map_or(self.today, CivilDate::ordinal);
        let first_month = CivilDate::from_ordinal(first_month).month_index();
        if first_month < self.month {
            self.result.periods[3].pooled_months = (self.month - first_month + 1) as u32;
            let oldest = self.result.periods[3].buckets.remove(1);
            self.result.periods[3].buckets[0].seconds += oldest.seconds;
            self.result.periods[3].buckets[0].label = format!(
                "Before {}",
                CivilDate::from_month(self.month + 1).month_label()
            );
        } else {
            let trim = (first_month - self.month + 1).clamp(1, 60) as usize;
            self.result.periods[3].buckets.drain(..trim);
        }
        for (i, p) in self
            .result
            .periods
            .iter_mut()
            .chain(&mut self.result.recaps)
            .enumerate()
        {
            let mut tracks: Vec<_> = self
                .songs
                .iter()
                .filter(|s| s.counts[i].plays > 0)
                .collect();
            let mut artists: Vec<_> = self
                .artists
                .iter()
                .filter(|a| a.counts[i].plays > 0)
                .collect();
            p.totals.songs = tracks.len();
            p.totals.artists = artists.len();
            top_ten(&mut tracks, |a, b| {
                rank(&a.counts[i], &b.counts[i])
                    .then_with(|| a.track.video_id.cmp(&b.track.video_id))
            });
            top_ten(&mut artists, |a, b| {
                rank(&a.counts[i], &b.counts[i])
                    .then_with(|| a.id.cmp(&b.id))
                    .then_with(|| a.name.cmp(&b.name))
            });
            p.tracks = tracks
                .into_iter()
                .map(|s| TopTrack {
                    track: s.track.clone(),
                    count: s.counts[i].clone(),
                })
                .collect();
            p.artists = artists
                .into_iter()
                .map(|a| TopArtist {
                    name: a.name.clone(),
                    id: a.id.clone(),
                    count: a.counts[i].clone(),
                })
                .collect();
        }
        self.result
    }
    fn streak_day(&mut self, day: i64) {
        self.streak = if self.last_day == Some(day - 1) {
            self.streak + 1
        } else {
            1
        };
        self.last_day = Some(day);
        self.result.longest_streak = self.result.longest_streak.max(self.streak);
    }
}
// Select on borrowed entries; only ten winners are sorted and cloned per period.
fn top_ten<T>(items: &mut Vec<T>, mut compare: impl FnMut(&T, &T) -> std::cmp::Ordering) {
    if items.len() > 10 {
        items.select_nth_unstable_by(10, &mut compare);
        items.truncate(10);
    }
    items.sort_unstable_by(compare);
}
fn rank(a: &Count, b: &Count) -> std::cmp::Ordering {
    b.plays
        .cmp(&a.plays)
        .then_with(|| b.seconds.total_cmp(&a.seconds))
        .then_with(|| b.recent.cmp(&a.recent))
}
pub fn aggregate<'a, C: LocalCalendar>(
    rows: impl IntoIterator<Item = Record<'a>>,
    calendar: &C,
    now: i64,
) -> Stats {
    let mut agg = Aggregator::new(calendar, now);
    for row in rows {
        agg.push(row);
    }
    agg.finish()
}

#[cfg(test)]
mod tests;
