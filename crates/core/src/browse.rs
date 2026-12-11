//! Browse and library data (spec §4.1): the shapes the bridge returns, mirrored exactly.

use serde::{Deserialize, Serialize};

use crate::models::{ArtistRef, Track};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LikeStatus {
    Like,
    Dislike,
    Indifferent,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LikeStatusReply {
    pub status: Option<LikeStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Item {
    Song(Track),
    Video(Track),
    Album(AlbumSummary),
    Playlist(PlaylistSummary),
    Artist(ArtistSummary),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumSummary {
    pub id: String,
    pub title: String,
    pub artists: Vec<ArtistRef>,
    pub year: Option<String>,
    pub album_type: Option<String>,
    pub thumbnail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistSummary {
    pub id: String,
    pub title: String,
    pub author: Option<String>,
    pub item_count: Option<String>,
    pub thumbnail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistSummary {
    pub id: String,
    pub name: String,
    pub subscribers: Option<String>,
    pub thumbnail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchFilter {
    Songs,
    Videos,
    Albums,
    Artists,
    Playlists,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LibrarySection {
    Playlists,
    Albums,
    Artists,
    Songs,
}

impl SearchFilter {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Songs => "songs",
            Self::Videos => "videos",
            Self::Albums => "albums",
            Self::Artists => "artists",
            Self::Playlists => "playlists",
        }
    }
}

impl LibrarySection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Playlists => "playlists",
            Self::Albums => "albums",
            Self::Artists => "artists",
            Self::Songs => "songs",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ShelfMore {
    Browse { id: String, params: Option<String> },
    Playlist { id: String },
    Search { filter: SearchFilter },
    Cursor { cursor: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shelf {
    pub title: String,
    pub items: Vec<Item>,
    pub more: Option<ShelfMore>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomePage {
    pub shelves: Vec<Shelf>,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchPage {
    pub query: String,
    pub corrected_query: Option<String>,
    pub shelves: Vec<Shelf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemList {
    pub items: Vec<Item>,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestions {
    pub queries: Vec<String>,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistEntry {
    pub track: Track,
    pub set_video_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistPage {
    pub id: String,
    pub title: String,
    pub author: Option<String>,
    pub description: Option<String>,
    pub track_count: Option<String>,
    pub thumbnail: Option<String>,
    pub editable: bool,
    pub entries: Vec<PlaylistEntry>,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumPage {
    pub id: String,
    pub title: String,
    pub artists: Vec<ArtistRef>,
    pub year: Option<String>,
    pub album_type: Option<String>,
    pub thumbnail: Option<String>,
    pub track_count: Option<String>,
    pub duration_text: Option<String>,
    pub playlist_id: Option<String>,
    pub tracks: Vec<Track>,
    pub shelves: Vec<Shelf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistPage {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub subscribers: Option<String>,
    pub thumbnail: Option<String>,
    pub shelves: Vec<Shelf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryPage {
    pub shelves: Vec<Shelf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MorePage {
    #[serde(default)]
    pub items: Vec<Item>,
    #[serde(default)]
    pub entries: Vec<PlaylistEntry>,
    #[serde(default)]
    pub shelves: Vec<Shelf>,
    pub cursor: Option<String>,
}

/// Cursors belong to one bridge session; cached pages never keep them.
pub trait Paged {
    fn without_cursor(self) -> Self;
}

impl Paged for HomePage {
    fn without_cursor(mut self) -> Self {
        strip_shelf_cursors(&mut self.shelves);
        Self {
            cursor: None,
            ..self
        }
    }
}

impl Paged for ItemList {
    fn without_cursor(self) -> Self {
        Self {
            cursor: None,
            ..self
        }
    }
}

impl Paged for PlaylistPage {
    fn without_cursor(self) -> Self {
        Self {
            cursor: None,
            ..self
        }
    }
}

impl Paged for AlbumPage {
    fn without_cursor(mut self) -> Self {
        strip_shelf_cursors(&mut self.shelves);
        self
    }
}

impl Paged for ArtistPage {
    fn without_cursor(mut self) -> Self {
        strip_shelf_cursors(&mut self.shelves);
        self
    }
}

impl Paged for HistoryPage {
    fn without_cursor(mut self) -> Self {
        strip_shelf_cursors(&mut self.shelves);
        self
    }
}

fn strip_shelf_cursors(shelves: &mut [Shelf]) {
    for shelf in shelves {
        if matches!(shelf.more, Some(ShelfMore::Cursor { .. })) {
            shelf.more = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_status_wire_names() {
        assert_eq!(
            serde_json::from_str::<LikeStatus>("\"INDIFFERENT\"").unwrap(),
            LikeStatus::Indifferent
        );
        assert!(serde_json::from_str::<LikeStatus>("\"like\"").is_err());
        for (status, wire) in [
            (LikeStatus::Like, "LIKE"),
            (LikeStatus::Dislike, "DISLIKE"),
            (LikeStatus::Indifferent, "INDIFFERENT"),
        ] {
            assert_eq!(
                serde_json::to_value(status).unwrap(),
                serde_json::json!(wire)
            );
            assert_eq!(
                serde_json::from_value::<LikeStatus>(serde_json::json!(wire)).unwrap(),
                status
            );
        }
    }
}
