//! What clicks and menu entries do, decided from page sections.

use ytm_core::browse::ShelfMore;
use ytm_core::models::Track;

use crate::vm::nav::Route;
use crate::vm::pages::Section;
use crate::vm::rows::{Row, RowKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    Play,
    PlayNext,
    AddToQueue,
    Radio,
    Like,
    AddToPlaylist,
    RemoveFromPlaylist,
    GoAlbum,
    GoArtist,
    Pin,
}

impl MenuAction {
    /// The row action ids sent by the frontend.
    pub fn parse(id: &str) -> Option<Self> {
        Some(match id {
            "play" => Self::Play,
            "play-next" => Self::PlayNext,
            "add-to-queue" => Self::AddToQueue,
            "radio" => Self::Radio,
            "like" => Self::Like,
            "add-to-playlist" => Self::AddToPlaylist,
            "remove-from-playlist" => Self::RemoveFromPlaylist,
            "go-album" => Self::GoAlbum,
            "go-artist" => Self::GoArtist,
            "pin" => Self::Pin,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Activation {
    Play { tracks: Vec<Track>, start: usize },
    Open(Route),
    Nothing,
}

pub fn open_route(row: &Row) -> Option<Route> {
    match row.kind {
        RowKind::Album => Some(Route::Album(row.id.clone())),
        RowKind::Playlist => Some(Route::Playlist(row.id.clone())),
        RowKind::Folder => Some(Route::PlaylistFolder(row.id.clone())),
        RowKind::UnavailablePlaylist => None,
        RowKind::Artist => Some(Route::Artist(row.id.clone())),
        RowKind::Song | RowKind::Video => None,
    }
}

/// A single row on its own: play just it (radio follows), or open it.
pub fn single(row: &Row) -> Activation {
    match (&row.track, open_route(row)) {
        (Some(track), _) if row.is_playable() => Activation::Play {
            tracks: vec![track.clone()],
            start: 0,
        },
        (_, Some(route)) => Activation::Open(route),
        _ => Activation::Nothing,
    }
}

/// A row inside a section. In a playable list, the whole list is queued from that row.
pub fn activation(sections: &[Section], section: usize, index: usize) -> Activation {
    let Some(Section::Rows { rows, list }) = sections.get(section) else {
        return Activation::Nothing;
    };
    let Some(row) = rows.get(index) else {
        return Activation::Nothing;
    };
    if !*list || !row.is_playable() {
        return single(row);
    }
    let start = rows[..index].iter().filter(|r| r.is_playable()).count();
    let tracks = rows
        .iter()
        .filter(|r| r.is_playable())
        .filter_map(|r| r.track.clone())
        .collect();
    Activation::Play { tracks, start }
}

/// Where "See all" goes. A search filter only makes sense with the current query.
pub fn more_route(
    more: &ShelfMore,
    title: &str,
    query: Option<&str>,
    origin: &Route,
) -> Option<Route> {
    match more {
        ShelfMore::Browse { id, params } => Some(Route::Shelf {
            id: id.clone(),
            params: params.clone(),
            title: title.to_owned(),
        }),
        ShelfMore::Playlist { id } => Some(Route::Playlist(id.clone())),
        ShelfMore::Search { filter } => query.map(|q| Route::Search {
            query: q.to_owned(),
            filter: Some(*filter),
        }),
        ShelfMore::Cursor { cursor } => Some(Route::More {
            cursor: cursor.clone(),
            title: title.to_owned(),
            origin: Box::new(origin.clone()),
        }),
    }
}

/// The page's main track list: the first section of rows that holds playable tracks.
pub fn list_tracks(sections: &[Section]) -> Vec<Track> {
    sections
        .iter()
        .find_map(|s| match s {
            Section::Rows { rows, .. } if rows.iter().any(Row::is_playable) => Some(
                rows.iter()
                    .filter(|r| r.is_playable())
                    .filter_map(|r| r.track.clone())
                    .collect(),
            ),
            _ => None,
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ytm_core::models::Track;

    fn song(id: &str) -> Row {
        Row::from_track(&Track {
            video_id: id.into(),
            title: id.into(),
            artists: vec![],
            album: None,
            duration_s: None,
            thumbnail: None,
        })
    }

    #[test]
    fn list_rows_queue_the_list_and_others_play_alone() {
        let album = Row {
            kind: RowKind::Album,
            id: "MPREx".into(),
            track: None,
            ..song("x")
        };
        let sections = vec![Section::Rows {
            rows: vec![song("a"), album.clone(), song("b"), song("c")],
            list: true,
        }];
        assert_eq!(
            activation(&sections, 0, 2),
            Activation::Play {
                tracks: vec![
                    song("a").track.unwrap(),
                    song("b").track.unwrap(),
                    song("c").track.unwrap()
                ],
                start: 1
            }
        );
        assert_eq!(
            activation(&sections, 0, 1),
            Activation::Open(Route::Album("MPREx".into()))
        );
        let shelf = vec![Section::Rows {
            rows: vec![song("a"), song("b")],
            list: false,
        }];
        assert!(
            matches!(activation(&shelf, 0, 1), Activation::Play { tracks, start: 0 } if tracks.len() == 1)
        );
        assert_eq!(activation(&shelf, 3, 0), Activation::Nothing);
        assert_eq!(
            MenuAction::parse("remove-from-playlist"),
            Some(MenuAction::RemoveFromPlaylist)
        );
        assert_eq!(MenuAction::parse("rm -rf"), None);
    }

    #[test]
    fn see_all_targets() {
        use ytm_core::browse::SearchFilter;
        assert_eq!(
            more_route(
                &ShelfMore::Search {
                    filter: SearchFilter::Songs
                },
                "Songs",
                None,
                &Route::Home
            ),
            None
        );
        assert_eq!(
            more_route(
                &ShelfMore::Search {
                    filter: SearchFilter::Songs
                },
                "Songs",
                Some("q"),
                &Route::Home
            ),
            Some(Route::Search {
                query: "q".into(),
                filter: Some(SearchFilter::Songs)
            })
        );
        assert!(matches!(
            more_route(
                &ShelfMore::Cursor { cursor: "c".into() },
                "T",
                None,
                &Route::Home
            ),
            Some(Route::More { .. })
        ));
    }
}
