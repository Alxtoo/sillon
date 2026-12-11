//! Background library indexing. Only this adapter touches the bridge; no page-cache handle exists.
use crate::listening_history::{ListeningHistory, local_date};
use std::{collections::HashSet, sync::Arc, time::Duration};
use tokio::{sync::watch, time::Instant};
use ytm_core::{
    bridge::{BridgeError, BridgeHandle, ErrorKind},
    browse::{Item, LibrarySection, MorePage},
    history::library::{self, Kind, Metadata, Reason, Source, State, Summary},
};

#[derive(Clone, Default)]
pub(crate) struct Control {
    pub enabled: bool,
    pub suspended: bool,
    pub epoch: u64,
    pub manual: u64,
    pub stopped: bool,
}
#[derive(Clone, Debug)]
pub struct Status {
    pub session: Option<u64>,
    pub account: Option<String>,
    pub text: String,
    pub refreshing: bool,
}
impl Default for Status {
    fn default() -> Self {
        Self {
            session: None,
            account: None,
            text: "Library index: not built yet".into(),
            refreshing: false,
        }
    }
}
fn summary_text(s: &Summary) -> String {
    if s.coverage.sources_total == 0 && s.last_refresh.is_none() {
        return Status::default().text;
    }
    let mut text = format!(
        "Library index: {} songs from {} sources",
        s.tracks, s.coverage.sources_total
    );
    if let Some(at) = s.last_refresh {
        text.push_str(&format!(" · updated {}", local_date(at, false)));
    }
    let incomplete = s.coverage.partial + s.coverage.failed + s.coverage.pending;
    if incomplete > 0 {
        text.push_str(&format!(" · {incomplete} incomplete"));
    }
    if !s.coverage.source_list_complete {
        text.push_str(" · source list incomplete");
    }
    text
}
fn stale(last: Option<i64>, now: i64) -> bool {
    last.is_none_or(|last| now.saturating_sub(last) >= 86_400)
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum Request {
    Playlists,
    Songs,
    Playlist(String),
    More(String),
}
struct Page {
    tracks: Vec<Metadata>,
    playlists: Vec<Source>,
    cursor: Option<String>,
    invalid: bool,
}
trait Pages: Send + Sync + 'static {
    fn page(
        &self,
        request: Request,
    ) -> impl std::future::Future<Output = Result<Page, BridgeError>> + Send;
}
impl Pages for BridgeHandle {
    async fn page(&self, request: Request) -> Result<Page, BridgeError> {
        let page = match request {
            Request::Playlists | Request::Songs => {
                let section = if request == Request::Playlists {
                    LibrarySection::Playlists
                } else {
                    LibrarySection::Songs
                };
                let p: ytm_core::browse::ItemList = self
                    .index_call("library", serde_json::json!({"section": section.as_str()}))
                    .await?;
                MorePage {
                    items: p.items,
                    cursor: p.cursor,
                    ..Default::default()
                }
            }
            Request::Playlist(id) => {
                let p: ytm_core::browse::PlaylistPage = self
                    .index_call("playlist", serde_json::json!({"id": id}))
                    .await?;
                MorePage {
                    entries: p.entries,
                    cursor: p.cursor,
                    ..Default::default()
                }
            }
            Request::More(cursor) => {
                self.index_call("more", serde_json::json!({"cursor": cursor}))
                    .await?
            }
        };
        Ok(normalize(page))
    }
}
fn normalize(page: MorePage) -> Page {
    let mut out = Page {
        tracks: vec![],
        playlists: vec![],
        cursor: page.cursor,
        invalid: false,
    };
    let items = page
        .items
        .into_iter()
        .chain(page.shelves.into_iter().flat_map(|s| s.items));
    for item in items {
        match item {
            Item::Song(t) | Item::Video(t) => match Metadata::from_track(&t) {
                Some(t) => out.tracks.push(t),
                None => out.invalid = true,
            },
            Item::Playlist(p) => {
                if let Some(id) = library::playlist_id(&p.id) {
                    // PL denotes user-created playlists, including ones saved from other users.
                    // LM is covered separately; RD/OLAK/other generated mixes are not library sources.
                    if id.starts_with("PL") {
                        out.playlists.push(Source {
                            id,
                            kind: Kind::Playlist,
                            title: p.title.chars().take(512).collect(),
                        });
                    }
                } else {
                    out.invalid = true;
                }
            }
            _ => {}
        }
    }
    for entry in page.entries {
        match Metadata::from_track(&entry.track) {
            Some(t) => out.tracks.push(t),
            None => out.invalid = true,
        }
    }
    out
}
#[derive(Clone, Copy)]
struct Caps {
    playlists: usize,
    source_tracks: usize,
    account_tracks: usize,
    requests: usize,
}
impl Default for Caps {
    fn default() -> Self {
        Self {
            playlists: 200,
            source_tracks: 5000,
            account_tracks: 25000,
            requests: 600,
        }
    }
}
struct Fetch<'a, P> {
    pages: &'a P,
    caps: Caps,
    requests: usize,
    last: &'a mut Option<Instant>,
    control: watch::Receiver<Control>,
    epoch: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failure {
    Capped,
    Failed,
    Down,
    Timeout,
}
impl<P: Pages> Fetch<'_, P> {
    async fn get(&mut self, request: Request) -> Result<Page, Failure> {
        for attempt in 0..3 {
            if self.requests >= self.caps.requests {
                return Err(Failure::Capped);
            }
            let mut deadline = self
                .last
                .map_or_else(Instant::now, |last| last + Duration::from_millis(500))
                .max(Instant::now());
            if attempt > 0 {
                deadline += Duration::from_secs(if attempt == 1 { 2 } else { 8 });
            }
            tokio::select! { biased;
                _ = cancelled(&mut self.control, self.epoch) => return Err(Failure::Down),
                _ = tokio::time::sleep_until(deadline) => {},
            }
            *self.last = Some(Instant::now());
            self.requests += 1;
            // The adapter drains cancellation before releasing the process-wide index gate.
            let result = self.pages.page(request.clone()).await;
            if self.control.borrow().epoch != self.epoch {
                return Err(Failure::Down);
            }
            match result {
                Ok(page) => return Ok(page),
                Err(e) if matches!(e.kind(), ErrorKind::BridgeDown | ErrorKind::AuthExpired) => {
                    return Err(Failure::Down);
                }
                Err(e) if e.kind() == ErrorKind::Timeout => return Err(Failure::Timeout),
                Err(BridgeError::Remote {
                    retryable: true, ..
                }) if attempt < 2 => {}
                Err(_) => return Err(Failure::Failed),
            }
        }
        unreachable!()
    }
}
struct Batch {
    tracks: Vec<Metadata>,
    state: State,
    reason: Option<Reason>,
    stop: bool,
}
impl<P: Pages> Fetch<'_, P> {
    async fn tracks(&mut self, source: &Source, known: &HashSet<String>) -> Batch {
        let mut request = if source.kind == Kind::LibrarySongs {
            Request::Songs
        } else {
            Request::Playlist(source.id.clone())
        };
        let mut batch = Batch {
            tracks: vec![],
            state: State::Complete,
            reason: None,
            stop: false,
        };
        let mut ids = known.clone();
        loop {
            match self.get(request).await {
                Err(failure) => {
                    (batch.state, batch.reason, batch.stop) = match failure {
                        Failure::Capped => (State::Partial, Some(Reason::Capped), false),
                        Failure::Failed => (State::Failed, Some(Reason::Error), false),
                        Failure::Down => (State::Pending, Some(Reason::Cancelled), true),
                        Failure::Timeout => (State::Pending, Some(Reason::Error), true),
                    };
                    break;
                }
                Ok(page) => {
                    if page.invalid {
                        batch.state = State::Partial;
                        batch.reason = Some(Reason::Error);
                    }
                    for track in page.tracks {
                        if batch.tracks.len() == self.caps.source_tracks
                            || (!ids.contains(&track.video_id)
                                && ids.len() == self.caps.account_tracks)
                        {
                            batch.state = State::Partial;
                            batch.reason = Some(Reason::Capped);
                            return batch;
                        }
                        ids.insert(track.video_id.clone());
                        batch.tracks.push(track);
                    }
                    let Some(cursor) = page.cursor else {
                        break;
                    };
                    if batch.tracks.len() == self.caps.source_tracks {
                        batch.state = State::Partial;
                        batch.reason = Some(Reason::Capped);
                        break;
                    }
                    request = Request::More(cursor);
                }
            }
        }
        batch
    }
}
struct RefreshScope<'a> {
    epoch: u64,
    account: &'a str,
    generation: i64,
    session: u64,
}
async fn refresh<P: Pages>(
    history: &ListeningHistory,
    pages: &P,
    scope: RefreshScope<'_>,
    caps: Caps,
    last: &mut Option<Instant>,
) -> Option<()> {
    let RefreshScope {
        epoch,
        account,
        generation,
        session,
    } = scope;
    let mut fetch = Fetch {
        pages,
        caps,
        requests: 0,
        last,
        control: history.index_control.subscribe(),
        epoch,
    };
    let mut sources = vec![Source::liked(), Source::songs()];
    let key = account.to_owned();
    let initial = sources.clone();
    history
        .index_db(Some(epoch), move |db| {
            db.library_register(&key, generation, &initial)
        })
        .await?;
    let mut list_complete = true;
    let mut list_reason = None;
    let mut request = Request::Playlists;
    let mut stop = false;
    let mut stop_reason = Reason::Cancelled;
    let mut seen = HashSet::new();
    loop {
        match fetch.get(request).await {
            Ok(page) => {
                if page.invalid {
                    list_complete = false;
                    list_reason = Some(Reason::Error);
                }
                for source in page.playlists {
                    if !seen.insert(source.id.clone()) {
                        continue;
                    }
                    if sources.len() == caps.playlists + 2 {
                        list_complete = false;
                        list_reason = Some(Reason::Capped);
                        break;
                    }
                    sources.push(source);
                }
                if list_reason == Some(Reason::Capped) {
                    break;
                }
                let Some(cursor) = page.cursor else {
                    break;
                };
                if sources.len() == caps.playlists + 2 {
                    list_complete = false;
                    list_reason = Some(Reason::Capped);
                    break;
                }
                request = Request::More(cursor);
            }
            Err(f) => {
                list_complete = false;
                list_reason = Some(if f == Failure::Capped {
                    Reason::Capped
                } else {
                    Reason::Error
                });
                stop = matches!(f, Failure::Down | Failure::Timeout);
                if f == Failure::Timeout {
                    stop_reason = Reason::Error;
                }
                break;
            }
        }
    }
    let key = account.to_owned();
    let registered = sources.clone();
    history
        .index_db(Some(epoch), move |db| {
            db.library_register(&key, generation, &registered)
        })
        .await?;
    let key = account.to_owned();
    let mut known = history
        .index_db(Some(epoch), move |db| db.library_video_ids(&key))
        .await?;
    for (i, source) in sources.iter().enumerate() {
        if stop {
            break;
        }
        history.index_status.send_replace(Status {
            session: Some(session),
            account: Some(account.to_owned()),
            text: format!(
                "Library index: refreshing… ({} of {} sources)",
                i + 1,
                sources.len()
            ),
            refreshing: true,
        });
        let batch = fetch.tracks(source, &known).await;
        stop = batch.stop;
        if stop {
            stop_reason = batch.reason.unwrap_or(Reason::Cancelled);
        }
        let key = account.to_owned();
        let source = source.clone();
        let added: Vec<_> = batch.tracks.iter().map(|t| t.video_id.clone()).collect();
        if batch.state == State::Pending && batch.reason == Some(Reason::Cancelled) {
            break;
        }
        // Preparation/JSON serialization runs on the refresh task, never on the history writer.
        if batch.state == State::Complete {
            let rows = batch
                .tracks
                .iter()
                .map(library::Prepared::new)
                .collect::<Result<Vec<_>, _>>()
                .ok()?;
            for (i, chunk) in rows.chunks(library::CHUNK_ROWS).enumerate() {
                let rows = chunk.to_vec();
                let key = key.clone();
                let source = source.clone();
                history
                    .index_db(Some(epoch), move |db| {
                        db.library_stage(&key, generation, &source, i * library::CHUNK_ROWS, &rows)
                    })
                    .await?;
            }
        }
        let snapshot = (batch.state == State::Complete && source.kind == Kind::Playlist)
            .then(|| {
                ytm_core::history::snapshots::Prepared::new(
                    &source.id,
                    &source.title,
                    ytm_core::history::snapshots::Source::Auto,
                    ytm_core::now_unix(),
                    &batch.tracks.iter().map(Metadata::track).collect::<Vec<_>>(),
                )
                .ok()
            })
            .flatten();
        let state = history
            .index_db(Some(epoch), move |db| {
                db.library_promote(&key, generation, &source, batch.state, batch.reason)
            })
            .await?;
        if state == State::Complete {
            known.extend(added);
            if let Some(snapshot) = snapshot {
                let _ = history
                    .snapshot_capture(Some(session), account.to_owned(), snapshot, Some(epoch))
                    .await;
            }
        }
        cleanup(history, account).await;
    }
    let key = account.to_owned();
    history
        .index_db(Some(epoch), move |db| {
            db.library_finish(
                &key,
                generation,
                list_complete && !stop,
                if stop { Some(stop_reason) } else { list_reason },
                ytm_core::now_unix(),
            )
        })
        .await?;
    cleanup(history, account).await;
    Some(())
}

