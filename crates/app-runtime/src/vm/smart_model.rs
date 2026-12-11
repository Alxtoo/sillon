use super::*;
use crate::{
    smart_playlists::{Read, ReadResult, Write},
    vm::smart_editor::Editor,
};
use ytm_core::smart::{Evaluation, SmartPlaylist};
#[path = "smart_assist.rs"]
pub mod assist;
type Scope = (Option<u64>, String);
#[derive(Default)]
pub(super) struct State {
    scope: Option<Scope>,
    assist: assist::Assistant,
    revision: u64,
    token: u64,
    seed: u64,
    task: Option<tokio::task::AbortHandle>,
    editor: Option<Editor>,
    result: Option<Evaluation>,
    rules: Option<SmartPlaylist>,
    counts: HashMap<String, usize>,
    confirm: bool,
    writing: bool,
    due: bool,
    last: Option<tokio::time::Instant>,
    /// Editors open with the nested tree editor (GPUI only).
    tree: bool,
}
impl State {
    /// Start over for another account. The tree capability is the frontend's, not account
    /// state, so it survives (GPUI keeps its tree editor; Slint's stays off).
    pub(super) fn reset(&mut self) {
        *self = Self {
            tree: self.tree,
            // A queued read may return after the same account and session reopen.
            token: self.token.wrapping_add(1),
            ..Self::default()
        };
    }
}
pub(super) enum Event {
    Assistant {
        instance: u64,
        revision: u64,
        result: Result<Option<SmartPlaylist>, crate::ai::Error>,
    },
    Due {
        token: u64,
        scope: Scope,
    },
    Read {
        token: u64,
        scope: Scope,
        result: Result<ReadResult, String>,
        preview: bool,
    },
    Wrote {
        epoch: u64,
        scope: Scope,
        route: Route,
        result: Result<String, String>,
        kind: &'static str,
    },
}
fn local(route: &Route) -> bool {
    matches!(
        route,
        Route::Library(LibraryTab::Smart) | Route::SmartPlaylist(_) | Route::SmartPlaylistEdit(_)
    )
}
fn header(title: String, subtitle: String, actions: Vec<HeaderAction>) -> Section {
    Section::Header(pages::Header {
        title,
        subtitle,
        detail: String::new(),
        thumbnail: None,
        round: false,
        actions,
    })
}
fn track_subtitle(m: &ytm_core::smart::Match) -> String {
    let artists = m.track.artist_line();
    if artists.is_empty() {
        m.reason.clone()
    } else {
        format!("{artists} · {}", m.reason)
    }
}
impl<B: BrowsePort, P: PlayerPort, A: AccountPort, U: UiSink> AppModel<B, P, A, U> {
    fn smart_scope(&self) -> Option<Scope> {
        if self.busy_account || !self.health.signed_in {
            return None;
        }
        let status = self.history.as_ref()?.status().borrow().clone();
        let account = status
            .account
            .filter(|a| ytm_core::history::library::valid_account(a))?;
        status.available.then_some((status.session, account))
    }
    pub(super) fn smart_active(&self) -> bool {
        self.smart.scope.is_some() && self.smart.scope == self.smart_scope()
    }
    pub(super) fn smart_account_changing(&mut self) {
        if self.smart.assist.view.open && matches!(self.page.route, Route::SmartPlaylistEdit(_)) {
            self.assistant_cancel("Account change in progress.");
            self.close_assistant();
            self.smart_leave_assistant();
            self.push_smart_editor();
        }
    }
    pub(super) fn smart_leave_assistant(&mut self) {
        self.smart.assist = assist::Assistant::default();
    }
    pub(super) fn smart_invalidate(&mut self) {
        self.smart.token = self.smart.token.wrapping_add(1);
        self.smart.due = false;
        if let Some(task) = self.smart.task.take() {
            task.abort();
        }
    }
    pub(super) fn open_smart(&mut self, route: &Route) -> bool {
        if !local(route) {
            return false;
        }
        self.smart_leave_assistant();
        self.smart_invalidate();
        self.seq += 1;
        let scope = self.smart_scope();
        if self.smart.scope != scope {
            self.smart.counts.clear();
        }
        self.smart.scope = scope.clone();
        self.smart.editor = None;
        self.smart.result = None;
        self.smart.rules = None;
        self.smart.confirm = false;
        self.smart.seed = self
            .smart
            .seed
            .wrapping_add(ytm_core::now_unix() as u64)
            .wrapping_add(1);
        self.page = PageState::loading(route.clone());
        self.page.title = "Smart playlists".into();
        if scope.is_none() {
            let text = if !self.health.signed_in {
                "Sign in to use smart playlists"
            } else if self.history.as_ref().is_some_and(|h| {
                h.status()
                    .borrow()
                    .account
                    .as_ref()
                    .is_some_and(|a| a.starts_with("pending:"))
            }) {
                "Waiting to identify your account…"
            } else {
                "Smart playlists are unavailable for this run"
            };
            self.page.freshness = Freshness::Fresh;
            self.page.sections = vec![Section::Status(text.into())];
            // A blocked editor renders the regular signed-out/pending state.
            if matches!(route, Route::SmartPlaylistEdit(_)) {
                self.page.route = Route::Library(LibraryTab::Smart);
            }
            self.render_page();
            return true;
        }
        if matches!(route, Route::SmartPlaylistEdit(_)) {
            let mut loading = Editor::new(&SmartPlaylist::default(), vec![]);
            loading.name.clear();
            loading.preview = "Loading…".into();
            self.ui.send(UiUpdate::SmartEditor(loading));
        }
        self.render_page();
        self.smart_read(false);
        true
    }
    fn smart_read(&mut self, preview: bool) {
        let Some(scope) = self.smart_scope() else {
            return;
        };
        let Some(port) = self.history.clone() else {
            return;
        };
        let request = if preview {
            let Some(r) = self.smart.editor.as_ref().and_then(|e| e.rules().ok()) else {
                return;
            };
            Read::Preview(r)
        } else {
            match &self.page.route {
                Route::Library(LibraryTab::Smart) => Read::List,
                Route::SmartPlaylist(id) => Read::Open(id.clone()),
                Route::SmartPlaylistEdit(id) => Read::Editor(id.clone()),
                _ => return,
            }
        };
        self.smart_invalidate();
        if self.smart.tree && matches!(self.page.route, Route::SmartPlaylistEdit(_)) {
            self.smart.assist.read_library = Some(assist::Library::snapshot(port.as_ref()));
        }
        if preview && self.smart.assist.view.ready {
            self.assistant_preview(false);
            self.push_smart_editor();
        }
        let token = self.smart.token;
        let seed = self.smart.seed;
        let enabled = self.settings.listening_history;
        let tx = self.internal.clone();
        self.smart.last = Some(tokio::time::Instant::now());
        self.smart.due = false;
        self.smart.task = Some(self.tasks.spawn(async move {
            let result = port
                .smart_read(scope.0, scope.1.clone(), request, enabled, seed)
                .await;
            let _ = tx.send(Internal::Smart(Event::Read {
                token,
                scope,
                result,
                preview,
            }));
        }));
    }
    pub(super) fn smart_changed(&mut self) {
        if !local(&self.page.route) {
            return;
        }
        if self.smart_scope() != self.smart.scope {
            self.open_smart(&self.page.route.clone());
            return;
        }
        self.assistant_check();
        if self.smart.due || self.smart.scope.is_none() {
            return;
        }
        self.smart.due = true;
        let token = self.smart.token;
        let scope = self.smart.scope.clone().unwrap();
        let deadline =
            self.smart.last.unwrap_or_else(tokio::time::Instant::now) + Duration::from_secs(10);
        self.spawn(async move {
            tokio::time::sleep_until(deadline).await;
            Internal::Smart(Event::Due { token, scope })
        });
    }
    pub(super) fn smart_event(&mut self, event: Event) {
        match event {
            Event::Assistant {
                instance,
                revision,
                result,
            } => self.assistant_response(instance, revision, result),
            Event::Due { token, scope }
                if token == self.smart.token
                    && Some(&scope) == self.smart_scope().as_ref()
                    && local(&self.page.route) =>
            {
                self.smart.due = false;
                self.smart_read(self.smart.editor.is_some());
            }
            Event::Read {
                token,
                scope,
                result,
                preview,
            } if token == self.smart.token
                && Some(&scope) == self.smart_scope().as_ref()
                && local(&self.page.route) =>
            {
                self.smart.task = None;
                if preview && !self.assistant_check() {
                    return;
                }
                match result {
                    Err(message) => {
                        if preview {
                            self.assistant_preview(false);
                        }
                        if let Some(e) = &mut self.smart.editor {
                            e.preview = message;
                            self.push_smart_editor();
                        } else {
                            if matches!(self.page.route, Route::SmartPlaylistEdit(_)) {
                                let mut failed = Editor::new(&SmartPlaylist::default(), vec![]);
                                failed.name.clear();
                                failed.preview.clear();
                                failed.error = message.clone();
                                self.ui.send(UiUpdate::SmartEditor(failed));
                            }
                            self.page.freshness = Freshness::Failed(message);
                            self.render_page();
                        }
                    }
                    Ok(result) => self.smart_result(result, preview),
                }
            }
            Event::Wrote {
                epoch,
                scope,
                route,
                result,
                kind,
            } => {
                self.mutations = self.mutations.saturating_sub(1);
                self.ui.mutations_pending(self.epoch, self.mutations);
                self.smart.writing = false;
                if epoch == self.epoch && Some(&scope) == self.smart_scope().as_ref() {
                    match result {
                        Ok(value) if kind == "export" => {
                            self.toast(format!("Exported to Downloads\\{value}"))
                        }
                        Ok(id) if self.page.route == route => {
                            self.smart.counts.remove(&id);
                            self.open(
                                if kind == "delete" {
                                    Route::Library(LibraryTab::Smart)
                                } else {
                                    Route::SmartPlaylist(id)
                                },
                                Open::Replace,
                            );
                        }
                        Ok(_) => {}
                        Err(message) => {
                            self.toast(message);
                            self.push_smart_editor();
                        }
                    }
                }
                self.start_pending_account();
            }
            _ => {}
        }
    }
    fn smart_result(&mut self, result: ReadResult, preview: bool) {
        self.assistant_indexed();
        if preview {
            if self.smart.tree
                && let Some(editor) = &mut self.smart.editor
                && editor.playlists != result.playlists
            {
                editor.playlists = result.playlists;
                if let Some(tree) = &mut editor.tree {
                    tree.refresh(&editor.playlists);
                }
                if !self.assistant_check() {
                    return;
                }
                self.validate_editor();
            }
            let reviewing = self.smart.assist.view.reviewing;
            if let Some(editor) = &mut self.smart.editor {
                editor.preview = result
                    .evaluation
                    .as_ref()
                    .map(|e| {
                        let mut text = format!("{} songs match", e.total);
                        if reviewing {
                            if e.total == 0 {
                                text.push_str(" · No indexed songs satisfy these rules.");
                            }
                            if !e.quality.index_complete {
                                text.push_str("\nPartial library index: matches may be missing.");
                            }
                            if !e.quality.history_enabled {
                                text.push_str(
                                    "\nListening history is off. Plays and skips are not updating.",
                                );
                            }
                            if let Some(since) = e.quality.recording_since {
                                text.push_str(&format!(
                                    "\nHistory coverage begins {}.",
                                    crate::listening_history::local_date(since, false)
                                ));
                            } else {
                                text.push_str("\nNo recorded listening-history coverage.");
                            }
                        }
                        for m in e.matches.iter().take(10) {
                            text.push_str(&format!("\n{} · {}", m.track.title, track_subtitle(m)));
                        }
                        text
                    })
                    .unwrap_or_else(|| "No preview".into());
                let valid = result.evaluation.is_some() && editor.can_save;
                self.assistant_preview(valid);
                self.push_smart_editor();
            }
            return;
        }
        self.page.freshness = Freshness::Fresh;
        match self.page.route.clone() {
            Route::Library(LibraryTab::Smart) => {
                self.page.sections = vec![header(
                    "Smart playlists".into(),
                    String::new(),
                    vec![HeaderAction::SmartNew],
                )];
                if !result.built {
                    self.page.sections.push(Section::Status(
                        "Turn on listening history in Settings to build your library index first."
                            .into(),
                    ));
                }
                if result.definitions.is_empty() {
                    self.page.sections.push(Section::Status("Create a smart playlist from your liked songs, playlists and listening history.".into()));
                }
                self.page.sections.push(Section::Rows {
                    list: false,
                    rows: result
                        .definitions
                        .iter()
                        .map(|d| Row {
                            kind: crate::vm::rows::RowKind::Playlist,
                            id: d.id.clone(),
                            title: d.name.clone(),
                            subtitle: if d.rules.is_err() {
                                "This smart playlist can't be read".into()
                            } else {
                                self.smart
                                    .counts
                                    .get(&d.id)
                                    .map(|n| format!("{n} songs"))
                                    .unwrap_or_else(|| "Not evaluated yet".into())
                            },
                            duration: String::new(),
                            thumbnail: None,
                            track: None,
                            set_video_id: None,
                            album_id: None,
                            artist_id: None,
                        })
                        .collect(),
                });
            }
            Route::SmartPlaylist(id) => {
                self.smart.rules = result.rules;
                self.smart.result = result.evaluation;
                if let Some(e) = &self.smart.result {
                    self.smart.counts.insert(id, e.matches.len());
                }
                self.smart_page(result.invalid);
            }
            Route::SmartPlaylistEdit(_) => {
                let rules = result.rules.unwrap_or_default();
                let mut editor = Editor::new(&rules, result.playlists);
                if self.smart.tree {
                    editor.enable_tree(&rules.root);
                }
                editor.existing = matches!(self.page.route, Route::SmartPlaylistEdit(Some(_)));
                if result.invalid {
                    editor.preview =
                        "This smart playlist can't be read. Rules have been reset.".into();
                }
                self.page.title = if editor.existing {
                    "Edit smart playlist"
                } else {
                    "New smart playlist"
                }
                .into();
                self.smart.editor = Some(editor);
                self.render_page();
                self.validate_editor();
                self.schedule_preview();
                return;
            }
            _ => {}
        }
        self.render_page();
    }
    fn smart_page(&mut self, invalid: bool) {
        let name = self
            .smart
            .rules
            .as_ref()
            .map(|r| r.name.clone())
            .unwrap_or_else(|| "Smart playlist".into());
        self.page.title = name.clone();
        let mut actions = if invalid {
            vec![]
        } else {
            vec![
                HeaderAction::Play,
                HeaderAction::Shuffle,
                HeaderAction::SmartAdd,
                HeaderAction::SmartExport,
            ]
        };
        actions.push(HeaderAction::SmartEdit);
        actions.push(if self.smart.confirm {
            HeaderAction::SmartConfirmDelete
        } else {
            HeaderAction::SmartDelete
        });
        if self.smart.confirm {
            actions.push(HeaderAction::SmartCancelDelete);
        }
        let count = self.smart.result.as_ref().map_or(0, |e| e.matches.len());
        let mut notes = vec![];
        if let Some(e) = &self.smart.result {
            if !e.quality.index_complete {
                notes.push(format!(
                    "Based on an incomplete library index ({} sources incomplete)",
                    e.quality.index_partial_sources
                ));
            }
            if let Some(since) = e.quality.recording_since {
                notes.push(format!(
                    "Play counts since {}",
                    crate::listening_history::local_date(since, false)
                ));
            }
            if !e.quality.history_enabled {
                notes.push(
                    "Listening history is off — play counts and the library index aren't updating"
                        .into(),
                );
            }
        }
        self.page.sections = vec![header(name, format!("{count} songs"), actions)];
        if let Section::Header(h) = &mut self.page.sections[0] {
            h.thumbnail = self
                .smart
                .result
                .as_ref()
                .and_then(|e| e.matches.first())
                .and_then(|m| m.track.thumbnail.clone());
        }
        if invalid {
            self.page
                .sections
                .push(Section::Status("This smart playlist can't be read".into()));
        }
        for note in notes {
            self.page.sections.push(Section::Warning(note));
        }
        if self.smart.confirm {
            self.page.sections.push(Section::Status(
                "Delete this smart playlist? Listening history will be kept.".into(),
            ));
        }
        if let Some(e) = &self.smart.result {
            self.page.sections.push(Section::Rows {
                list: true,
                rows: e
                    .matches
                    .iter()
                    .map(|m| {
                        let mut row = Row::from_track(&m.track);
                        row.subtitle = track_subtitle(m);
                        row
                    })
                    .collect(),
            });
        }
    }
    pub(super) fn smart_header(&mut self, action: HeaderAction) -> bool {
        if !local(&self.page.route) {
            return false;
        }
        if !self.smart_active() || self.smart.writing {
            return true;
        }
        let id = match &self.page.route {
            Route::SmartPlaylist(id) => Some(id.clone()),
            _ => None,
        };
        match action {
            HeaderAction::SmartNew => self.open(Route::SmartPlaylistEdit(None), Open::Push),
            HeaderAction::SmartEdit => self.open(Route::SmartPlaylistEdit(id), Open::Push),
            HeaderAction::SmartDelete | HeaderAction::SmartCancelDelete => {
                self.smart.confirm = action == HeaderAction::SmartDelete;
                self.smart_page(self.smart.result.is_none());
                self.render_page();
            }
            HeaderAction::SmartConfirmDelete if self.smart.confirm => {
                if let Some(id) = id {
                    self.smart_write(Write::Delete(id), "delete");
                }
            }
            HeaderAction::SmartAdd => {
                let tracks = actions::list_tracks(&self.page.sections);
                self.queue_tracks(tracks, How::Add);
            }
            HeaderAction::SmartExport => {
                if let (Some(rules), Some(evaluation)) =
                    (self.smart.rules.clone(), self.smart.result.clone())
                {
                    self.smart_write(Write::Export { rules, evaluation }, "export");
                }
            }
            HeaderAction::Play | HeaderAction::Shuffle => return false,
            _ => {}
        }
        true
    }
    fn smart_write(&mut self, request: Write, kind: &'static str) {
        let (Some(scope), Some(port)) = (self.smart_scope(), self.history.clone()) else {
            return;
        };
        if self.smart.writing || !self.smart_active() {
            return;
        }
        // Writes leave pending/in-flight reads alive, including notifications received
        // during a write. Successful save/delete navigation invalidates the old route.
        self.smart.writing = true;
        self.mutations += 1;
        self.ui.mutations_pending(self.epoch, self.mutations);
        self.push_smart_editor();
        let epoch = self.epoch;
        let route = self.page.route.clone();
        self.spawn(async move {
            let result = port.smart_write(scope.0, scope.1.clone(), request).await;
            Internal::Smart(Event::Wrote {
                epoch,
                scope,
                route,
                result,
                kind,
            })
        });
    }
    fn push_smart_editor(&mut self) {
        if let Some(e) = &self.smart.editor {
            let mut view = e.clone();
            view.assistant = self.assistant_view();
            view.can_save &= !self.smart.writing && !self.smart.assist.view.open;
            self.ui.send(UiUpdate::SmartEditor(view));
        }
    }
    fn validate_editor(&mut self) {
        if let Some(editor) = &mut self.smart.editor {
            match editor.rules() {
                Ok(_) => {
                    editor.error.clear();
                    editor.can_save = true;
                }
                Err(error) => {
                    editor.error = error;
                    editor.can_save = false;
                    editor.preview.clear();
                }
            }
        }
        self.push_smart_editor();
    }
    fn schedule_preview(&mut self) {
        self.smart_invalidate();
        if self.smart.editor.as_ref().is_none_or(|e| !e.can_save) {
            return;
        }
        let Some(scope) = self.smart_scope() else {
            return;
        };
        let token = self.smart.token;
        self.smart.due = true;
        self.spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            Internal::Smart(Event::Due { token, scope })
        });
    }
    pub(super) fn smart_edit(&mut self, field: &str, index: usize, value: String) {
        if self.smart.writing || !self.smart_active() {
            return;
        }
        if field == "delete" {
            if self.smart.assist.view.open {
                return;
            }
            if let Route::SmartPlaylistEdit(Some(id)) = &self.page.route {
                self.open(Route::SmartPlaylist(id.clone()), Open::Replace);
                self.smart.confirm = true;
            }
            return;
        }
        if let Some(e) = &mut self.smart.editor {
            if e.tree.is_some() && field == "sort" && Some(e.sort) == value.parse().ok() {
                return;
            }
            e.edit(field, index, value);
            e.preview = "Evaluating…".into();
            self.assistant_edited();
            self.validate_editor();
            self.schedule_preview();
        }
    }
    /// Open smart playlist editors with the nested tree editor. GPUI calls this; Slint does not.
    pub fn with_smart_tree(mut self) -> Self {
        self.smart.tree = true;
        self
    }
    pub(super) fn smart_tree(&mut self, command: crate::vm::smart_tree::Command) {
        if self.smart.writing || !self.smart_active() {
            return;
        }
        if self.queued_tree_edit(&command) {
            return;
        }
        // A library/config invalidation may retire a request while a manual edit is queued.
        // The instance check below still admits edits to the surviving original draft.
        self.assistant_check();
        if let Some(e) = &mut self.smart.editor {
            let revision = e.tree.as_ref().map(|t| t.revision);
            if !e.tree_command(command) {
                return;
            }
            if e.tree.as_ref().map(|t| t.revision) == revision {
                self.push_smart_editor();
                return;
            }
            e.preview = "Evaluating…".into();
            self.assistant_edited();
            self.validate_editor();
            self.schedule_preview();
        }
    }
    pub(super) fn smart_save(&mut self) {
        if self.smart.assist.view.open {
            return;
        }
        if let Route::SmartPlaylistEdit(id) = self.page.route.clone()
            && let Some(Ok(rules)) = self.smart.editor.as_ref().map(Editor::rules)
        {
            self.smart_write(Write::Save { id, rules }, "save");
        }
    }
    pub(super) fn smart_cancel(&mut self) {
        if self.smart.assist.view.open {
            return;
        }
        if let Route::SmartPlaylistEdit(id) = self.page.route.clone() {
            self.open(
                id.map(Route::SmartPlaylist)
                    .unwrap_or(Route::Library(LibraryTab::Smart)),
                Open::Replace,
            );
        }
    }
}
