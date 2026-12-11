//! Single-owner database worker. Facts are bounded and non-blocking; controls await capacity.
use crate::export_directory::{Destination, ExportDirectory as ValidatedDirectory};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};
use ytm_core::{
    db::DbError,
    history::{HistoryDb, HistoryError},
};
use ytm_player::play_log::{PlayFact, PlayLog};

pub const TOO_NEW: &str = "History was saved by a newer version; recording is paused.";
pub const WAITING: &str = "Waiting to identify your account…";
const COUNTING: &str = "Counting plays…";
const UNAVAILABLE: &str = "Listening history is unavailable for this run.";
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub session: Option<u64>,
    pub account: Option<String>,
    pub text: String,
    pub available: bool,
}
impl Default for Status {
    fn default() -> Self {
        Self {
            session: None,
            account: None,
            text: "Opening listening history…".into(),
            available: false,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Export,
    Delete,
}

type IndexOperation = Box<dyn FnOnce(&mut HistoryDb) + Send>;
type ExportDirectory = Arc<dyn Fn() -> std::io::Result<Destination> + Send + Sync>;

enum Message {
    Index(IndexOperation),
    Fact(PlayFact),
    Scope(Option<u64>, oneshot::Sender<()>),
    Resolve(u64, String, oneshot::Sender<()>),
    Action(Option<u64>, String, Action),
    Stop(oneshot::Sender<()>),
}
pub struct ListeningHistory {
    pub(crate) export_directory: ExportDirectory,
    tx: mpsc::Sender<Message>,
    pub(crate) path: PathBuf,
    pub(crate) smart_reads: Arc<tokio::sync::Semaphore>,
    pub(crate) snapshot_writes: tokio::sync::Mutex<()>,
    #[cfg(test)]
    pub(crate) snapshot_capture_pause:
        std::sync::Mutex<Option<crate::playlist_snapshots::CapturePause>>,
    changes: watch::Receiver<u64>,
    status: watch::Receiver<Status>,
    dropped: AtomicU64,
    pub(crate) index_control: watch::Sender<crate::library_index::Control>,
    pub(crate) index_epoch: Arc<AtomicU64>,
    pub(crate) index_status: watch::Sender<crate::library_index::Status>,
}
impl ListeningHistory {
    pub fn start(path: PathBuf) -> Arc<Self> {
        Self::start_with_export_directory(path, None)
    }
    pub fn start_with_export_directory(
        path: PathBuf,
        directory: Option<ValidatedDirectory>,
    ) -> Arc<Self> {
        Self::start_with_destination(
            path,
            256,
            move || resolve_export_directory(directory.as_ref(), downloads),
            #[cfg(test)]
            None,
        )
    }
    #[cfg(test)]
    fn start_with(
        path: PathBuf,
        capacity: usize,
        downloads: impl Fn() -> std::io::Result<PathBuf> + Send + Sync + 'static,
        #[cfg(test)] count_hook: Option<tests::CountHook>,
    ) -> Arc<Self> {
        Self::start_with_destination(
            path,
            capacity,
            move || downloads().map(Destination::Default),
            #[cfg(test)]
            count_hook,
        )
    }
    fn start_with_destination(
        path: PathBuf,
        capacity: usize,
        downloads: impl Fn() -> std::io::Result<Destination> + Send + Sync + 'static,
        #[cfg(test)] count_hook: Option<tests::CountHook>,
    ) -> Arc<Self> {
        let export_directory: ExportDirectory = Arc::new(downloads);
        let downloads = export_directory.clone();
        let (tx, rx) = mpsc::channel(capacity);
        let read_path = path.clone();
        let (change_tx, changes) = watch::channel(0);
        let (status_tx, status) = watch::channel(Status::default());
        let failed_status = status_tx.clone();
        if std::thread::Builder::new()
            .name("listening-history".into())
            .spawn(move || {
                worker(
                    path,
                    rx,
                    status_tx,
                    change_tx,
                    downloads,
                    #[cfg(test)]
                    count_hook,
                )
            })
            .is_err()
        {
            tracing::warn!("listening history worker could not start");
            failed_status.send_replace(Status {
                text: UNAVAILABLE.into(),
                ..Status::default()
            });
        }
        Arc::new(Self {
            export_directory,
            tx,
            path: read_path,
            smart_reads: Arc::new(tokio::sync::Semaphore::new(1)),
            snapshot_writes: tokio::sync::Mutex::new(()),
            #[cfg(test)]
            snapshot_capture_pause: std::sync::Mutex::new(None),
            changes,
            status,
            dropped: AtomicU64::new(0),
            index_control: watch::channel(crate::library_index::Control::default()).0,
            index_epoch: Arc::new(AtomicU64::new(0)),
            index_status: watch::channel(crate::library_index::Status::default()).0,
        })
    }
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changes.clone()
    }
    pub fn status(&self) -> watch::Receiver<Status> {
        self.status.clone()
    }
    fn index_change(&self, change: impl FnOnce(&mut crate::library_index::Control)) {
        self.index_control.send_modify(|c| {
            c.epoch = self.index_epoch.fetch_add(1, Ordering::SeqCst) + 1;
            change(c);
        });
    }
    pub fn cancel_index(&self) {
        self.index_change(|_| {});
    }
    pub fn suspend_index(&self, suspended: bool) {
        self.index_change(|c| c.suspended = suspended);
    }
    pub fn configure_index(&self, enabled: bool) {
        if self.index_control.borrow().enabled != enabled {
            self.index_change(|c| c.enabled = enabled);
        }
    }
    pub fn refresh_index(&self) {
        if self.index_control.borrow().enabled && !self.index_status.borrow().refreshing {
            self.index_control
                .send_modify(|c| c.manual = c.manual.wrapping_add(1));
        }
    }
    pub fn stop_index(&self) {
        self.index_change(|c| c.stopped = true);
    }
    pub fn library_status(&self) -> watch::Receiver<crate::library_index::Status> {
        self.index_status.subscribe()
    }
    pub(crate) async fn index_db<T: Send + 'static>(
        &self,
        epoch: Option<u64>,
        op: impl FnOnce(&mut HistoryDb) -> Result<T, HistoryError> + Send + 'static,
    ) -> Option<T> {
        let (tx, rx) = oneshot::channel();
        let current = self.index_epoch.clone();
        self.tx
            .send(Message::Index(Box::new(move |db| {
                let result = if epoch.is_none_or(|e| e == current.load(Ordering::SeqCst)) {
                    match op(db) {
                        Ok(value) => Some(value),
                        Err(_) => { tracing::warn!(target: "ytm_app::library_index", outcome="store_error", "library index operation"); None }
                    }
                } else {
                    None
                };
                let _ = tx.send(result);
            })))
            .await
            .ok()?;
        rx.await.ok().flatten()
    }
    #[cfg(test)]
    pub(crate) fn queued_controls(&self) -> usize {
        self.tx.max_capacity() - self.tx.capacity()
    }
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
    pub async fn scope(&self, session: Option<u64>) {
        self.suspend_index(true);
        let (ack, done) = oneshot::channel();
        if self.tx.send(Message::Scope(session, ack)).await.is_ok() {
            let _ = done.await;
        }
        self.suspend_index(false);
    }
    pub async fn resolve(&self, session: u64, account: String) {
        let (ack, done) = oneshot::channel();
        if self
            .tx
            .send(Message::Resolve(session, account, ack))
            .await
            .is_ok()
        {
            let _ = done.await;
        }
    }
    pub async fn action(&self, session: Option<u64>, account: String, action: Action) {
        if action == Action::Delete {
            self.suspend_index(true);
        }
        let _ = self
            .tx
            .send(Message::Action(session, account.clone(), action))
            .await;
        if action == Action::Delete {
            self.snapshot_cleanup(&account).await;
            self.suspend_index(false);
        }
    }
    /// The UI/player never joins a potentially blocked disk thread.
    pub async fn finish(&self) -> bool {
        self.stop_index();
        let flushed = tokio::time::timeout(Duration::from_secs(2), async {
            let (ack, done) = oneshot::channel();
            self.tx.send(Message::Stop(ack)).await.ok()?;
            done.await.ok()
        })
        .await
        .is_ok_and(|r| r.is_some());
        if !flushed {
            tracing::warn!("listening history flush deadline reached");
        }
        flushed
    }
}
impl PlayLog for ListeningHistory {
    fn emit(&self, fact: PlayFact) {
        if self.tx.try_send(Message::Fact(fact)).is_err()
            && self.dropped.fetch_add(1, Ordering::Relaxed) == 0
        {
            tracing::warn!("listening history events dropped; writer is full or unavailable");
        }
    }
}
pub fn account_key(raw_id: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"ytm-revamped/history-account/v2\0");
    hash.update(raw_id.as_bytes());
    format!("{:x}", hash.finalize())
}
struct Counting {
    session: Option<u64>,
    plays: usize,
    first: Option<i64>,
    after: Option<(i64, i64)>,
    complete: bool,
}
impl Counting {
    fn new(session: Option<u64>) -> Self {
        Self {
            session,
            plays: 0,
            first: None,
            after: None,
            complete: false,
        }
    }
    fn step(&mut self, db: &HistoryDb) -> Result<(), HistoryError> {
        let rows = db.count_since_batch(self.session, self.after)?;
        self.complete = rows.is_empty();
        self.plays += rows.len();
        self.first = self.first.or_else(|| rows.first().map(|r| r.0));
        self.after = rows.last().copied().or(self.after);
        Ok(())
    }
    fn text(&self) -> String {
        match self.first {
            Some(first) => format!(
                "{} {} since {}",
                self.plays,
                if self.plays == 1 { "play" } else { "plays" },
                local_date(first, false)
            ),
            None => "No plays recorded yet".into(),
        }
    }
}
fn worker(
    path: PathBuf,
    mut rx: mpsc::Receiver<Message>,
    status: watch::Sender<Status>,
    changes: watch::Sender<u64>,
    downloads: ExportDirectory,
    #[cfg(test)] mut count_hook: Option<tests::CountHook>,
) {
    let (mut db, unavailable) = match HistoryDb::open(&path) {
        Ok(db) => (Some(db), ""),
        Err(HistoryError::Db(DbError::TooNew { .. })) => {
            tracing::warn!("listening history has a newer schema; recording paused");
            (None, TOO_NEW)
        }
        Err(_) => {
            tracing::warn!("listening history could not be opened");
            (None, UNAVAILABLE)
        }
    };
    let mut session = None;
    let mut active: Option<(u64, i64)> = None;
    let mut scoped = false;
    let mut counting: Option<Counting> = None;
    let publish = |session, account: Option<String>, text: String| {
        status.send_replace(Status {
            session,
            account,
            text,
            available: unavailable.is_empty(),
        });
    };
    publish(
        session,
        db.as_ref().and_then(|db| db.account(session).ok()),
        if db.is_some() { COUNTING } else { unavailable }.into(),
    );
    loop {
        // Drain queued controls/facts before counting or publishing a completed count.
        let message = match rx.try_recv() {
            Ok(message) => message,
            Err(mpsc::error::TryRecvError::Disconnected) => break,
            Err(mpsc::error::TryRecvError::Empty) => {
                if let Some(count) = &mut counting {
                    if count.complete {
                        #[cfg(test)]
                        if let Some(hook) = &mut count_hook {
                            hook(tests::CountEvent::Published, count.session);
                        }
                        let account = status.borrow().account.clone();
                        publish(count.session, account, count.text());
                        counting = None;
                    } else if let Some(db) = &db {
                        #[cfg(test)]
                        if let Some(hook) = &mut count_hook {
                            hook(tests::CountEvent::Before, count.session);
                        }
                        let result = count.step(db);
                        #[cfg(test)]
                        if let Some(hook) = &mut count_hook {
                            hook(tests::CountEvent::After, count.session);
                        }
                        if result.is_err() {
                            let account = status.borrow().account.clone();
                            publish(session, account, UNAVAILABLE.into());
                            counting = None;
                        }
                    }
                    continue;
                }
                let Some(message) = rx.blocking_recv() else {
                    break;
                };
                message
            }
        };
        let before = db.as_ref().map(HistoryDb::change_count);
        let mut custom = None;
        let mut ack = None;
        let mut stop = false;
        let mut refresh = true;
        let result = (|| -> anyhow::Result<()> {
            match message {
                Message::Index(op) => {
                    refresh = false;
                    if let Some(db) = &mut db {
                        op(db);
                    }
                }
                Message::Stop(done) => {
                    rx.close();
                    stop = true;
                    refresh = false;
                    ack = Some(done);
                }
                Message::Scope(scope, done) => {
                    session = scope;
                    scoped = true;
                    ack = Some(done);
                }
                Message::Resolve(id, account, done) => {
                    ack = Some(done);
                    if let Some(db) = &mut db {
                        db.resolve(id, &account)?;
                    }
                }
                Message::Fact(fact) => {
                    if let Some(db) = &db {
                        match fact {
                            PlayFact::Start { id, session, play } => {
                                // Clear before inserting: failed/dropped inserts can never update an older play.
                                active = None;
                                active = Some((id, db.insert(session, &play)?));
                            }
                            PlayFact::Checkpoint {
                                id,
                                played_s,
                                max_position_s,
                            } => {
                                refresh = false;
                                if let Some((_, row)) = active.filter(|(play, _)| *play == id) {
                                    db.update(row, played_s, max_position_s, None)?;
                                }
                            }
                            PlayFact::Finish {
                                id,
                                played_s,
                                max_position_s,
                                ended_at,
                                outcome,
                            } => {
                                refresh = false;
                                if let Some((_, row)) = active.take_if(|(play, _)| *play == id) {
                                    db.update(
                                        row,
                                        played_s,
                                        max_position_s,
                                        Some((ended_at, outcome)),
                                    )?;
                                }
                            }
                        }
                    }
                }
                Message::Action(scope, expected_account, action) => {
                    if let Some(db) = &mut db {
                        // A pending scope can resolve after confirmation; never broaden the action.
                        if db.account(scope)? != expected_account {
                            if scope == session {
                                custom = Some("Account identified; please try again.".into());
                            }
                            return Ok(());
                        }
                        let text = match action {
                            Action::Delete => {
                                db.delete(scope)?;
                                None
                            }
                            Action::Export => {
                                let value = db.export(scope, ytm_core::now_unix())?;
                                let count = value["plays"].as_array().map_or(0, Vec::len);
                                let name =
                                    export_file_to(&downloads()?, &value, ytm_core::now_unix())?;
                                Some(format!("Exported {count} plays to Downloads\\{name}"))
                            }
                        };
                        if scope == session {
                            custom = text;
                        }
                    }
                }
            }
            Ok(())
        })();
        if result.is_err() {
            refresh = true;
            tracing::warn!("listening history operation failed");
            custom = Some("Listening history operation failed. Please try again.".into());
        }
        if before != db.as_ref().map(HistoryDb::change_count) {
            changes.send_modify(|v| *v = v.wrapping_add(1));
        }
        if refresh {
            let account = db.as_ref().and_then(|db| db.account(session).ok());
            counting = None;
            let text = if db.is_none() {
                unavailable.into()
            } else if let Some(custom) = custom {
                custom
            } else if let Some(account) = &account {
                if account.starts_with("pending:") {
                    WAITING.into()
                } else {
                    // Replacing this scope-tagged accumulator discards old/invalidated counts.
                    counting = scoped.then(|| Counting::new(session));
                    COUNTING.into()
                }
            } else {
                UNAVAILABLE.into()
            };
            publish(session, account, text);
        }
        if stop {
            drop(db.take());
        }
        if let Some(ack) = ack {
            let _ = ack.send(());
        }
        if stop {
            break;
        }
    }
}

