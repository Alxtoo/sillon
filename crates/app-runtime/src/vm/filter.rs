//! Visit-local song filtering. Original section/index coordinates survive projection.
use super::nav::{LibraryTab, Route};
use super::pages::{FlatRow, Section};
use ytm_core::models::Track;

pub const MAX_CHARS: usize = 200;
pub const MAX_PAGES: usize = 50;
pub const MAX_ROWS: usize = 5_000;

pub fn label(route: &Route) -> &'static str {
    match route {
        Route::Playlist(_) | Route::SmartPlaylist(_) => "Filter songs in this playlist",
        Route::Album(_) => "Filter songs in this album",
        Route::Library(LibraryTab::Liked) => "Filter songs in Liked songs",
        Route::Library(LibraryTab::Songs) => "Filter songs in Library songs",
        Route::Library(LibraryTab::Playlists) => "Filter playlists",
        _ => "",
    }
}

pub fn normalize(text: &str) -> String {
    text.trim()
        .chars()
        .take(MAX_CHARS)
        .collect::<String>()
        .trim_end()
        .to_owned()
}

#[derive(Default)]
pub struct Matcher {
    tokens: Vec<String>,
}

impl Matcher {
    pub fn matches_text(&self, fields: &[&str]) -> bool {
        let fields: Vec<_> = fields.iter().map(|s| s.to_lowercase()).collect();
        self.tokens
            .iter()
            .all(|token| fields.iter().any(|s| s.contains(token)))
    }
    pub fn new(query: &str) -> Self {
        Self {
            tokens: normalize(query)
                .to_lowercase()
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
        }
    }

    pub fn matches(&self, track: &Track) -> bool {
        if self.tokens.is_empty() {
            return true;
        }
        let title = track.title.to_lowercase();
        let artists: Vec<_> = track
            .artists
            .iter()
            .map(|a| a.name.to_lowercase())
            .collect();
        let album = track
            .album
            .as_ref()
            .map(|a| a.name.to_lowercase())
            .unwrap_or_default();
        self.tokens.iter().all(|token| {
            title.contains(token)
                || artists.iter().any(|artist| artist.contains(token))
                || album.contains(token)
        })
    }

    pub fn visible(&self, row: &FlatRow) -> bool {
        match row {
            FlatRow::Row { row, .. } => row.track.as_ref().is_none_or(|track| self.matches(track)),
            _ => true,
        }
    }
}

pub fn count(sections: &[Section]) -> usize {
    sections
        .iter()
        .map(|section| match section {
            Section::Rows { rows, .. } => rows.iter().filter(|r| r.track.is_some()).count(),
            _ => 0,
        })
        .sum()
}

// Playlist headers carry provider-formatted text; use the same comma grouping for local counts.
pub fn format_count(count: usize) -> String {
    let digits = count.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct View {
    pub visit: u64,
    pub label: &'static str,
    pub status: String,
    pub retry: bool,
    pub first_row: Option<usize>,
}

#[derive(Default)]
pub(super) struct State {
    pub text: String,
    pub query: String,
    pub matcher: Matcher,
    pub edit: u64,
    pub ticket: u64,
    pub pages: usize,
    pub capped: bool,
    pub failed: bool,
    pub task: Option<tokio::task::AbortHandle>,
    pub debounce: Option<tokio::task::AbortHandle>,
}

impl State {
    pub fn active(&self) -> bool {
        !self.text.is_empty()
    }
    pub fn cancel(&mut self) {
        self.ticket += 1;
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ytm_core::models::{AlbumRef, ArtistRef};

    fn song() -> Track {
        Track {
            video_id: "fake-track".into(),
            title: "ÉTÉ Live".into(),
            artists: vec![
                ArtistRef {
                    name: "Björk".into(),
                    id: None,
                },
                ArtistRef {
                    name: "Guest".into(),
                    id: None,
                },
            ],
            album: Some(AlbumRef {
                name: "Debut".into(),
                id: None,
            }),
            duration_s: None,
            thumbnail: None,
        }
    }

    #[test]
    fn tokens_unicode_artists_and_literal_substrings() {
        for query in ["été BJÖRK debut guest", "  \t", "", "live guest", "éT"] {
            assert!(Matcher::new(query).matches(&song()), "{query}");
        }
        for query in ["ete", "live missing", "björkguest", "É.*"] {
            assert!(!Matcher::new(query).matches(&song()), "{query}");
        }
    }

    #[test]
    fn trim_and_cap_unicode_characters() {
        assert_eq!(normalize("  song \n"), "song");
        assert_eq!(
            normalize(&format!(" {}x ", "😀".repeat(200))),
            "😀".repeat(200)
        );
        assert_eq!(normalize(&"x".repeat(201)).len(), 200);
    }

    #[test]
    fn match_five_thousand_rows() {
        let rows = vec![song(); MAX_ROWS];
        let matcher = Matcher::new("été guest debut");
        let start = std::time::Instant::now();
        assert_eq!(rows.iter().filter(|r| matcher.matches(r)).count(), MAX_ROWS);
        let elapsed = start.elapsed();
        eprintln!("filter 5000 rows: {elapsed:?}");
        if !cfg!(debug_assertions) {
            assert!(elapsed < std::time::Duration::from_millis(5));
        }
    }
}
