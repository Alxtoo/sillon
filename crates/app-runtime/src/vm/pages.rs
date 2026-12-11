//! Page content: sections built from browse data, flattened for the single page renderer.

use std::collections::{HashSet, VecDeque};

use ytm_core::browse::*;

use crate::vm::nav::{LibraryTab, Route};
use crate::vm::rows::{Row, RowKind};

pub const PAGE_MEMORY: usize = 20;

#[derive(Debug, Clone, PartialEq)]
pub enum PageData {
    Home(HomePage),
    List(ItemList),
    Playlist(PlaylistPage),
    Album(AlbumPage),
    Artist(ArtistPage),
    History(HistoryPage),
    Search(SearchPage),
    More(MorePage),
}

impl PageData {
    pub fn cursor(&self) -> Option<&str> {
        match self {
            Self::Home(p) => p.cursor.as_deref(),
            Self::List(p) => p.cursor.as_deref(),
            Self::Playlist(p) => p.cursor.as_deref(),
            Self::More(p) => p.cursor.as_deref(),
            Self::Album(_) | Self::Artist(_) | Self::History(_) | Self::Search(_) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderAction {
    Play,
    Shuffle,
    Radio,
    Pin,
    Unpin,
    FolderRename,
    FolderPin,
    FolderUnpin,
    FolderDelete,
    SnapshotHistory,
    SnapshotSave,
    SnapshotSaveNow,
    SnapshotPlay,
    SnapshotAdd,
    SnapshotExport,
    SnapshotDelete,
    SnapshotConfirmDelete,
    SnapshotCancelDelete,
    SnapshotRetry,
    SnapshotReadRetry,
    SmartNew,
    SmartAdd,
    SmartExport,
    SmartEdit,
    SmartDelete,
    SmartConfirmDelete,
    SmartCancelDelete,
}

impl HeaderAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Play => "Play",
            Self::Shuffle => "Shuffle",
            Self::Radio => "Radio",
            Self::Pin => "Pin to sidebar",
            Self::Unpin => "Unpin",
            Self::FolderRename => "Rename",
            Self::FolderPin => "Pin",
            Self::FolderUnpin => "Unpin",
            Self::FolderDelete => "Delete",
            Self::SnapshotHistory => "History",
            Self::SnapshotSave => "Save snapshot",
            Self::SnapshotSaveNow => "Save snapshot now",
            Self::SnapshotPlay => "Play as queue",
            Self::SnapshotAdd => "Add to queue",
            Self::SnapshotExport => "Export JSON",
            Self::SnapshotDelete => "Delete snapshot",
            Self::SnapshotConfirmDelete => "Confirm delete",
            Self::SnapshotCancelDelete => "Cancel",
            Self::SnapshotRetry => "Retry current",
            Self::SnapshotReadRetry => "Retry history",
            Self::SmartNew => "New smart playlist",
            Self::SmartAdd => "Add to queue",
            Self::SmartExport => "Export",
            Self::SmartEdit => "Edit",
            Self::SmartDelete => "Delete",
            Self::SmartConfirmDelete => "Confirm delete",
            Self::SmartCancelDelete => "Cancel",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Header {
    pub title: String,
    pub subtitle: String,
    pub detail: String,
    pub thumbnail: Option<String>,
    pub round: bool,
    pub actions: Vec<HeaderAction>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Section {
    SnapshotCompare {
        labels: Vec<String>,
        selected: usize,
    },
    Stats,
    Header(Header),
    Title {
        text: String,
        more: Option<ShelfMore>,
    },
    /// `list`: playing a row queues the whole section from that row.
    Rows {
        rows: Vec<Row>,
        list: bool,
    },
    Cards(Vec<Row>),
    Warning(String),
    Status(String),
}

// Rows are built once per page, and boxing would complicate every consumer.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum FlatRow {
    SnapshotCompare {
        labels: Vec<String>,
        selected: usize,
    },
    Stats,
    Header(Header),
    Title {
        text: String,
        more: bool,
        section: usize,
    },
    Row {
        row: Row,
        section: usize,
        index: usize,
    },
    Cards {
        cards: Vec<Row>,
        section: usize,
    },
    Warning(String),
    Status(String),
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

fn shelf_sections(shelves: &[Shelf], out: &mut Vec<Section>) {
    for shelf in shelves {
        if shelf.items.is_empty() {
            continue;
        }
        let rows: Vec<Row> = shelf.items.iter().map(Row::from_item).collect();
        if !shelf.title.trim().is_empty() || shelf.more.is_some() {
            out.push(Section::Title {
                text: shelf.title.clone(),
                more: shelf.more.clone(),
            });
        }
        if rows
            .iter()
            .all(|r| matches!(r.kind, RowKind::Song | RowKind::Video))
        {
            out.push(Section::Rows { rows, list: false });
        } else {
            out.push(Section::Cards(rows));
        }
    }
}

fn list_route(route: &Route) -> bool {
    matches!(
        route,
        Route::Library(LibraryTab::Songs | LibraryTab::Liked)
            | Route::Playlist(_)
            | Route::Album(_)
            | Route::Shelf { .. }
            | Route::More { .. }
    )
}

pub(crate) fn album_tracks(album: &AlbumPage) -> Vec<ytm_core::models::Track> {
    album
        .tracks
        .iter()
        .cloned()
        .map(|mut track| {
            if track.artists.is_empty() {
                track.artists.clone_from(&album.artists);
            }
            if track.album.is_none() {
                track.album = Some(ytm_core::models::AlbumRef {
                    id: Some(album.id.clone()),
                    name: album.title.clone(),
                });
            }
            track
        })
        .collect()
}

/// The page title and its sections. `pinned` says whether a playlist page is pinned.
pub fn build(route: &Route, data: &PageData, pinned: bool) -> (String, Vec<Section>) {
    let mut s = Vec::new();
    let title = match (route, data) {
        (_, PageData::Home(p)) => {
            shelf_sections(&p.shelves, &mut s);
            "Home".to_owned()
        }
        (_, PageData::Playlist(p)) => {
            let mut actions = vec![HeaderAction::Play, HeaderAction::Shuffle];
            actions.push(if pinned {
                HeaderAction::Unpin
            } else {
                HeaderAction::Pin
            });
            s.push(Section::Header(Header {
                title: p.title.clone(),
                subtitle: join(&[
                    Some("Playlist"),
                    p.author.as_deref(),
                    p.track_count.as_deref(),
                ]),
                detail: p.description.clone().unwrap_or_default(),
                thumbnail: p.thumbnail.clone(),
                round: false,
                actions,
            }));
            s.push(Section::Rows {
                rows: p.entries.iter().map(Row::from_entry).collect(),
                list: true,
            });
            p.title.clone()
        }
        (_, PageData::Album(a)) => {
            let artists = a
                .artists
                .iter()
                .map(|x| x.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            s.push(Section::Header(Header {
                title: a.title.clone(),
                subtitle: join(&[
                    Some(a.album_type.as_deref().unwrap_or("Album")),
                    Some(&artists),
                    a.year.as_deref(),
                ]),
                detail: join(&[a.track_count.as_deref(), a.duration_text.as_deref()]),
                thumbnail: a.thumbnail.clone(),
                round: false,
                actions: vec![HeaderAction::Play, HeaderAction::Shuffle],
            }));
            s.push(Section::Rows {
                rows: album_tracks(a).iter().map(Row::from_track).collect(),
                list: true,
            });
            shelf_sections(&a.shelves, &mut s);
            a.title.clone()
        }
        (_, PageData::Artist(a)) => {
            let has_songs = a.shelves.iter().any(|sh| {
                sh.items
                    .iter()
                    .any(|i| matches!(i, Item::Song(_) | Item::Video(_)))
            });
            s.push(Section::Header(Header {
                title: a.name.clone(),
                subtitle: a.subscribers.clone().unwrap_or_default(),
                detail: a.description.clone().unwrap_or_default(),
                thumbnail: a.thumbnail.clone(),
                round: true,
                actions: if has_songs {
                    vec![HeaderAction::Play, HeaderAction::Radio]
                } else {
                    vec![]
                },
            }));
            shelf_sections(&a.shelves, &mut s);
            a.name.clone()
        }
        (_, PageData::History(h)) => {
            shelf_sections(&h.shelves, &mut s);
            "History".to_owned()
        }
        (_, PageData::Search(p)) => {
            if let Some(corrected) = &p.corrected_query {
                s.push(Section::Status(format!(
                    "Showing results for \"{corrected}\""
                )));
            }
            shelf_sections(&p.shelves, &mut s);
            format!("Results for \"{}\"", p.query)
        }
        (route, PageData::List(l)) => {
            s.push(Section::Rows {
                rows: l.items.iter().map(Row::from_item).collect(),
                list: list_route(route),
            });
            route_title(route)
        }
        (route, PageData::More(m)) => {
            s.push(Section::Rows {
                rows: vec![],
                list: list_route(route),
            });
            append(&mut s, m);
            route_title(route)
        }
    };
    let has_content = s.iter().any(|x| match x {
        Section::Rows { rows, .. } | Section::Cards(rows) => !rows.is_empty(),
        Section::Header(_) => true,
        _ => false,
    });
    if !has_content && data.cursor().is_none() {
        s.push(Section::Status(match route {
            Route::Search { query, .. } => format!("No results for \"{query}\"."),
            _ => "Nothing here yet.".into(),
        }));
    }
    (title, s)
}

fn route_title(route: &Route) -> String {
    match route {
        Route::Library(tab) => tab.label().to_owned(),
        Route::Shelf { title, .. } | Route::More { title, .. } => title.clone(),
        Route::Search { query, .. } => format!("Results for \"{query}\""),
        _ => String::new(),
    }
}

/// The heading a route can show before its first response: its name where the route itself
/// names it (a library tab, a shelf, a search), otherwise empty.
pub fn provisional_title(route: &Route) -> String {
    route_title(route)
}

/// Adds a "more" page at the end: entries and items extend the last row list; shelves follow it.
pub fn append(sections: &mut Vec<Section>, more: &MorePage) {
    let rows: Vec<Row> = more
        .entries
        .iter()
        .map(Row::from_entry)
        .chain(more.items.iter().map(Row::from_item))
        .collect();
    if !rows.is_empty() {
        match sections.last_mut() {
            Some(Section::Rows { rows: existing, .. }) => existing.extend(rows),
            _ => sections.push(Section::Rows { rows, list: false }),
        }
    }
    shelf_sections(&more.shelves, sections);
}

pub fn flatten(sections: &[Section]) -> Vec<FlatRow> {
    let mut out = Vec::new();
    for (section, s) in sections.iter().enumerate() {
        match s {
            Section::Stats => out.push(FlatRow::Stats),
            Section::Header(h) => out.push(FlatRow::Header(h.clone())),
            Section::Title { text, more } => out.push(FlatRow::Title {
                text: text.clone(),
                more: more.is_some(),
                section,
            }),
            Section::Rows { rows, .. } => {
                out.extend(rows.iter().enumerate().map(|(index, row)| FlatRow::Row {
                    row: row.clone(),
                    section,
                    index,
                }));
            }
            Section::Cards(cards) => out.push(FlatRow::Cards {
                cards: cards.clone(),
                section,
            }),
            Section::SnapshotCompare { labels, selected } => out.push(FlatRow::SnapshotCompare {
                labels: labels.clone(),
                selected: *selected,
            }),
            Section::Status(text) => out.push(FlatRow::Status(text.clone())),
            Section::Warning(text) => out.push(FlatRow::Warning(text.clone())),
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub enum Freshness {
    Loading,
    Cached { fetched_at: i64, refreshing: bool },
    Fresh,
    Offline { fetched_at: Option<i64> },
    Failed(String),
}

impl Freshness {
    pub fn status_kind(&self, offline: bool) -> &'static str {
        match self {
            Self::Loading
            | Self::Cached {
                refreshing: true, ..
            } => "loading",
            Self::Cached {
                refreshing: false, ..
            } => "saved",
            Self::Fresh => "",
            Self::Offline { .. } => "offline",
            // Uncached failures keep their message in a status row, including network failures.
            Self::Failed(_) if offline => "offline",
            Self::Failed(_) => "failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PageState {
    pub route: Route,
    pub title: String,
    pub sections: Vec<Section>,
    pub cursor: Option<String>,
    pub freshness: Freshness,
    pub editable: bool,
    pub playlist_id: Option<String>,
    pub reload_on_return: bool,
    /// The pending or failed cursor; failures require an explicit retry.
    pub requested: Option<String>,
    /// Successful cursors cannot be fetched again, even through a longer cycle.
    pub fetched: HashSet<String>,
    /// A truncated response or cursor cycle left a gap; clearing a filter must not hide it.
    pub incomplete: bool,
    /// While a cold load has no data yet: the known route name or the opening card's title,
    /// shown in place of the empty `title` (see `PageView::provisional_title`).
    pub provisional_title: String,
    /// Songs the user liked while this Liked Music page was open, shown at its top before the
    /// server listing has them (LS-R2-005). Bound to these sections: any reload drops them.
    pub provisional_likes: HashSet<String>,
}

fn age(seconds: i64) -> String {
    let (n, unit) = match seconds.max(0) {
        s if s < 3600 => ((s / 60).max(1), "minute"),
        s if s < 86_400 => (s / 3600, "hour"),
        s => (s / 86_400, "day"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

impl PageState {
    /// The page's song list, if it has one.
    pub fn list_rows(&self) -> Option<&Vec<Row>> {
        self.sections.iter().find_map(|s| match s {
            Section::Rows { rows, list: true } => Some(rows),
            _ => None,
        })
    }

    pub fn list_rows_mut(&mut self) -> Option<&mut Vec<Row>> {
        self.sections.iter_mut().find_map(|s| match s {
            Section::Rows { rows, list: true } => Some(rows),
            _ => None,
        })
    }

    /// Drops provisional Liked rows whose song is no longer liked (LS-R3-004: a remembered
    /// visit may have missed their rollback or Unlike).
    pub fn retain_provisional(&mut self, liked: impl Fn(&str) -> bool) {
        let (keep, gone): (HashSet<String>, HashSet<String>) =
            std::mem::take(&mut self.provisional_likes)
                .into_iter()
                .partition(|id| liked(id));
        self.provisional_likes = keep;
        if let Some(rows) = self.list_rows_mut() {
            rows.retain(|r| !gone.contains(&r.id));
        }
    }

    /// Keeps `old`'s provisional rows that are still liked at the top of this listing when it
    /// lacks them (LS-R3-004: a first page fetched before the Like).
    pub fn carry_provisional(&mut self, old: &PageState, liked: impl Fn(&str) -> bool) {
        let Some(old_rows) = old.list_rows() else {
            return;
        };
        let Some(rows) = self.list_rows_mut() else {
            return;
        };
        let carried: Vec<Row> = old_rows
            .iter()
            .filter(|r| old.provisional_likes.contains(&r.id) && liked(&r.id))
            .filter(|r| !rows.iter().any(|row| row.id == r.id))
            .cloned()
            .collect();
        let ids: Vec<String> = carried.iter().map(|r| r.id.clone()).collect();
        rows.splice(0..0, carried);
        self.provisional_likes.extend(ids);
    }

    pub fn show_heading(&self) -> bool {
        self.route != Route::Home && !matches!(self.sections.first(), Some(Section::Header(_)))
    }

    pub fn loading(route: Route) -> Self {
        Self {
            route,
            title: String::new(),
            sections: Vec::new(),
            cursor: None,
            freshness: Freshness::Loading,
            editable: false,
            playlist_id: None,
            reload_on_return: false,
            requested: None,
            fetched: HashSet::new(),
            incomplete: false,
            provisional_title: String::new(),
            provisional_likes: HashSet::new(),
        }
    }

    pub fn status_text(&self, now: i64) -> String {
        match &self.freshness {
            Freshness::Loading => "Loading…".into(),
            Freshness::Cached {
                refreshing: true, ..
            } => "Updating…".into(),
            Freshness::Cached {
                fetched_at,
                refreshing: false,
            } => format!("Saved {}", age(now - fetched_at)),
            Freshness::Fresh => String::new(),
            Freshness::Offline {
                fetched_at: Some(at),
            } => format!("Offline · saved {}", age(now - at)),
            Freshness::Offline { fetched_at: None } => "Offline".into(),
            Freshness::Failed(text) => text.clone(),
        }
    }

    /// The cursor to fetch for "load more", at most once per cursor.
    pub fn begin_more(&mut self) -> Option<String> {
        let cursor = self.cursor.clone()?;
        if self.requested.as_deref() == Some(cursor.as_str()) || self.fetched.contains(&cursor) {
            return None;
        }
        self.requested = Some(cursor.clone());
        Some(cursor)
    }

    /// Applies a "more" result for `cursor`. Returns the flattened length before the append,
    /// or None if the result is stale or failed (a failed cursor stays requested).
    pub fn end_more(&mut self, cursor: &str, more: Option<&MorePage>) -> Option<usize> {
        if self.cursor.as_deref() != Some(cursor) || self.fetched.contains(cursor) {
            return None;
        }
        let more = more?;
        let before = flatten(&self.sections).len();
        append(&mut self.sections, more);
        self.fetched.insert(cursor.to_owned());
        self.cursor = more.cursor.clone();
        if self
            .cursor
            .as_ref()
            .is_some_and(|next| self.fetched.contains(next))
        {
            self.incomplete = true;
            self.reload_on_return = true;
        }
        Some(before)
    }
}

pub struct PageMemory {
    pages: VecDeque<PageState>,
    cap: usize,
}

impl PageMemory {
    pub fn new(cap: usize) -> Self {
        Self {
            pages: VecDeque::new(),
            cap,
        }
    }

    pub fn get(&self, route: &Route) -> Option<&PageState> {
        self.pages.iter().find(|p| &p.route == route)
    }

    /// Stores a page, replacing any older copy and evicting the least recently stored.
    pub fn put(&mut self, mut page: PageState) {
        if matches!(page.freshness, Freshness::Loading) {
            return;
        }
        if let Freshness::Cached { refreshing, .. } = &mut page.freshness
            && *refreshing
        {
            *refreshing = false;
            page.reload_on_return = true;
        }
        if page.requested.is_some() {
            page.cursor = None;
            page.requested = None;
            page.reload_on_return = true;
        }
        self.pages.retain(|p| p.route != page.route);
        self.pages.push_back(page);
        while self.pages.len() > self.cap {
            self.pages.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vm::nav::{LibraryTab, Route};
    use crate::vm::rows::RowKind;

    fn expected<T: serde::de::DeserializeOwned>(name: &str) -> T {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../bridge/fixtures/expected")
            .join(name);
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn album_rows_inherit_missing_artists_without_overwriting_track_artists() {
        let mut album: AlbumPage = expected("album.json");
        album.artists = vec![ytm_core::models::ArtistRef {
            id: Some("UCsynthetic".into()),
            name: "Album artist".into(),
        }];
        let mut missing = album.tracks[0].clone();
        missing.artists.clear();
        let mut credited = missing.clone();
        credited.artists = vec![ytm_core::models::ArtistRef {
            id: None,
            name: "Guest artist".into(),
        }];
        album.tracks = vec![missing, credited.clone()];
        let (_, sections) = build(
            &Route::Album(album.id.clone()),
            &PageData::Album(album.clone()),
            false,
        );
        let Section::Rows { rows, .. } = &sections[1] else {
            panic!()
        };
        assert!(rows[0].subtitle.contains("Album artist"));
        assert_eq!(rows[0].track.as_ref().unwrap().artists, album.artists);
        assert!(rows[1].subtitle.contains("Guest artist"));
        assert_eq!(rows[1].track.as_ref().unwrap().artists, credited.artists);
    }

    #[test]
    fn search_empty_state_names_the_query_and_keeps_correction_inline() {
        for corrected in [None, Some("corrected".to_owned())] {
            let (_, sections) = build(
                &Route::Search {
                    query: "synthetic query".into(),
                    filter: None,
                },
                &PageData::Search(SearchPage {
                    query: "synthetic query".into(),
                    corrected_query: corrected.clone(),
                    shelves: vec![],
                }),
                false,
            );
            assert_eq!(
                sections.last(),
                Some(&Section::Status(
                    "No results for \"synthetic query\".".into()
                ))
            );
            assert_eq!(sections.len(), if corrected.is_some() { 2 } else { 1 });
            if corrected.is_some() {
                assert_eq!(
                    sections[0],
                    Section::Status("Showing results for \"corrected\"".into())
                );
            }
        }
    }

    #[test]
    fn recorded_pages_build_non_empty_sections() {
        let home: HomePage = expected("home.json");
        let (title, sections) = build(&Route::Home, &PageData::Home(home), false);
        assert_eq!(title, "Home");
        assert!(sections.iter().any(|s| matches!(s, Section::Title { .. })));
        assert!(
            sections
                .iter()
                .any(|s| matches!(s, Section::Rows { .. } | Section::Cards(_)))
        );
        let album: AlbumPage = expected("album.json");
        let (_, sections) = build(
            &Route::Album(album.id.clone()),
            &PageData::Album(album.clone()),
            false,
        );
        let Section::Header(h) = &sections[0] else {
            panic!("album starts with a header")
        };
        assert_eq!(h.title, album.title);
        assert_eq!(h.actions, vec![HeaderAction::Play, HeaderAction::Shuffle]);
        assert!(
            matches!(&sections[1], Section::Rows { list: true, rows } if rows.len() == album.tracks.len())
        );
        let playlist: PlaylistPage = expected("playlist.json");
        let (_, sections) = build(
            &Route::Playlist(playlist.id.clone()),
            &PageData::Playlist(playlist.clone()),
            true,
        );
        let Section::Header(h) = &sections[0] else {
            panic!()
        };
        assert!(h.actions.contains(&HeaderAction::Unpin));
        let artist: ArtistPage = expected("artist.json");
        let (_, sections) = build(
            &Route::Artist(artist.id.clone()),
            &PageData::Artist(artist),
            false,
        );
        let Section::Header(h) = &sections[0] else {
            panic!()
        };
        assert!(h.round);
    }
    fn song(id: &str) -> Item {
        Item::Song(ytm_core::models::Track {
            video_id: id.into(),
            title: id.into(),
            artists: vec![],
            album: None,
            duration_s: None,
            thumbnail: None,
        })
    }

    #[test]
    fn untitled_shelves_keep_content_actions_and_pagination_mappings() {
        let more = ShelfMore::Browse {
            id: "more".into(),
            params: None,
        };
        let shelves = vec![
            Shelf {
                title: "".into(),
                items: vec![song("a"), song("b")],
                more: None,
            },
            Shelf {
                title: " \t\n".into(),
                items: vec![song("c")],
                more: None,
            },
            Shelf {
                title: " ".into(),
                items: vec![song("d")],
                more: Some(more.clone()),
            },
            Shelf {
                title: "Named".into(),
                items: vec![song("e")],
                more: None,
            },
        ];
        let (_, sections) = build(
            &Route::Home,
            &PageData::Home(HomePage {
                shelves,
                cursor: Some("c1".into()),
            }),
            false,
        );
        assert_eq!(
            sections.len(),
            6,
            "only headings with text or a more target remain"
        );
        let flat = flatten(&sections);
        for (position, id, expected_section, expected_index) in [
            (0, "a", 0, 0),
            (1, "b", 0, 1),
            (2, "c", 1, 0),
            (4, "d", 3, 0),
            (6, "e", 5, 0),
        ] {
            let FlatRow::Row {
                row,
                section,
                index,
            } = &flat[position]
            else {
                panic!("expected content row")
            };
            assert_eq!(
                (row.id.as_str(), *section, *index),
                (id, expected_section, expected_index)
            );
            let Section::Rows { rows, list } = &sections[*section] else {
                panic!()
            };
            assert!(!list);
            assert_eq!(rows[*index], *row, "play/menu resolve the original item");
            assert_eq!(
                crate::vm::actions::activation(&sections, *section, *index),
                crate::vm::actions::single(row)
            );
        }
        let FlatRow::Title {
            section,
            more: true,
            ..
        } = flat[3]
        else {
            panic!()
        };
        assert!(
            matches!(&sections[section], Section::Title { more: Some(target), .. } if target == &more)
        );
        let mut page = settled(Route::Home);
        page.sections = sections;
        page.cursor = Some("c1".into());
        assert_eq!(page.begin_more().as_deref(), Some("c1"));
        let added = MorePage {
            shelves: vec![Shelf {
                title: "".into(),
                items: vec![song("f")],
                more: None,
            }],
            ..Default::default()
        };
        assert_eq!(page.end_more("c1", Some(&added)), Some(flat.len()));
        let after = flatten(&page.sections);
        assert_eq!(&after[..flat.len()], &flat);
        assert!(
            matches!(&after[flat.len()], FlatRow::Row { row, section: 6, index: 0 } if row.id == "f")
        );
    }

    #[test]
    fn shelf_shapes_and_flattening() {
        let page = HomePage {
            cursor: None,
            shelves: vec![
                Shelf {
                    title: "Quick picks".into(),
                    items: vec![song("a"), song("b")],
                    more: None,
                },
                Shelf {
                    title: "Albums".into(),
                    items: vec![Item::Album(AlbumSummary {
                        id: "MPREx".into(),
                        title: "R".into(),
                        artists: vec![],
                        year: None,
                        album_type: None,
                        thumbnail: None,
                    })],
                    more: Some(ShelfMore::Browse {
                        id: "x".into(),
                        params: None,
                    }),
                },
            ],
        };
        let (_, sections) = build(&Route::Home, &PageData::Home(page), false);
        let flat = flatten(&sections);
        assert!(matches!(&flat[0], FlatRow::Title { more: false, .. }));
        assert!(matches!(&flat[1], FlatRow::Row { index: 0, .. }));
        assert!(matches!(&flat[3], FlatRow::Title { more: true, .. }));
        assert!(
            matches!(&flat[4], FlatRow::Cards { cards, .. } if cards[0].kind == RowKind::Album)
        );
        let (_, empty) = build(
            &Route::Home,
            &PageData::Home(HomePage {
                shelves: vec![],
                cursor: None,
            }),
            false,
        );
        assert!(matches!(&empty[..], [Section::Status(_)]));
    }

    #[test]
    fn near_end_requests_each_cursor_once() {
        let mut page = PageState::loading(Route::Library(LibraryTab::Songs));
        page.cursor = Some("c1".into());
        page.sections = vec![Section::Rows {
            rows: vec![],
            list: true,
        }];
        assert_eq!(page.begin_more().as_deref(), Some("c1"));
        assert_eq!(
            page.begin_more(),
            None,
            "a second near-end must not refetch c1"
        );
        let more = MorePage {
            items: vec![song("x")],
            cursor: Some("c2".into()),
            ..MorePage::default()
        };
        let old_len = page.end_more("c1", Some(&more)).unwrap();
        assert_eq!(old_len, 0);
        assert_eq!(flatten(&page.sections).len(), 1);
        assert_eq!(page.begin_more().as_deref(), Some("c2"));
        assert_eq!(
            page.end_more("stale", Some(&more)),
            None,
            "a result for another cursor is ignored"
        );
        assert_eq!(page.end_more("c2", None), None);
        assert_eq!(
            page.begin_more(),
            None,
            "a failed cursor is not retried by scrolling"
        );
    }

    #[test]
    fn empty_first_page_with_cursor_keeps_list_semantics() {
        let route = Route::Library(LibraryTab::Songs);
        let (_, mut sections) = build(
            &route,
            &PageData::List(ItemList {
                items: vec![],
                cursor: Some("c1".into()),
            }),
            false,
        );
        let before = flatten(&sections);
        let more = MorePage {
            items: vec![song("a"), song("b")],
            ..MorePage::default()
        };
        append(&mut sections, &more);
        assert_eq!(
            sections,
            vec![Section::Rows {
                rows: more.items.iter().map(Row::from_item).collect(),
                list: true,
            }]
        );
        let after = flatten(&sections);
        assert!(!after.iter().any(|row| matches!(row, FlatRow::Status(_))));
        assert_eq!(&after[..before.len()], &before[..]);
        assert_eq!(after.len(), before.len() + 2);
    }

    #[test]
    fn empty_list_without_cursor_keeps_empty_status() {
        let (_, sections) = build(
            &Route::Library(LibraryTab::Songs),
            &PageData::List(ItemList {
                items: vec![],
                cursor: None,
            }),
            false,
        );
        assert_eq!(
            flatten(&sections),
            vec![FlatRow::Status("Nothing here yet.".into())]
        );
    }

    #[test]
    fn appends_only_extend_the_end() {
        let list = ItemList {
            items: vec![song("a")],
            cursor: Some("c".into()),
        };
        let route = Route::Library(LibraryTab::Songs);
        let (_, mut sections) = build(&route, &PageData::List(list), false);
        let before = flatten(&sections);
        append(
            &mut sections,
            &MorePage {
                items: vec![song("b")],
                cursor: None,
                ..MorePage::default()
            },
        );
        let after = flatten(&sections);
        assert_eq!(&after[..before.len()], &before[..]);
        assert_eq!(after.len(), before.len() + 1);
        assert!(matches!(&sections[0], Section::Rows { rows, list: true } if rows.len() == 2));
    }

    #[test]
    fn memory_keeps_recent_pages() {
        let mut m = PageMemory::new(2);
        for id in ["a", "b", "c"] {
            m.put(settled(Route::Album(id.into())));
        }
        assert!(m.get(&Route::Album("a".into())).is_none());
        assert!(m.get(&Route::Album("c".into())).is_some());
        m.put(settled(Route::Album("b".into())));
        m.put(settled(Route::Album("d".into())));
        assert!(
            m.get(&Route::Album("b".into())).is_some(),
            "re-put refreshes recency"
        );
    }

    #[test]
    fn status_texts() {
        let mut p = PageState::loading(Route::Home);
        assert_eq!(p.status_text(100), "Loading…");
        p.freshness = Freshness::Cached {
            fetched_at: 100 - 3 * 3600,
            refreshing: true,
        };
        assert_eq!(p.status_text(100), "Updating…");
        p.freshness = Freshness::Offline {
            fetched_at: Some(100 - 2 * 86_400),
        };
        assert_eq!(p.status_text(100), "Offline · saved 2 days ago");
        p.freshness = Freshness::Fresh;
        assert_eq!(p.status_text(100), "");
    }

    #[test]
    fn status_kind_uses_freshness_not_display_text() {
        for (freshness, expected) in [
            (Freshness::Loading, "loading"),
            (
                Freshness::Cached {
                    fetched_at: 0,
                    refreshing: true,
                },
                "loading",
            ),
            (
                Freshness::Cached {
                    fetched_at: 0,
                    refreshing: false,
                },
                "saved",
            ),
            (Freshness::Fresh, ""),
            (
                Freshness::Offline {
                    fetched_at: Some(0),
                },
                "offline",
            ),
            (Freshness::Offline { fetched_at: None }, "offline"),
            (Freshness::Failed("Loading…".into()), "failed"),
        ] {
            assert_eq!(freshness.status_kind(false), expected);
            assert_eq!(
                freshness.status_kind(true),
                if expected == "failed" {
                    "offline"
                } else {
                    expected
                }
            );
        }
    }

    #[test]
    fn headings_use_route_and_header_presence_not_the_title() {
        let mut page = PageState::loading(Route::Home);
        assert!(!page.show_heading());
        for route in [
            Route::Library(LibraryTab::Songs),
            Route::Library(LibraryTab::History),
            Route::Search {
                query: "Home".into(),
                filter: None,
            },
        ] {
            page.route = route;
            page.title = "Home".into();
            assert!(page.show_heading());
        }
        page.sections.push(Section::Header(Header {
            title: "Collection".into(),
            subtitle: String::new(),
            detail: String::new(),
            thumbnail: None,
            round: false,
            actions: vec![],
        }));
        assert!(!page.show_heading());
    }

    fn settled(route: Route) -> PageState {
        let mut page = PageState::loading(route);
        page.freshness = Freshness::Fresh;
        page
    }

    #[test]
    fn remembered_pages_are_settled() {
        let mut memory = PageMemory::new(PAGE_MEMORY);
        let loading = PageState::loading(Route::Home);
        assert!(!loading.editable);
        assert!(!loading.reload_on_return);
        memory.put(loading);
        assert!(memory.get(&Route::Home).is_none());

        let mut cached = settled(Route::Home);
        cached.editable = true;
        cached.freshness = Freshness::Cached {
            fetched_at: 100,
            refreshing: true,
        };
        memory.put(cached);
        let saved = memory.get(&Route::Home).unwrap();
        assert_eq!(
            saved.freshness,
            Freshness::Cached {
                fetched_at: 100,
                refreshing: false
            }
        );
        assert!(saved.reload_on_return);
        assert!(saved.editable);

        let route = Route::Library(LibraryTab::Songs);
        let mut paging = settled(route.clone());
        paging.sections = vec![Section::Rows {
            rows: vec![Row::from_item(&song("a"))],
            list: true,
        }];
        paging.cursor = Some("c1".into());
        assert_eq!(paging.begin_more().as_deref(), Some("c1"));
        let sections = paging.sections.clone();
        memory.put(paging);
        let saved = memory.get(&route).unwrap();
        assert_eq!(saved.cursor, None);
        assert_eq!(saved.requested, None);
        assert!(saved.reload_on_return);
        assert_eq!(saved.sections, sections);
        assert_eq!(saved.freshness, Freshness::Fresh);

        let mut fresh = settled(Route::Album("a".into()));
        fresh.cursor = Some("unused".into());
        memory.put(fresh.clone());
        assert_eq!(memory.get(&fresh.route), Some(&fresh));
        let mut disabled = PageMemory::new(0);
        disabled.put(fresh.clone());
        assert!(disabled.get(&fresh.route).is_none());
    }
}