pub fn export_file(dir: &Path, value: &serde_json::Value, now: i64) -> anyhow::Result<String> {
    export_file_to(&Destination::Default(dir.to_owned()), value, now)
}
fn export_file_to(
    dir: &Destination,
    value: &serde_json::Value,
    now: i64,
) -> anyhow::Result<String> {
    let base = format!("ytm-revamped-history-{}", local_date(now, true));
    export_named_to(dir, value, &base)
}
pub(crate) fn export_named(
    dir: &Path,
    value: &serde_json::Value,
    base: &str,
) -> anyhow::Result<String> {
    export_named_to(&Destination::Default(dir.to_owned()), value, base)
}
pub(crate) fn export_named_to(
    dir: &Destination,
    value: &serde_json::Value,
    base: &str,
) -> anyhow::Result<String> {
    // Keep exported bytes stable with or without serde_json/preserve_order.
    let mut value = value.clone();
    value.sort_all_objects();
    export_stream(dir, base, "json", |file| {
        serde_json::to_writer_pretty(&mut *file, &value)?;
        file.write_all(b"\n")?;
        Ok(())
    })
    .map(|(name, ())| name)
}
pub(crate) fn export_stream<T>(
    dir: &Destination,
    base: &str,
    extension: &str,
    write: impl FnOnce(&mut dyn std::io::Write) -> anyhow::Result<T>,
) -> anyhow::Result<(String, T)> {
    if let Destination::Isolated(directory) = dir {
        return directory.write(base, extension, write);
    }
    let dir = dir.path();
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    let result = write(temp.as_file_mut())?;
    temp.as_file().sync_all()?;
    for n in 0u64.. {
        let name = if n == 0 {
            format!("{base}.{extension}")
        } else {
            format!("{base}-{n}.{extension}")
        };
        match temp.persist_noclobber(dir.join(&name)) {
            Ok(_) => return Ok((name, result)),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => temp = e.file,
            Err(e) => return Err(e.error.into()),
        }
    }
    unreachable!()
}
fn resolve_export_directory(
    directory: Option<&ValidatedDirectory>,
    default: impl FnOnce() -> std::io::Result<PathBuf>,
) -> std::io::Result<Destination> {
    directory
        .cloned()
        .map(Destination::Isolated)
        .map(Ok)
        .unwrap_or_else(|| default().map(Destination::Default))
}
pub(crate) fn downloads() -> std::io::Result<PathBuf> {
    use windows::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath},
    };
    // SAFETY: Windows allocates the returned terminated string; free it on both conversion paths.
    unsafe {
        let ptr = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None)
            .map_err(std::io::Error::other)?;
        let text = ptr.to_string();
        CoTaskMemFree(Some(ptr.0.cast()));
        text.map(PathBuf::from).map_err(std::io::Error::other)
    }
}
pub fn local_date(unix: i64, filename: bool) -> String {
    use windows::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
    };
    let ticks = (unix.max(0) as u64)
        .saturating_mul(10_000_000)
        .saturating_add(116_444_736_000_000_000);
    let file = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: initialized structures and the current system time zone (null).
    unsafe {
        if FileTimeToSystemTime(&file, &mut utc).is_err()
            || SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_err()
        {
            return unix.to_string();
        }
    }
    if filename {
        format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}",
            local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute, local.wSecond
        )
    } else {
        format!("{:04}-{:02}-{:02}", local.wYear, local.wMonth, local.wDay)
    }
}

