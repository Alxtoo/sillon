//! Pure playlist projection and dialog data; provider rows remain untouched.
use super::{
    filter,
    nav::{LibraryTab, Route},
    pages::{FlatRow, Section},
    rows::{Row, RowKind},
};
use std::collections::{BTreeMap, HashSet};
use ytm_core::history::organisation::Snapshot;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chip {
    pub id: String,
    pub text: String,
    pub selected: bool,
    pub saved: bool,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub visible: bool,
    pub enabled: bool,
    pub active: bool,
    pub status: String,
    pub chips: Vec<Chip>,
    pub sort: usize,
    pub dialog: Option<Editor>,
    pub artwork: BTreeMap<String, Vec<String>>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Editor {
    /// In-memory request identity for opt-in editor commands; Slint ignores it.
    pub revision: u64,
    pub kind: String,
    pub id: String,
    pub title: String,
    pub value: String,
    pub tags: Vec<String>,
    pub choices: Vec<(String, String)>,
    pub error: String,
}
pub fn local(route: &Route) -> bool {
    matches!(
        route,
        Route::Library(LibraryTab::Playlists) | Route::PlaylistFolder(_)
    )
}
pub fn playlist_count(n: usize) -> String {
    format!(
        "{} playlist{}",
        filter::format_count(n),
        if n == 1 { "" } else { "s" }
    )
}
pub fn tag_names(snapshot: &Snapshot) -> BTreeMap<String, String> {
    snapshot
        .tags
        .values()
        .flatten()
        .map(|t| (t.to_lowercase(), t.clone()))
        .collect()
}
pub fn playlists(sections: &[Section]) -> Vec<Row> {
    let mut seen = HashSet::new();
    sections
        .iter()
        .flat_map(|s| match s {
            Section::Cards(rows) | Section::Rows { rows, .. } => rows.as_slice(),
            _ => &[],
        })
        .filter(|r| r.kind == RowKind::Playlist && seen.insert(r.id.clone()))
        .cloned()
        .collect()
}
pub fn card(
    id: String,
    title: String,
    subtitle: String,
    thumbnail: Option<String>,
    kind: RowKind,
) -> Row {
    Row {
        id,
        title,
        subtitle,
        thumbnail,
        kind,
        duration: String::new(),
        track: None,
        set_video_id: None,
        album_id: None,
        artist_id: None,
    }
}
pub fn project(
    snapshot: &Snapshot,
    rows: &[Row],
    query: &str,
    tags: &[String],
    sort: usize,
) -> Vec<FlatRow> {
    let active = !query.is_empty() || !tags.is_empty();
    let matcher = filter::Matcher::new(query);
    let mut members: Vec<Row> = rows
        .iter()
        .filter_map(|row| {
            let member = snapshot.members.iter().find(|m| m.playlist_id == row.id);
            if !active && member.is_some() {
                return None;
            }
            if !matcher.matches_text(&[&row.title, &row.subtitle])
                || !tags.iter().all(|key| {
                    snapshot
                        .tags
                        .get(&row.id)
                        .is_some_and(|all| all.iter().any(|tag| tag.to_lowercase() == *key))
                })
            {
                return None;
            }
            let mut row = row.clone();
            if active
                && let Some(folder) =
                    member.and_then(|m| snapshot.folders.iter().find(|f| f.id == m.folder_id))
            {
                row.subtitle = format!("{} · In: {}", row.subtitle, folder.name);
            }
            Some(row)
        })
        .collect();
    if sort > 0 {
        members.sort_by_key(|r| (r.title.to_lowercase(), r.id.clone()));
        if sort == 2 {
            members.reverse();
        }
    }
    let mut sections = Vec::new();
    if !active && !snapshot.folders.is_empty() {
        sections.push(Section::Title {
            text: "Folders".into(),
            more: None,
        });
        sections.push(Section::Cards(
            snapshot
                .folders
                .iter()
                .map(|f| {
                    let members: Vec<_> = snapshot
                        .members
                        .iter()
                        .filter(|m| m.folder_id == f.id)
                        .collect();
                    card(
                        f.id.clone(),
                        f.name.clone(),
                        playlist_count(members.len()),
                        members.first().and_then(|m| m.thumbnail.clone()),
                        RowKind::Folder,
                    )
                })
                .collect(),
        ));
    }
    sections.push(Section::Title {
        text: if active {
            "Matching playlists"
        } else {
            "Playlists"
        }
        .into(),
        more: None,
    });
    if members.is_empty() {
        sections.push(Section::Status(
            if active {
                "No playlists match"
            } else {
                "No ungrouped playlists"
            }
            .into(),
        ));
    }
    sections.push(Section::Cards(members));
    super::pages::flatten(&sections)
}
