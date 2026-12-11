//! One clickable thing on a page, whatever the browse data it came from.

use ytm_core::browse::{Item, PlaylistEntry};
use ytm_core::models::Track;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RowKind {
    Song,
    Video,
    Album,
    Playlist,
    Folder,
    UnavailablePlaylist,
    Artist,
}

impl RowKind {
    /// The kind strings the Slint files switch on.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Song => "song",
            Self::Video => "video",
            Self::Album => "album",
            Self::Playlist => "playlist",
            Self::Folder => "folder",
            Self::UnavailablePlaylist => "unavailable-playlist",
            Self::Artist => "artist",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub kind: RowKind,
    /// Video id for songs and videos; browse or playlist id otherwise.
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub duration: String,
    pub thumbnail: Option<String>,
    pub track: Option<Track>,
    pub set_video_id: Option<String>,
    pub album_id: Option<String>,
    pub artist_id: Option<String>,
}

pub fn duration_text(secs: Option<u32>) -> String {
    let Some(s) = secs else { return String::new() };
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn join(parts: &[Option<&str>]) -> String {
    parts
        .iter()
        .flatten()
        .filter(|p| !p.trim().is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" • ")
}

impl Row {
    fn of_track(track: &Track, kind: RowKind) -> Row {
        let artists = track.artist_line();
        let album = track.album.as_ref().map(|a| a.name.as_str());
        let subtitle = match kind {
            RowKind::Video => join(&[Some("Video"), Some(&artists)]),
            _ => join(&[Some(&artists), album]),
        };
        Row {
            kind,
            id: track.video_id.clone(),
            title: track.title.clone(),
            subtitle,
            duration: duration_text(track.duration_s),
            thumbnail: track.thumbnail.clone(),
            track: Some(track.clone()),
            set_video_id: None,
            album_id: track.album.as_ref().and_then(|a| a.id.clone()),
            artist_id: track.artists.iter().find_map(|a| a.id.clone()),
        }
    }

    pub fn from_track(track: &Track) -> Row {
        Self::of_track(track, RowKind::Song)
    }

    pub fn from_entry(entry: &PlaylistEntry) -> Row {
        Row {
            set_video_id: entry.set_video_id.clone(),
            ..Self::of_track(&entry.track, RowKind::Song)
        }
    }

    pub fn from_item(item: &Item) -> Row {
        let collection =
            |kind, id: &str, title: &str, subtitle: String, thumbnail: &Option<String>| Row {
                kind,
                id: id.to_owned(),
                title: title.to_owned(),
                subtitle,
                duration: String::new(),
                thumbnail: thumbnail.clone(),
                track: None,
                set_video_id: None,
                album_id: None,
                artist_id: None,
            };
        match item {
            Item::Song(t) => Self::of_track(t, RowKind::Song),
            Item::Video(t) => Self::of_track(t, RowKind::Video),
            Item::Album(a) => {
                let artists = a
                    .artists
                    .iter()
                    .map(|x| x.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                let mut row = collection(
                    RowKind::Album,
                    &a.id,
                    &a.title,
                    join(&[
                        Some(a.album_type.as_deref().unwrap_or("Album")),
                        Some(&artists),
                        a.year.as_deref(),
                    ]),
                    &a.thumbnail,
                );
                row.artist_id = a.artists.iter().find_map(|x| x.id.clone());
                row
            }
            Item::Playlist(p) => collection(
                RowKind::Playlist,
                &p.id,
                &p.title,
                join(&[
                    Some("Playlist"),
                    p.author.as_deref(),
                    p.item_count.as_deref(),
                ]),
                &p.thumbnail,
            ),
            Item::Artist(a) => collection(
                RowKind::Artist,
                &a.id,
                &a.name,
                join(&[Some("Artist"), a.subscribers.as_deref()]),
                &a.thumbnail,
            ),
        }
    }

    pub fn is_playable(&self) -> bool {
        matches!(self.kind, RowKind::Song | RowKind::Video) && self.track.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ytm_core::browse::*;
    use ytm_core::models::{AlbumRef, ArtistRef, Track};

    fn track() -> Track {
        Track {
            video_id: "aaaaaaaaaaa".into(),
            title: "Song".into(),
            artists: vec![
                ArtistRef {
                    name: "A".into(),
                    id: Some("UCa".into()),
                },
                ArtistRef {
                    name: "B".into(),
                    id: None,
                },
            ],
            album: Some(AlbumRef {
                name: "Record".into(),
                id: Some("MPREx".into()),
            }),
            duration_s: Some(215),
            thumbnail: Some("https://lh3.googleusercontent.com/fake=w60-h60".into()),
        }
    }

    #[test]
    fn songs_videos_and_entries() {
        let song = Row::from_item(&Item::Song(track()));
        assert_eq!(
            (
                song.kind,
                song.title.as_str(),
                song.subtitle.as_str(),
                song.duration.as_str()
            ),
            (RowKind::Song, "Song", "A, B • Record", "3:35")
        );
        assert_eq!(song.album_id.as_deref(), Some("MPREx"));
        assert_eq!(song.artist_id.as_deref(), Some("UCa"));
        assert!(song.is_playable());
        let mut bare = track();
        bare.artists.clear();
        bare.album = None;
        bare.duration_s = None;
        let video = Row::from_item(&Item::Video(bare));
        assert_eq!(
            (video.subtitle.as_str(), video.duration.as_str()),
            ("Video", "")
        );
        let entry = Row::from_entry(&PlaylistEntry {
            track: track(),
            set_video_id: Some("SET1".into()),
        });
        assert_eq!(entry.set_video_id.as_deref(), Some("SET1"));
    }

    #[test]
    fn collections_skip_missing_parts() {
        let album = Row::from_item(&Item::Album(AlbumSummary {
            id: "MPREx".into(),
            title: "Record".into(),
            artists: vec![ArtistRef {
                name: "A".into(),
                id: None,
            }],
            year: Some("2024".into()),
            album_type: None,
            thumbnail: None,
        }));
        assert_eq!(
            (album.kind, album.subtitle.as_str()),
            (RowKind::Album, "Album • A • 2024")
        );
        assert!(!album.is_playable());
        let playlist = Row::from_item(&Item::Playlist(PlaylistSummary {
            id: "PLx".into(),
            title: "Mix".into(),
            author: None,
            item_count: Some("25 songs".into()),
            thumbnail: None,
        }));
        assert_eq!(playlist.subtitle, "Playlist • 25 songs");
        let artist = Row::from_item(&Item::Artist(ArtistSummary {
            id: "UCx".into(),
            name: "Band".into(),
            subscribers: None,
            thumbnail: None,
        }));
        assert_eq!(
            (artist.kind, artist.title.as_str(), artist.subtitle.as_str()),
            (RowKind::Artist, "Band", "Artist")
        );
    }

    #[test]
    fn durations() {
        assert_eq!(duration_text(None), "");
        assert_eq!(duration_text(Some(0)), "0:00");
        assert_eq!(duration_text(Some(59)), "0:59");
        assert_eq!(duration_text(Some(3599)), "59:59");
        assert_eq!(duration_text(Some(3600)), "1:00:00");
        assert_eq!(duration_text(Some(37_230)), "10:20:30");
    }

    #[test]
    fn kind_strings_and_track_payloads() {
        for (kind, text) in [
            (RowKind::Song, "song"),
            (RowKind::Video, "video"),
            (RowKind::Album, "album"),
            (RowKind::Playlist, "playlist"),
            (RowKind::Artist, "artist"),
        ] {
            assert_eq!(kind.as_str(), text);
        }
        let track = track();
        let song = Row::from_track(&track);
        assert_eq!(song.id, track.video_id);
        assert_eq!(song.thumbnail, track.thumbnail);
        assert_eq!(song.track.as_ref(), Some(&track));
        assert_eq!(song.set_video_id, None);
        let mut video = Row::from_item(&Item::Video(track));
        assert_eq!(video.subtitle, "Video • A, B");
        assert!(video.is_playable());
        video.track = None;
        assert!(!video.is_playable());
    }

    #[test]
    fn blank_parts_and_missing_first_artist_id() {
        let mut track = track();
        track.artists[0].id = None;
        track.artists[1].id = Some("UCb".into());
        track.album.as_mut().unwrap().name = "  ".into();
        let song = Row::from_track(&track);
        assert_eq!(song.subtitle, "A, B");
        assert_eq!(song.artist_id.as_deref(), Some("UCb"));
        let album = Row::from_item(&Item::Album(AlbumSummary {
            id: "MPREx".into(),
            title: "Record".into(),
            artists: track.artists,
            year: Some("  ".into()),
            album_type: Some("EP".into()),
            thumbnail: None,
        }));
        assert_eq!(album.subtitle, "EP • A, B");
        assert_eq!(album.artist_id.as_deref(), Some("UCb"));
        assert_eq!(album.track, None);
        assert!(album.duration.is_empty());
    }
}