/// Read-only diagnostics: never initializes services or emits track metadata.
pub fn cli_summary(path: &Path) -> anyhow::Result<String> {
    use std::fmt::Write;
    if !path.try_exists()? {
        return Ok("No plays recorded yet".into());
    }
    let db = HistoryDb::open_read_only(path)?;
    let mut out = String::new();
    let (mut total, mut seconds) = (0, 0.);
    for (scope, s) in db.summaries()? {
        total += s.plays;
        seconds += s.played_s;
        let label = if scope == "signed-out" {
            "signed-out"
        } else if scope.starts_with("pending:") {
            "pending"
        } else {
            scope.get(..8).unwrap_or("unknown")
        };
        writeln!(
            out,
            "Scope {label}: {} plays, {:.1} played_s",
            s.plays, s.played_s
        )?;
        writeln!(
            out,
            "  First: {}; last: {}",
            s.first
                .map(|v| local_date(v, false))
                .unwrap_or_else(|| "none".into()),
            s.last
                .map(|v| local_date(v, false))
                .unwrap_or_else(|| "none".into())
        )?;
        writeln!(
            out,
            "  Outcomes: {:?}; sources: {:?}",
            s.outcomes, s.sources
        )?;
    }
    writeln!(out, "Total: {total} plays, {seconds:.1} played_s")?;
    Ok(out)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod export_directory_tests {
    use super::*;
    #[test]
    fn default_uses_downloads_dependency_and_override_never_calls_it() {
        let fake_downloads = PathBuf::from("synthetic-downloads");
        assert_eq!(
            resolve_export_directory(None, || Ok(fake_downloads.clone()))
                .unwrap()
                .path(),
            fake_downloads
        );
        let root = tempfile::tempdir().unwrap();
        let directory = ValidatedDirectory::lock(root.path().canonicalize().unwrap()).unwrap();
        assert_eq!(
            resolve_export_directory(Some(&directory), || panic!("must not resolve Downloads"))
                .unwrap()
                .path(),
            directory.path()
        );
    }
}
