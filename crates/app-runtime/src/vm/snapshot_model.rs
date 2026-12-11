use super::*;
use crate::playlist_snapshots::{self as service, Loaded, Write};
use ytm_core::{history::snapshots::Snapshot, playlist_diff};
type Scope = (Option<u64>, String);
#[derive(Default)]
pub(super) struct State {
    pub(super) scope: Option<Scope>,
    pub(super) token: u64,
    task: Option<tokio::task::AbortHandle>,
    snapshots: Vec<Snapshot>,
    read_error: Option<String>,
    base: Option<i64>,
    current: Option<Loaded>,
    compare_current: bool,
    confirm: bool,
    writing: bool,
    write_scope: Option<Scope>,
    write_token: Option<(u64, u64)>,
    current_token: u64,
    current_task: Option<tokio::task::AbortHandle>,
    current_error: Option<String>,
    last: Option<tokio::time::Instant>,
    due: bool,
}
pub(super) enum Event {
    Read {
        token: u64,
        scope: Scope,
        result: Result<Vec<Snapshot>, String>,
    },
    Current {
        token: u64,
        scope: Scope,
        result: Result<Loaded, String>,
    },
    Wrote {
        epoch: u64,
        token: u64,
        scope: Scope,
        route: Route,
        result: Result<String, String>,
        deleted: bool,
    },
    Due {
        token: u64,
        scope: Scope,
    },
}
pub(super) fn local(route: &Route) -> bool {
    matches!(
        route,
        Route::PlaylistHistory(_) | Route::PlaylistSnapshot { .. }
    )
}
fn playlist(route: &Route) -> Option<&str> {
    match route {
        Route::Playlist(id)
        | Route::PlaylistHistory(id)
        | Route::PlaylistSnapshot {
            playlist_id: id, ..
        } => Some(id),
        _ => None,
    }
}
pub fn count(n: usize, one: &str, many: &str) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    format!("{out} {}", if n == 1 { one } else { many })
}
fn local_datetime(at: i64) -> String {
    let date = crate::listening_history::local_date(at, true);
    if date.len() == 15 && date.is_ascii() {
        format!(
            "{}-{}-{} {}:{}:{}",
            &date[..4],
            &date[4..6],
            &date[6..8],
            &date[9..11],
            &date[11..13],
            &date[13..15]
        )
    } else {
        date
    }
}
fn summary(old: &[String], new: &[String]) -> String {
    let d = playlist_diff::diff(old, new);
    if d.reorder_only {
        "Reordered only".into()
    } else if d.counts() == (0, 0, 0) {
        "No changes in order".into()
    } else {
        format!(
            "+{} · −{} · {} moved",
            count(d.added.len(), "", "").trim_end(),
            count(d.removed.len(), "", "").trim_end(),
            count(d.moved.len(), "", "").trim_end()
        )
    }
}
fn header(
    title: String,
    subtitle: String,
    thumbnail: Option<String>,
    actions: Vec<HeaderAction>,
) -> Section {
    Section::Header(pages::Header {
        title,
        subtitle,
        detail: String::new(),
        thumbnail,
        round: false,
        actions,
    })
}
impl<B: BrowsePort, P: PlayerPort, A: AccountPort, U: UiSink> AppModel<B, P, A, U> {
    fn snapshot_scope(&self) -> Option<Scope> {
        if self.busy_account || !self.health.signed_in {
            return None;
        }
        let s = self.history.as_ref()?.status().borrow().clone();
        let a = s
            .account
            .filter(|a| ytm_core::history::library::valid_account(a))?;
        s.available.then_some((s.session, a))
    }
    pub(super) fn snapshot_active(&self) -> bool {
        self.snapshots.scope.is_some() && self.snapshots.scope == self.snapshot_scope()
    }
    pub(super) fn snapshot_invalidate(&mut self) {
        self.snapshots.token = self.snapshots.token.wrapping_add(1);
        self.snapshots.due = false;
        self.snapshot_cancel_current();
        if let Some(task) = self.snapshots.task.take() {
            task.abort();
        }
    }
    fn snapshot_cancel_current(&mut self) {
        self.snapshots.current_token = self.snapshots.current_token.wrapping_add(1);
        if let Some(task) = self.snapshots.current_task.take() {
            task.abort();
        }
    }
    pub(super) fn snapshot_retry(&mut self) -> bool {
        if local(&self.page.route) && self.snapshot_active() && self.snapshots.read_error.is_some()
        {
            self.snapshot_read();
            return true;
        }
        self.snapshot_retry_current()
    }
    fn snapshot_retry_current(&mut self) -> bool {
        if !local(&self.page.route)
            || !self.snapshots.compare_current
            || self.snapshots.current_error.is_none()
            || !self.snapshot_active()
        {
            return false;
        }
        if let Some(index) = self.page.sections.iter().find_map(|s| match s {
            Section::SnapshotCompare { selected, .. } => Some(*selected),
            _ => None,
        }) {
            self.snapshot_compare(index);
            return true;
        }
        false
    }
    pub(super) fn snapshot_header_actions(&mut self) {
        let enabled =
            matches!(self.page.route, Route::Playlist(_)) && self.snapshot_scope().is_some();
        if let Some(Section::Header(h)) = self.page.sections.first_mut() {
            h.actions.retain(|a| {
                !matches!(
                    a,
                    HeaderAction::SnapshotHistory | HeaderAction::SnapshotSave
                )
            });
            if enabled {
                h.actions
                    .extend([HeaderAction::SnapshotHistory, HeaderAction::SnapshotSave]);
            }
        }
    }
    pub(super) fn open_snapshots(&mut self, route: &Route) -> bool {
        if !local(route) {
            return false;
        }
        self.snapshot_invalidate();
        self.seq += 1;
        if self.snapshots.write_scope.is_some()
            && self.snapshots.write_scope != self.snapshot_scope()
        {
            self.snapshots.writing = false;
            self.snapshots.write_scope = None;
            self.snapshots.write_token = None;
        }
        self.snapshots.scope = self.snapshot_scope();
        self.snapshots.snapshots.clear();
        self.snapshots.read_error = None;
        self.snapshots.base = None;
        self.snapshots.current = None;
        self.snapshots.current_error = None;
        self.snapshots.compare_current = false;
        self.snapshots.confirm = false;
        let title = if playlist(&self.page.route) == playlist(route) && !self.page.title.is_empty()
        {
            self.page.title.clone()
        } else {
            "Playlist history".into()
        };
        self.page = PageState::loading(route.clone());
        self.page.title = title;
        if self.snapshots.scope.is_none() {
            self.page.freshness = Freshness::Fresh;
            self.page.sections = vec![Section::Status(
                if !self.health.signed_in {
                    "Sign in to see playlist history"
                } else if self.history.as_ref().is_some_and(|h| {
                    h.status()
                        .borrow()
                        .account
                        .as_ref()
                        .is_some_and(|a| a.starts_with("pending:"))
                }) {
                    "Waiting to identify your account…"
                } else {
                    "Playlist history is unavailable for this run"
                }
                .into(),
            )];
        } else {
            self.snapshot_read();
        }
        self.render_page();
        true
    }
    fn snapshot_read(&mut self) {
        let (Some(scope), Some(port), Some(id)) = (
            self.snapshot_scope(),
            self.history.clone(),
            playlist(&self.page.route).map(str::to_string),
        ) else {
            return;
        };
        // Reading stored versions must not cancel an independent current-playlist load.
        self.snapshots.token = self.snapshots.token.wrapping_add(1);
        self.snapshots.due = false;
        if let Some(task) = self.snapshots.task.take() {
            task.abort();
        }
        let token = self.snapshots.token;
        self.snapshots.last = Some(tokio::time::Instant::now());
        let tx = self.internal.clone();
        self.snapshots.task = Some(self.tasks.spawn(async move {
            let result = port.snapshot_read(scope.0, scope.1.clone(), id).await;
            let _ = tx.send(Internal::Snapshot(Event::Read {
                token,
                scope,
                result,
            }));
        }));
    }
    pub(super) fn snapshots_changed(&mut self) {
        if matches!(self.page.route, Route::Playlist(_)) {
            let shown=self.page.sections.first().is_some_and(|s|matches!(s,Section::Header(h) if h.actions.contains(&HeaderAction::SnapshotHistory)));
            if shown != self.snapshot_scope().is_some() {
                self.render_page();
            }
            return;
        }
        if !local(&self.page.route) {
            return;
        }
        if self.snapshots.scope != self.snapshot_scope() {
            self.open_snapshots(&self.page.route.clone());
            return;
        }
        if self.snapshots.due || self.snapshots.scope.is_none() {
            return;
        }
        self.snapshots.due = true;
        let token = self.snapshots.token;
        let scope = self.snapshots.scope.clone().unwrap();
        let deadline = self
            .snapshots
            .last
            .unwrap_or_else(tokio::time::Instant::now)
            + Duration::from_secs(10);
        self.spawn(async move {
            tokio::time::sleep_until(deadline).await;
            Internal::Snapshot(Event::Due { token, scope })
        });
    }
    pub(super) fn snapshot_event(&mut self, event: Event) {
        match event {
            Event::Read {
                token,
                scope,
                result,
            } if token == self.snapshots.token
                && Some(&scope) == self.snapshot_scope().as_ref()
                && local(&self.page.route) =>
            {
                self.snapshots.task = None;
                match result {
                    Ok(snapshots) => {
                        self.snapshots.read_error = None;
                        self.snapshots.snapshots = snapshots;
                    }
                    Err(e) => self.snapshots.read_error = Some(e),
                }
                self.snapshot_page();
                self.render_page();
            }
            Event::Current {
                token,
                scope,
                result,
            } if token == self.snapshots.current_token
                && Some(&scope) == self.snapshot_scope().as_ref()
                && local(&self.page.route)
                && self.snapshots.compare_current =>
            {
                self.snapshots.current_task = None;
                match result {
                    Ok(c) => self.snapshots.current = Some(c),
                    Err(e) => self.snapshots.current_error = Some(e),
                }
                self.snapshot_page();
                self.render_page();
            }
            Event::Due { token, scope }
                if token == self.snapshots.token
                    && Some(&scope) == self.snapshot_scope().as_ref()
                    && local(&self.page.route) =>
            {
                self.snapshots.due = false;
                self.snapshot_read();
            }
            Event::Wrote {
                epoch,
                token,
                scope,
                route,
                result,
                deleted,
            } => {
                self.mutations = self.mutations.saturating_sub(1);
                self.ui.mutations_pending(self.epoch, self.mutations);
                if epoch == self.epoch && Some(&scope) == self.snapshot_scope().as_ref() {
                    if self.snapshots.write_scope.as_ref() == Some(&scope)
                        && self.snapshots.write_token == Some((epoch, token))
                    {
                        self.snapshots.writing = false;
                        self.snapshots.write_scope = None;
                        self.snapshots.write_token = None;
                    }
                    if token == self.seq && route == self.page.route {
                        match result {
                            Ok(message) => {
                                self.toast(message);
                                if deleted {
                                    self.open(
                                        Route::PlaylistHistory(playlist(&route).unwrap().into()),
                                        Open::Replace,
                                    );
                                } else if local(&route) {
                                    self.snapshot_read();
                                }
                            }
                            Err(e) => self.toast(e),
                        }
                    }
                }
                self.start_pending_account();
            }
            _ => {}
        }
    }
    fn snapshot_thumbnail(&self, snapshot: Option<&Snapshot>) -> Option<String> {
        let id = playlist(&self.page.route)?;
        let stored = self
            .memory
            .get(&Route::Playlist(id.into()))
            .and_then(|p| p.sections.first())
            .and_then(|s| match s {
                Section::Header(h) => h.thumbnail.as_ref(),
                _ => None,
            });
        let pinned = self
            .settings
            .pinned
            .iter()
            .find(|p| canonical_playlist_id(&p.id) == canonical_playlist_id(id))
            .and_then(|p| p.thumbnail.as_ref());
        let track = snapshot
            .and_then(|s| s.tracks.first())
            .and_then(|t| t.thumbnail.as_ref());
        [stored, pinned, track]
            .into_iter()
            .flatten()
            .find(|url| crate::images::sized_url(url, 1, 1).is_some())
            .cloned()
    }
    fn snapshot_page(&mut self) {
        self.snapshot_content();
        if let Some(error) = &self.snapshots.read_error {
            // A comparison render cannot resolve a failed read of stored versions.
            if let Freshness::Failed(current_error) = &self.page.freshness {
                self.page
                    .sections
                    .insert(1, Section::Warning(current_error.clone()));
            }
            self.page.freshness =
                Freshness::Failed(format!("Couldn't refresh playlist history: {error}"));
            if !matches!(self.page.sections.first(), Some(Section::Header(_))) {
                self.page.sections.insert(
                    0,
                    header(
                        self.page.title.clone(),
                        String::new(),
                        self.snapshot_thumbnail(None),
                        vec![],
                    ),
                );
            }
            if let Section::Header(h) = &mut self.page.sections[0] {
                h.actions.push(HeaderAction::SnapshotReadRetry);
            }
        }
    }
    fn snapshot_content(&mut self) {
        self.page.freshness = Freshness::Fresh;
        let snapshots = &self.snapshots.snapshots;
        if snapshots.is_empty() && self.snapshots.read_error.is_some() {
            self.page.sections.clear();
            return;
        }
        let title = snapshots
            .first()
            .map(|s| s.title.clone())
            .unwrap_or_else(|| self.page.title.clone());
        self.page.title = title.clone();
        if matches!(self.page.route, Route::PlaylistHistory(_)) {
            self.page.sections = vec![header(
                title,
                count(snapshots.len(), "snapshot", "snapshots"),
                self.snapshot_thumbnail(snapshots.first()),
                vec![HeaderAction::SnapshotSaveNow],
            )];
            if snapshots.is_empty() {
                self.page.sections.push(Section::Status("No snapshots yet. Save one now, or turn on listening history to capture them automatically.".into()));
            }
            self.page.sections.push(Section::Rows {
                list: false,
                rows: snapshots
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        let detail = snapshots
                            .get(i + 1)
                            .map(|b| summary(&b.ids(), &s.ids()))
                            .unwrap_or_else(|| "First snapshot".into());
                        Row {
                            kind: crate::vm::rows::RowKind::Playlist,
                            id: s.id.to_string(),
                            title: local_datetime(s.taken_at),
                            subtitle: format!(
                                "{} · {} · {detail}",
                                s.source.label(),
                                count(s.tracks.len(), "song", "songs")
                            ),
                            duration: String::new(),
                            thumbnail: None,
                            track: None,
                            set_video_id: None,
                            album_id: None,
                            artist_id: None,
                        }
                    })
                    .collect(),
            });
            return;
        }
        let Route::PlaylistSnapshot { snapshot_id, .. } = self.page.route else {
            return;
        };
        let Some(index) = snapshots.iter().position(|s| s.id == snapshot_id) else {
            self.page.sections = vec![Section::Status(
                "This snapshot is no longer available.".into(),
            )];
            return;
        };
        let selected = &snapshots[index];
        let mut choices: Vec<_> = snapshots.iter().filter(|s| s.id != snapshot_id).collect();
        if let Some(previous) = snapshots.get(index + 1) {
            choices.sort_by_key(|s| s.id != previous.id);
        }
        let base = self
            .snapshots
            .base
            .and_then(|id| choices.iter().find(|s| s.id == id).copied())
            .or_else(|| choices.first().copied());
        self.snapshots.base = base.map(|s| s.id);
        let mut labels: Vec<_> = choices
            .iter()
            .map(|s| {
                format!(
                    "{} · {} · #{}",
                    local_datetime(s.taken_at),
                    s.source.label(),
                    s.id
                )
            })
            .collect();
        let no_previous = choices.is_empty();
        if no_previous {
            labels.push("No earlier snapshot".into());
        }
        labels.push("Current playlist".into());
        let selected_base = if self.snapshots.compare_current {
            labels.len() - 1
        } else {
            base.and_then(|b| choices.iter().position(|s| s.id == b.id))
                .unwrap_or(0)
        };
        let old = if self.snapshots.compare_current {
            self.snapshots
                .current
                .as_ref()
                .map(|c| c.tracks.as_slice())
                .unwrap_or(&[])
        } else {
            base.map(|s| s.tracks.as_slice()).unwrap_or(&[])
        };
        let has_base = if self.snapshots.compare_current {
            self.snapshots.current.is_some()
        } else {
            base.is_some()
        };
        let d = if has_base {
            playlist_diff::diff(
                &old.iter().map(|t| t.video_id.clone()).collect::<Vec<_>>(),
                &selected.ids(),
            )
        } else {
            playlist_diff::Diff::default()
        };
        self.page.sections = vec![
            header(
                selected.title.clone(),
                format!(
                    "{} · {}",
                    local_datetime(selected.taken_at),
                    count(selected.tracks.len(), "song", "songs")
                ),
                self.snapshot_thumbnail(Some(selected)),
                vec![
                    HeaderAction::SnapshotPlay,
                    HeaderAction::SnapshotAdd,
                    HeaderAction::SnapshotExport,
                    if self.snapshots.confirm {
                        HeaderAction::SnapshotConfirmDelete
                    } else {
                        HeaderAction::SnapshotDelete
                    },
                ],
            ),
            Section::SnapshotCompare {
                labels,
                selected: selected_base,
            },
        ];
        if self.snapshots.confirm {
            if let Section::Header(h) = &mut self.page.sections[0] {
                h.actions.push(HeaderAction::SnapshotCancelDelete);
            }
            self.page.sections.push(Section::Warning(
                "Delete this snapshot? This cannot be undone.".into(),
            ));
        }
        if self.snapshots.compare_current {
            if let Some(error) = &self.snapshots.current_error {
                self.page.freshness = Freshness::Failed(error.clone());
                if let Section::Header(h) = &mut self.page.sections[0] {
                    h.actions.push(HeaderAction::SnapshotRetry);
                }
            } else {
                self.page.sections.push(Section::Warning(
                    if self.snapshots.current.as_ref().is_some_and(|c| c.partial) {
                        "Current playlist is partial; comparison covers only loaded tracks."
                    } else if self.snapshots.current.is_none() {
                        "Loading current playlist…"
                    } else {
                        "Compared with the current playlist."
                    }
                    .into(),
                ));
            }
        }
        self.page.sections.push(Section::Rows {
            list: true,
            rows: selected
                .tracks
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let mut row = Row::from_track(t);
                    if !self.snapshots.compare_current && base.is_none() {
                        row.subtitle = t.artist_line();
                    }
                    let marker = if d.added.contains(&i) {
                        if self.snapshots.compare_current {
                            if self.snapshots.current.as_ref().is_some_and(|c| c.partial) {
                                "Not in loaded current tracks"
                            } else {
                                "Removed since"
                            }
                        } else {
                            "Added"
                        }
                    } else if d.moved.iter().any(|p| p.1 == i) {
                        "Moved"
                    } else {
                        ""
                    };
                    if !marker.is_empty() {
                        row.subtitle = format!("{marker} · {}", row.subtitle);
                    }
                    row
                })
                .collect(),
        });
        if !d.removed.is_empty() {
            self.page.sections.push(Section::Title {
                text: "Removed".into(),
                more: None,
            });
            self.page.sections.push(Section::Rows {
                list: false,
                rows: d
                    .removed
                    .iter()
                    .map(|&i| Row::from_track(&old[i]))
                    .collect(),
            });
        }
    }
    pub(super) fn snapshot_activate(&mut self, row: usize, card: Option<usize>) -> bool {
        if !local(&self.page.route) {
            return false;
        }
        if !self.snapshot_active() {
            return true;
        }
        if let Route::PlaylistHistory(id) = self.page.route.clone() {
            if let Some((r, _)) = self.row_at(row, card)
                && let Ok(snapshot_id) = r.id.parse()
            {
                self.open(
                    Route::PlaylistSnapshot {
                        playlist_id: id,
                        snapshot_id,
                    },
                    Open::Push,
                );
            }
            return true;
        }
        false
    }
    pub(super) fn snapshot_compare(&mut self, index: usize) {
        if !self.snapshot_active() {
            return;
        }
        let Route::PlaylistSnapshot {
            ref playlist_id,
            snapshot_id,
        } = self.page.route
        else {
            return;
        };
        let id = playlist_id.clone();
        let snapshots = &self.snapshots.snapshots;
        let Some(at) = snapshots.iter().position(|s| s.id == snapshot_id) else {
            return;
        };
        let mut choices: Vec<_> = snapshots
            .iter()
            .filter(|s| s.id != snapshot_id)
            .map(|s| s.id)
            .collect();
        if let Some(prev) = snapshots.get(at + 1) {
            choices.sort_by_key(|id| *id != prev.id);
        }
        let no_previous = choices.is_empty();
        let current_index = choices.len().max(1);
        if index > current_index {
            return;
        }
        // Base changes cancel only comparison work, preserving reads and their original deadline.
        self.snapshot_cancel_current();
        self.snapshots.compare_current = index == current_index;
        self.snapshots.current = None;
        self.snapshots.current_error = None;
        if let Some(&base) = choices.get(index) {
            self.snapshots.base = Some(base);
        } else if !no_previous || index == current_index {
            let Some(scope) = self.snapshot_scope() else {
                return;
            };
            let token = self.snapshots.current_token;
            let browse = self.browse.clone();
            let tx = self.internal.clone();
            self.snapshots.current_task = Some(self.tasks.spawn(async move {
                let result = service::load(browse.as_ref(), &id).await.map_err(|_| {
                    "Couldn't load the current playlist. Please try again.".to_string()
                });
                let _ = tx.send(Internal::Snapshot(Event::Current {
                    token,
                    scope,
                    result,
                }));
            }));
        }
        self.snapshot_page();
        self.render_page();
    }
    pub(super) fn snapshot_header(&mut self, action: HeaderAction) -> bool {
        if action == HeaderAction::SnapshotRetry {
            self.snapshot_retry_current();
            return true;
        }
        if action == HeaderAction::SnapshotReadRetry {
            if local(&self.page.route)
                && self.snapshot_active()
                && self.snapshots.read_error.is_some()
            {
                self.snapshot_read();
            }
            return true;
        }
        if !matches!(
            action,
            HeaderAction::SnapshotHistory
                | HeaderAction::SnapshotSave
                | HeaderAction::SnapshotSaveNow
                | HeaderAction::SnapshotPlay
                | HeaderAction::SnapshotAdd
                | HeaderAction::SnapshotExport
                | HeaderAction::SnapshotDelete
                | HeaderAction::SnapshotConfirmDelete
                | HeaderAction::SnapshotCancelDelete
        ) {
            return false;
        }
        let Some(scope) = self.snapshot_scope() else {
            return true;
        };
        if self.snapshots.writing {
            return true;
        }
        let Some(id) = playlist(&self.page.route).map(str::to_string) else {
            return true;
        };
        if action == HeaderAction::SnapshotHistory {
            self.open(Route::PlaylistHistory(id), Open::Push);
            return true;
        }
        let selected = match self.page.route {
            Route::PlaylistSnapshot { snapshot_id, .. } => self
                .snapshots
                .snapshots
                .iter()
                .find(|s| s.id == snapshot_id)
                .cloned(),
            _ => None,
        };
        match action {
            HeaderAction::SnapshotPlay | HeaderAction::SnapshotAdd => {
                if let Some(s) = selected {
                    self.queue_tracks(
                        s.tracks,
                        if action == HeaderAction::SnapshotPlay {
                            How::Now
                        } else {
                            How::Add
                        },
                    );
                }
                return true;
            }
            HeaderAction::SnapshotDelete | HeaderAction::SnapshotCancelDelete => {
                self.snapshots.confirm = action == HeaderAction::SnapshotDelete;
                self.snapshot_page();
                self.render_page();
                return true;
            }
            _ => {}
        }
        let request = match action {
            HeaderAction::SnapshotExport => selected.map(Write::Export),
            HeaderAction::SnapshotConfirmDelete if self.snapshots.confirm => {
                selected.map(|s| Write::Delete(s.id))
            }
            HeaderAction::SnapshotSave | HeaderAction::SnapshotSaveNow => None,
            _ => return true,
        };
        if request.is_none()
            && !matches!(
                action,
                HeaderAction::SnapshotSave | HeaderAction::SnapshotSaveNow
            )
        {
            return true;
        }
        let Some(port) = self.history.clone() else {
            return true;
        };
        let capture_epoch = port.snapshot_epoch();
        self.snapshots.writing = true;
        self.snapshots.write_scope = Some(scope.clone());
        self.snapshots.write_token = Some((self.epoch, self.seq));
        self.mutations += 1;
        self.ui.mutations_pending(self.epoch, self.mutations);
        let epoch = self.epoch;
        let token = self.seq;
        let route = self.page.route.clone();
        let browse = self.browse.clone();
        let deleted = matches!(request, Some(Write::Delete(_)));
        self.spawn(async move {
            let request = match request {
                Some(r) => Ok(r),
                None => match service::load(browse.as_ref(), &id).await {
                    Ok(p) if !p.partial => Ok(Write::Save {
                        playlist: id,
                        title: p.title,
                        tracks: p.tracks,
                        epoch: capture_epoch,
                    }),
                    _ => Err(service::PARTIAL.to_string()),
                },
            };
            let result = match request {
                Ok(r) => port.snapshot_write(scope.0, scope.1.clone(), r).await,
                Err(e) => Err(e),
            };
            Internal::Snapshot(Event::Wrote {
                epoch,
                token,
                scope,
                route,
                result,
                deleted,
            })
        });
        true
    }
}