async fn cleanup(history: &ListeningHistory, account: &str) {
    loop {
        let key = account.to_owned();
        if history
            .index_db(None, move |db| db.library_cleanup(&key))
            .await
            .unwrap_or(0)
            == 0
        {
            break;
        }
    }
}

pub fn start(
    history: Arc<ListeningHistory>,
    bridge: BridgeHandle,
    enabled: bool,
) -> tokio::task::JoinHandle<()> {
    history.configure_index(enabled);
    tokio::spawn(run(history, bridge, Caps::default()))
}
async fn cancelled(control: &mut watch::Receiver<Control>, epoch: u64) {
    loop {
        if control.borrow_and_update().epoch != epoch || control.borrow().stopped {
            return;
        }
        if control.changed().await.is_err() {
            return;
        }
    }
}
async fn run<P: Pages>(history: Arc<ListeningHistory>, pages: P, caps: Caps) {
    let startup = Instant::now() + Duration::from_secs(30);
    let mut control = history.index_control.subscribe();
    let mut scopes = history.status();
    let mut attempted = HashSet::new();
    let mut last_request = None;
    let mut manual = control.borrow().manual;
    loop {
        let c = control.borrow_and_update().clone();
        let scope = scopes.borrow_and_update().clone();
        if c.stopped {
            break;
        }
        let key = scope.account.clone().filter(|a| library::valid_account(a));
        let mut summary = Summary::default();
        if let Some(key) = key.clone()
            && let Some(s) = history
                .index_db(Some(c.epoch), move |db| db.library_summary(&key))
                .await
        {
            summary = s;
        }
        // Scope/control may have changed while the writer serviced the read.
        if control.has_changed().unwrap_or(true) || scopes.has_changed().unwrap_or(true) {
            continue;
        }
        let text = if scope
            .account
            .as_ref()
            .is_some_and(|a| a.starts_with("pending:"))
        {
            "Library index: waiting to identify your account…".into()
        } else if !scope.available {
            "Library index: unavailable for this run".into()
        } else {
            summary_text(&summary)
        };
        history.index_status.send_replace(Status {
            session: scope.session,
            account: scope.account.clone(),
            text,
            refreshing: false,
        });
        let eligible = c.enabled
            && !c.suspended
            && scope.available
            && scope.session.is_some()
            && key.is_some();
        let requested = c.manual != manual;
        manual = c.manual;
        let auto = eligible && Instant::now() >= startup && !attempted.contains(&scope.session);
        if auto {
            attempted.insert(scope.session);
        }
        if eligible
            && (requested
                || (auto && stale(summary.coverage.last_complete_refresh, ytm_core::now_unix())))
        {
            let account = key.unwrap();
            // Resume authorised cleanup before a new generation or returning playlist.
            cleanup(&history, &account).await;
            let begin_key = account.clone();
            if let Some(generation) = history
                .index_db(Some(c.epoch), move |db| db.library_begin(&begin_key))
                .await
            {
                history.index_status.send_replace(Status {
                    session: scope.session,
                    account: Some(account.clone()),
                    text: "Library index: refreshing… (0 of 2 sources)".into(),
                    refreshing: true,
                });
                let finished = refresh(
                    &history,
                    &pages,
                    RefreshScope {
                        epoch: c.epoch,
                        account: &account,
                        generation,
                        session: scope.session.unwrap(),
                    },
                    caps,
                    &mut last_request,
                )
                .await
                .is_some();
                if !finished {
                    let key = account.clone();
                    history
                        .index_db(None, move |db| {
                            db.library_finish(
                                &key,
                                generation,
                                false,
                                Some(Reason::Cancelled),
                                ytm_core::now_unix(),
                            )
                        })
                        .await;
                }
                cleanup(&history, &account).await;
                tracing::info!(target:"ytm_app::library_index",outcome=if finished { "finished" } else { "cancelled" },"library index refresh");
            }
            manual = control.borrow().manual; // Clicks during a refresh never queue another run.
            continue;
        }
        tokio::select! {
            r=control.changed() => { if r.is_err() { break; } },
            r=scopes.changed() => { if r.is_err() { break; } },
            _=tokio::time::sleep_until(startup), if eligible && Instant::now()<startup => {},
        }
    }
}

pub fn cli_summary(path: &std::path::Path) -> anyhow::Result<String> {
    use std::fmt::Write;
    if !path.try_exists()? {
        return Ok("No local library index database.".into());
    }
    let db = ytm_core::history::HistoryDb::open_read_only(path)?;
    let mut out = String::new();
    for (account, s) in db.library_summaries()? {
        let scope = if library::valid_account(&account) {
            &account[..8]
        } else {
            "unknown"
        };
        writeln!(
            out,
            "Scope {scope}: {} tracks; complete={}; last refresh={}",
            s.tracks,
            s.coverage.complete,
            s.last_refresh
                .map(|t| local_date(t, false))
                .unwrap_or_else(|| "never".into())
        )?;
        for ((kind, status), n) in s.sources {
            writeln!(out, "  {kind} {status}: {n}")?;
        }
    }
    if out.is_empty() {
        out = "No indexed scopes.".into();
    }
    Ok(out)
}
#[cfg(test)]
mod tests;
