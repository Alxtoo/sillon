use super::*;
use crate::vm::{organisation as org, rows::RowKind};
use ytm_core::history::organisation::{Member, Snapshot, Write};
type Scope = (Option<u64>, String);

#[derive(Default)]
pub(super) struct State {
    scope: Option<Scope>,
    snapshot: Option<Snapshot>,
    token: u64,
    reading: bool,
    writing: bool,
    due: bool,
    last: Option<tokio::time::Instant>,
    error: String,
    tags: Vec<String>,
    sort: usize,
    dialog: Option<org::Editor>,
    editor_revision: u64,
    target: Option<Row>,
    complete: Option<HashSet<String>>,
    observed: HashSet<String>,
    observed_visit: u64,
}
pub(super) enum Event {
    Read {
        epoch: u64,
        token: u64,
        scope: Scope,
        result: Result<Snapshot, String>,
    },
    Wrote {
        epoch: u64,
        token: u64,
        scope: Scope,
        refresh: bool,
        deleted_folder: Option<String>,
        result: Result<String, String>,
    },
    Due {
        epoch: u64,
        token: u64,
        scope: Scope,
    },
}
impl<B: BrowsePort, P: PlayerPort, A: AccountPort, U: UiSink> AppModel<B, P, A, U> {
    fn organisation_edit(&mut self, mut editor: org::Editor) {
        self.organisation.editor_revision += 1;
        editor.revision = self.organisation.editor_revision;
        self.organisation.dialog = Some(editor);
    }
    pub(super) fn organisation_leave(&mut self) {
        self.organisation.dialog = None;
        self.organisation.target = None;
        self.organisation.tags.clear();
    }
    pub(super) fn organisation_listing_started(&mut self, route: &Route) {
        if *route == Route::Library(LibraryTab::Playlists) {
            self.organisation.complete = None;
            self.organisation.observed.clear();
        }
    }
    fn organisation_scope(&self) -> Option<Scope> {
        if self.busy_account || !self.health.signed_in {
            return None;
        }
        let status = self.history.as_ref()?.status().borrow().clone();
        let account = status
            .account
            .filter(|s| ytm_core::history::library::valid_account(s))?;
        (status.available && status.session.is_some()).then_some((status.session, account))
    }
    fn organisation_enabled(&self) -> bool {
        self.organisation.scope.is_some()
            && self.organisation.scope == self.organisation_scope()
            && self.organisation.snapshot.is_some()
    }
    pub(super) fn organisation_auto_load(&self) -> bool {
        self.page.route == Route::Library(LibraryTab::Playlists)
            && (!self.organisation.tags.is_empty()
                || self
                    .organisation
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| !s.folders.is_empty()))
    }
    pub(super) fn organisation_folder_pins(&self) -> impl Iterator<Item = String> + '_ {
        self.organisation
            .snapshot
            .iter()
            .flat_map(|s| &s.folders)
            .filter(|f| f.pinned)
            .map(|f| f.id.clone())
    }
    pub(super) fn organisation_changed(&mut self) {
        if !org::local(&self.page.route) {
            return;
        }
        if self.organisation.scope != self.organisation_scope() {
            self.organisation_sync();
            self.render_page();
            return;
        }
        if self.organisation.due || self.organisation.scope.is_none() {
            return;
        }
        self.organisation.due = true;
        let (epoch, token, scope) = (
            self.epoch,
            self.organisation.token,
            self.organisation.scope.clone().unwrap(),
        );
        let deadline = self
            .organisation
            .last
            .unwrap_or_else(tokio::time::Instant::now)
            + Duration::from_secs(10);
        self.spawn(async move {
            tokio::time::sleep_until(deadline).await;
            Internal::Organisation(Event::Due {
                epoch,
                token,
                scope,
            })
        });
    }
    fn organisation_read(&mut self) {
        if self.organisation.reading {
            return;
        }
        let Some(scope) = self.organisation.scope.clone() else {
            return;
        };
        let Some(port) = self.history.clone() else {
            return;
        };
        self.organisation.reading = true;
        self.organisation.last = Some(tokio::time::Instant::now());
        let (epoch, token) = (self.epoch, self.organisation.token);
        self.spawn(async move {
            let result = port.organisation_read(scope.0, scope.1.clone()).await;
            Internal::Organisation(Event::Read {
                epoch,
                token,
                scope,
                result,
            })
        });
    }
    pub(super) fn organisation_sync(&mut self) {
        let scope = self.organisation_scope();
        if self.organisation.scope != scope {
            let token = self.organisation.token.wrapping_add(1);
            self.organisation = State {
                scope,
                token,
                editor_revision: self.organisation.editor_revision,
                ..Default::default()
            };
        }
        if !org::local(&self.page.route) {
            return;
        }
        if self.organisation.snapshot.is_none() && self.organisation.error.is_empty() {
            self.organisation_read();
        }
        if self.page.route == Route::Library(LibraryTab::Playlists) {
            if self.organisation.observed_visit != self.seq {
                self.organisation.observed.clear();
                self.organisation.observed_visit = self.seq;
            }
            let rows = org::playlists(&self.page.sections);
            self.organisation.complete = (matches!(self.page.freshness, Freshness::Fresh)
                && self.page.cursor.is_none()
                && !self.page.incomplete
                && !self.filter.failed
                && !self.filter.capped)
                .then(|| rows.iter().map(|r| r.id.clone()).collect());
            if matches!(self.page.freshness, Freshness::Fresh)
                && !self.organisation.writing
                && !self.organisation.reading
                && let Some(snapshot) = &self.organisation.snapshot
            {
                let changed: Vec<_> = rows
                    .iter()
                    .filter_map(|r| {
                        let m = snapshot.members.iter().find(|m| m.playlist_id == r.id)?;
                        let thumbnail =
                            ytm_core::history::organisation::thumbnail(r.thumbnail.as_deref());
                        let title: String = r.title.chars().take(512).collect();
                        (title != m.title
                            || thumbnail != m.thumbnail
                            || !self.organisation.observed.contains(&r.id))
                        .then(|| Member {
                            playlist_id: r.id.clone(),
                            folder_id: m.folder_id.clone(),
                            title,
                            thumbnail,
                        })
                    })
                    .collect();
                self.organisation
                    .observed
                    .extend(rows.iter().map(|r| r.id.clone()));
                if !changed.is_empty() && self.organisation.error.is_empty() {
                    self.organisation_write(Write::Refresh(changed), true);
                }
            }
        }
        if let Route::PlaylistFolder(id) = self.page.route.clone() {
            self.organisation_folder(&id);
        }
    }
    pub(super) fn open_folder(&mut self, route: &Route) -> bool {
        if !matches!(route, Route::PlaylistFolder(_)) {
            return false;
        }
        self.seq += 1;
        if !self.organisation.error.is_empty() {
            self.organisation.error.clear();
            self.organisation_read();
        }
        self.page = PageState::loading(route.clone());
        self.render_page();
        true
    }
    fn organisation_folder(&mut self, id: &str) {
        self.page.title = "Playlist folder".into();
        self.page.freshness = if self.organisation.error.is_empty() {
            Freshness::Fresh
        } else {
            Freshness::Failed(self.organisation.error.clone())
        };
        self.page.sections.clear();
        if !self.organisation_enabled() {
            self.page
                .sections
                .push(Section::Status(self.organisation_status()));
            return;
        }
        let snapshot = self.organisation.snapshot.as_ref().unwrap();
        let Some(folder) = snapshot.folders.iter().find(|f| f.id == id) else {
            self.page
                .sections
                .push(Section::Status("This folder no longer exists.".into()));
            return;
        };
        let members: Vec<_> = snapshot
            .members
            .iter()
            .filter(|m| m.folder_id == id)
            .collect();
        self.page.title.clone_from(&folder.name);
        self.page.sections.push(Section::Header(pages::Header {
            title: folder.name.clone(),
            subtitle: org::playlist_count(members.len()),
            detail: String::new(),
            thumbnail: members.first().and_then(|m| m.thumbnail.clone()),
            round: false,
            actions: vec![
                HeaderAction::FolderRename,
                if folder.pinned {
                    HeaderAction::FolderUnpin
                } else {
                    HeaderAction::FolderPin
                },
                HeaderAction::FolderDelete,
            ],
        }));
        if members.is_empty() {
            self.page
                .sections
                .push(Section::Status("No playlists in this folder yet.".into()));
        }
        self.page.sections.push(Section::Cards(
            members
                .into_iter()
                .map(|m| {
                    let missing = self
                        .organisation
                        .complete
                        .as_ref()
                        .is_some_and(|ids| !ids.contains(&m.playlist_id));
                    org::card(
                        m.playlist_id.clone(),
                        if missing {
                            format!("Unavailable · {}", m.title)
                        } else {
                            m.title.clone()
                        },
                        format!("In: {}", folder.name),
                        m.thumbnail.clone(),
                        if missing {
                            RowKind::UnavailablePlaylist
                        } else {
                            RowKind::Playlist
                        },
                    )
                })
                .collect(),
        ));
    }
    fn organisation_status(&self) -> String {
        if !self.health.signed_in {
            "Sign in to organise playlists".into()
        } else if self.history.as_ref().is_some_and(|h| {
            h.status()
                .borrow()
                .account
                .as_ref()
                .is_some_and(|a| a.starts_with("pending:"))
        }) {
            "Waiting to identify your account…".into()
        } else if !self.organisation.error.is_empty() {
            self.organisation.error.clone()
        } else if self.organisation.scope.is_none() {
            "Playlist organisation is unavailable. Please retry.".into()
        } else if self.organisation.snapshot.is_none() {
            "Loading playlist organisation…".into()
        } else {
            String::new()
        }
    }
    pub(super) fn organisation_view(&self) -> org::View {
        let mut dialog = self.organisation.dialog.clone();
        if let Some(d) = &mut dialog
            && d.kind == "tags"
        {
            let query = d.value.trim().to_lowercase();
            d.choices
                .retain(|(_, text)| text.to_lowercase().contains(&query));
        }
        let mut chips = Vec::new();
        if self.organisation_enabled()
            && let Some(s) = &self.organisation.snapshot
        {
            chips.extend(s.filters.iter().map(|f| org::Chip {
                id: f.id.clone(),
                text: f.name.clone(),
                saved: true,
                selected: false,
            }));
            let mut tags = org::tag_names(s);
            for key in &self.organisation.tags {
                tags.entry(key.clone()).or_insert_with(|| key.clone());
            }
            chips.extend(tags.into_iter().map(|(id, text)| org::Chip {
                selected: self.organisation.tags.contains(&id),
                id,
                text,
                saved: false,
            }));
        }
        org::View {
            visible: org::local(&self.page.route),
            enabled: self.organisation_enabled() && !self.organisation.writing,
            active: self.filter.active() || !self.organisation.tags.is_empty(),
            status: self.organisation_status(),
            chips,
            sort: self.organisation.sort,
            dialog,
            artwork: self
                .organisation
                .snapshot
                .iter()
                .flat_map(|s| {
                    s.folders.iter().map(|f| {
                        (
                            f.id.clone(),
                            s.members
                                .iter()
                                .filter(|m| m.folder_id == f.id)
                                .take(4)
                                .filter_map(|m| m.thumbnail.clone())
                                .collect(),
                        )
                    })
                })
                .collect(),
        }
    }
    pub(super) fn organisation_flat(&self) -> Option<Vec<FlatRow>> {
        if self.page.route != Route::Library(LibraryTab::Playlists) {
            return None;
        }
        let empty = Snapshot::default();
        let snapshot = if self.organisation_enabled() {
            self.organisation.snapshot.as_ref().unwrap()
        } else {
            &empty
        };
        Some(org::project(
            snapshot,
            &org::playlists(&self.page.sections),
            &self.filter.query,
            &self.organisation.tags,
            self.organisation.sort,
        ))
    }
    pub(super) fn organisation_filter_view(
        &self,
        rows: &[FlatRow],
    ) -> Option<crate::vm::filter::View> {
        if self.page.route != Route::Library(LibraryTab::Playlists) {
            return None;
        }
        let total = org::playlists(&self.page.sections).len();
        let matched: usize = rows
            .iter()
            .map(|r| match r {
                FlatRow::Cards { cards, .. } => {
                    cards.iter().filter(|c| c.kind == RowKind::Playlist).count()
                }
                _ => 0,
            })
            .sum();
        let partial = self.page.incomplete
            || self.filter.capped
            || self.filter.failed
            || matches!(
                self.page.freshness,
                Freshness::Failed(_)
                    | Freshness::Offline { .. }
                    | Freshness::Cached {
                        refreshing: false,
                        ..
                    }
            );
        let active = self.filter.active() || !self.organisation.tags.is_empty();
        let loading =
            self.page.cursor.is_some() || !matches!(self.page.freshness, Freshness::Fresh);
        let status = if partial {
            format!(
                "Showing matches from the first {} playlists. The rest couldn't be loaded.",
                filter::format_count(total)
            )
        } else if loading && (active || self.organisation_auto_load()) {
            format!("{} playlists loaded so far", filter::format_count(total))
        } else if active {
            format!(
                "{} of {} playlists",
                filter::format_count(matched),
                filter::format_count(total)
            )
        } else {
            String::new()
        };
        Some(filter::View {
            visit: self.seq,
            label: "Filter playlists",
            status,
            retry: self.filter.failed && !self.filter.capped,
            first_row: None,
        })
    }
    fn organisation_write(&mut self, write: Write, refresh: bool) {
        if !self.organisation_enabled() || self.organisation.writing {
            return;
        }
        let scope = self.organisation.scope.clone().unwrap();
        let port = self.history.clone().unwrap();
        // A pre-write snapshot must never reintroduce removed local data.
        let refresh_due = self.organisation.due || self.organisation.reading;
        self.organisation.token = self.organisation.token.wrapping_add(1);
        self.organisation.reading = false;
        self.organisation.due = false;
        self.organisation.writing = true;
        self.mutations += 1;
        self.ui.mutations_pending(self.epoch, self.mutations);
        // Capture accepted follow-up work now; closing a dialog must not discard the move.
        let move_after_create = (matches!(&write, Write::Folder { id: None, .. })
            && self
                .organisation
                .dialog
                .as_ref()
                .is_some_and(|d| d.kind == "folder-for-move"))
        .then(|| self.organisation.target.clone())
        .flatten();
        let (epoch, token) = (self.epoch, self.organisation.token);
        let deleted_folder = match &write {
            Write::DeleteFolder(id) => Some(id.clone()),
            _ => None,
        };
        self.spawn(async move {
            let mut result = port
                .organisation_write(scope.0, scope.1.clone(), write)
                .await;
            if let (Ok(id), Some(target)) = (&result, move_after_create) {
                let id = id.clone();
                result = port
                    .organisation_write(
                        scope.0,
                        scope.1.clone(),
                        Write::Move {
                            playlist_id: target.id,
                            folder_id: Some(id.clone()),
                            title: target.title,
                            thumbnail: target.thumbnail,
                        },
                    )
                    .await
                    .map(|_| id);
            }
            Internal::Organisation(Event::Wrote {
                epoch,
                token,
                scope,
                refresh,
                deleted_folder,
                result,
            })
        });
        if refresh_due {
            self.organisation_changed();
        }
    }
    pub(super) fn organisation_event(&mut self, event: Event) {
        match event {
            Event::Wrote {
                epoch,
                token,
                scope,
                refresh,
                deleted_folder,
                result,
            } => {
                self.mutations = self.mutations.saturating_sub(1);
                self.ui.mutations_pending(self.epoch, self.mutations);
                if epoch == self.epoch
                    && token == self.organisation.token
                    && Some(&scope) == self.organisation_scope().as_ref()
                {
                    self.organisation.writing = false;
                    let deleted_folder = deleted_folder.filter(|_| result.is_ok());
                    match result {
                        Ok(_) => {
                            self.organisation.error.clear();
                            if !refresh {
                                self.organisation.dialog = None;
                                self.organisation.target = None;
                            }
                        }
                        Err(error) => {
                            self.organisation.error = error.clone();
                            if let Some(dialog) = &mut self.organisation.dialog {
                                dialog.error = error;
                            }
                        }
                    }
                    // Refresh after success or failure, including changes received during the write.
                    self.organisation.token = self.organisation.token.wrapping_add(1);
                    self.organisation.reading = false;
                    self.organisation.due = false;
                    self.organisation_read();
                    if deleted_folder
                        .as_ref()
                        .is_some_and(|id| self.page.route == Route::PlaylistFolder(id.clone()))
                    {
                        self.open(Route::Library(LibraryTab::Playlists), Open::Replace);
                    } else if org::local(&self.page.route) {
                        // The write updates the shown page within its visit; a page the user
                        // has left since does not depend on it.
                        self.render_page_update(refresh);
                    }
                    if deleted_folder.is_some() {
                        self.toast("Folder deleted");
                    }
                }
                self.start_pending_account();
            }
            Event::Read {
                epoch,
                token,
                scope,
                result,
            } if epoch == self.epoch
                && token == self.organisation.token
                && Some(&scope) == self.organisation_scope().as_ref() =>
            {
                self.organisation.reading = false;
                match result {
                    Ok(snapshot) => self.organisation.snapshot = Some(snapshot),
                    Err(error) => self.organisation.error = error,
                }
                if self.organisation.due {
                    self.organisation.due = false;
                    self.organisation_read();
                }
                // A late read for a page the user has left must not render the current one.
                if org::local(&self.page.route) {
                    self.render_page_update(true);
                }
            }
            Event::Due {
                epoch,
                token,
                scope,
            } if epoch == self.epoch
                && token == self.organisation.token
                && Some(&scope) == self.organisation_scope().as_ref()
                && !self.organisation.reading =>
            {
                self.organisation.due = false;
                self.organisation_read();
            }
            _ => {}
        }
    }
    pub(super) fn organisation_menu(&mut self, action: &str, row: &Row) -> bool {
        if !org::local(&self.page.route) {
            return false;
        }
        if row.kind == RowKind::UnavailablePlaylist && action != "folder-remove" {
            return true;
        }
        let local_action = matches!(
            action,
            "folder-move"
                | "folder-remove"
                | "tags-edit"
                | "folder-rename"
                | "folder-pin"
                | "folder-delete"
                | "folder-up"
                | "folder-down"
        );
        if !local_action {
            return row.kind == RowKind::Folder;
        }
        if !self.organisation_enabled() || self.organisation.writing {
            return true;
        }
        let snapshot = self.organisation.snapshot.as_ref().unwrap();
        let folder = snapshot.folders.iter().find(|f| f.id == row.id);
        let editor = |kind: &str, title: &str, value: String| org::Editor {
            kind: kind.into(),
            id: row.id.clone(),
            title: title.into(),
            value,
            ..Default::default()
        };
        match action {
            "folder-move" if row.kind == RowKind::Playlist => {
                let mut dialog = editor("move", "Move to folder", String::new());
                dialog.choices = snapshot
                    .folders
                    .iter()
                    .map(|f| (f.id.clone(), f.name.clone()))
                    .collect();
                if snapshot.members.iter().any(|m| m.playlist_id == row.id) {
                    dialog
                        .choices
                        .push(("remove".into(), "Remove from folder".into()));
                }
                dialog.choices.push(("new".into(), "New folder…".into()));
                self.organisation_edit(dialog);
                self.organisation.target = Some(row.clone());
            }
            "tags-edit" if row.kind == RowKind::Playlist => {
                let mut dialog = editor("tags", "Edit tags (1–30 characters each)", String::new());
                dialog.tags = snapshot.tags.get(&row.id).cloned().unwrap_or_default();
                dialog.choices = org::tag_names(snapshot).into_iter().collect();
                self.organisation_edit(dialog);
            }
            "folder-remove" => self.organisation_write(
                Write::Move {
                    playlist_id: row.id.clone(),
                    folder_id: None,
                    title: row.title.clone(),
                    thumbnail: row.thumbnail.clone(),
                },
                false,
            ),
            "folder-rename" if folder.is_some() => self.organisation_edit(editor(
                "folder",
                "Rename folder (1–60 characters)",
                row.title.clone(),
            )),
            "folder-delete" if folder.is_some() => self.organisation_edit(editor(
                "delete",
                "Delete folder? Playlists and tags will be kept.",
                String::new(),
            )),
            "folder-pin" if folder.is_some() => self.organisation_write(
                Write::Pin {
                    id: row.id.clone(),
                    pinned: !folder.unwrap().pinned,
                },
                false,
            ),
            "folder-up" | "folder-down" if folder.is_some() => self.organisation_write(
                Write::Reorder {
                    id: row.id.clone(),
                    down: action == "folder-down",
                },
                false,
            ),
            _ => {}
        }
        self.render_page();
        true
    }
    pub(super) fn organisation_header(&mut self, action: HeaderAction) -> bool {
        let key = match action {
            HeaderAction::FolderRename => "folder-rename",
            HeaderAction::FolderPin | HeaderAction::FolderUnpin => "folder-pin",
            HeaderAction::FolderDelete => "folder-delete",
            _ => return false,
        };
        if let Route::PlaylistFolder(id) = &self.page.route {
            let row = org::card(
                id.clone(),
                self.page.title.clone(),
                String::new(),
                None,
                RowKind::Folder,
            );
            self.organisation_menu(key, &row);
        }
        true
    }
    pub(super) fn organisation_command(&mut self, action: &str, id: &str, value: &str) {
        if action == "cancel" {
            self.organisation.dialog = None;
            self.organisation.target = None;
        } else if action == "clear-filter" {
            // Tag, saved-filter and sort choices show another list: a new visit. Dialogs, edits
            // and their completion stay within the visit.
            self.new_visit();
            self.organisation.tags.clear();
            self.filter_edited("");
            self.ui.send(UiUpdate::OrganisationFilter(String::new()));
        } else if action == "retry" {
            self.organisation.error.clear();
            self.organisation.observed.clear();
            self.organisation_read();
        } else if action == "sort" {
            self.new_visit();
            self.organisation.sort = value.parse::<usize>().unwrap_or(0).min(2);
        } else if self.organisation_enabled() && !self.organisation.writing {
            match action {
                "new-folder" => self.organisation_edit(org::Editor {
                    kind: "folder".into(),
                    title: "New folder (1–60 characters)".into(),
                    ..Default::default()
                }),
                "tag" => {
                    self.new_visit();
                    if self.organisation.tags.iter().any(|t| t == id) {
                        self.organisation.tags.retain(|t| t != id);
                    } else if self.organisation.tags.len() < 20 {
                        self.organisation.tags.push(id.into());
                    }
                }
                "apply" => {
                    if let Some(f) = self
                        .organisation
                        .snapshot
                        .as_ref()
                        .and_then(|s| s.filters.iter().find(|f| f.id == id))
                        .cloned()
                    {
                        self.new_visit();
                        self.organisation.tags = f.tags;
                        self.filter.text = f.text.clone();
                        self.filter.query = f.text.clone();
                        self.filter.matcher = filter::Matcher::new(&f.text);
                        self.ui.send(UiUpdate::OrganisationFilter(f.text));
                    }
                }
                "save-filter" if self.filter.active() || !self.organisation.tags.is_empty() => self
                    .organisation_edit(org::Editor {
                        kind: "filter".into(),
                        title: "Save filter (1–40 characters)".into(),
                        ..Default::default()
                    }),
                "rename-filter" => {
                    if let Some(f) = self
                        .organisation
                        .snapshot
                        .as_ref()
                        .and_then(|s| s.filters.iter().find(|f| f.id == id))
                    {
                        self.organisation_edit(org::Editor {
                            kind: "filter".into(),
                            id: id.into(),
                            title: "Rename filter (1–40 characters)".into(),
                            value: f.name.clone(),
                            ..Default::default()
                        });
                    }
                }
                "delete-filter" => self.organisation_write(Write::DeleteFilter(id.into()), false),
                "value" => {
                    if let Some(d) = &mut self.organisation.dialog {
                        d.value = value.into();
                    }
                }
                "remove-tag" => {
                    if let Some(d) = &mut self.organisation.dialog {
                        d.tags.retain(|t| t != id);
                    }
                }
                "add-tag" => {
                    if let Some(d) = &mut self.organisation.dialog {
                        let mut tags = d.tags.clone();
                        tags.push(if id.is_empty() {
                            d.value.clone()
                        } else {
                            id.into()
                        });
                        match ytm_core::history::organisation::normalize_tags(&tags) {
                            Ok(tags) => {
                                d.tags = tags;
                                d.value.clear();
                                d.error.clear();
                            }
                            Err(e) => d.error = e.to_string(),
                        }
                    }
                }
                "choose" => {
                    if let Some(target) = self.organisation.target.clone() {
                        if id == "new" {
                            self.organisation_edit(org::Editor {
                                kind: "folder-for-move".into(),
                                title: "New folder (1–60 characters)".into(),
                                ..Default::default()
                            });
                        } else if self
                            .organisation
                            .snapshot
                            .as_ref()
                            .is_some_and(|s| id == "remove" || s.folders.iter().any(|f| f.id == id))
                        {
                            self.organisation_write(
                                Write::Move {
                                    playlist_id: target.id,
                                    folder_id: (id != "remove").then(|| id.into()),
                                    title: target.title,
                                    thumbnail: target.thumbnail,
                                },
                                false,
                            );
                        }
                    }
                }
                "submit" => self.organisation_submit(),
                _ => {}
            }
        }
        self.render_page();
    }
    pub(super) fn organisation_editor_command(
        &mut self,
        action: &str,
        id: &str,
        value: &str,
        epoch: u64,
        revision: u64,
    ) {
        if epoch == self.epoch
            && self
                .organisation
                .dialog
                .as_ref()
                .is_some_and(|d| d.revision == revision)
        {
            self.organisation_command(action, id, value);
        }
    }
    fn organisation_submit(&mut self) {
        let Some(d) = self.organisation.dialog.clone() else {
            return;
        };
        let write = match d.kind.as_str() {
            "folder" | "folder-for-move" => Write::Folder {
                id: (!d.id.is_empty()).then_some(d.id),
                name: d.value,
            },
            "delete" => Write::DeleteFolder(d.id),
            "tags" => {
                let mut tags = d.tags;
                if !d.value.trim().is_empty() {
                    tags.push(d.value);
                }
                Write::Tags {
                    playlist_id: d.id,
                    tags,
                }
            }
            "filter" => {
                let saved = self
                    .organisation
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.filters.iter().find(|f| f.id == d.id));
                Write::Filter {
                    id: (!d.id.is_empty()).then_some(d.id.clone()),
                    name: d.value,
                    text: saved.map_or_else(|| self.filter.text.clone(), |f| f.text.clone()),
                    tags: saved.map_or_else(|| self.organisation.tags.clone(), |f| f.tags.clone()),
                }
            }
            _ => return,
        };
        self.organisation_write(write, false);
    }
}
