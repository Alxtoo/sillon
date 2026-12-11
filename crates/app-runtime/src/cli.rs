//! Stream diagnostics and interactive queue playback.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use tokio::sync::{broadcast, mpsc, oneshot};
use ytm_core::bridge::{BridgeConfig, BridgeEvent, BridgeHandle};
use ytm_core::db::Db;
use ytm_core::models::Track;
use ytm_core::paths::{AppPaths, Resources};
use ytm_core::session::{CookieJar, SessionStore};
use ytm_player::{
    Command, DbQueueStore, Deps, Notice, PlaybackEvent, PlaybackStatus, Player, PlayerConfig,
    QueueItem, QueueView, spawn_controller,
};
use ytm_stream::{BridgeSource, FallbackSource, StreamResolver, YtDlp};

pub fn parse_start(arg: &str, duration: Option<f64>) -> Result<f64> {
    if let Some(pct) = arg.strip_suffix('%') {
        let pct: f64 = pct.parse().context("start percentage is not a number")?;
        if !(0.0..=100.0).contains(&pct) {
            bail!("start percentage must be between 0 and 100");
        }
        let duration = duration
            .filter(|d| d.is_finite() && *d >= 0.0)
            .ok_or_else(|| anyhow!("track duration unknown; give the start in seconds"))?;
        return Ok(duration * (pct / 100.0));
    }
    let secs: f64 = arg
        .parse()
        .context("start must be seconds or a percentage like 70%")?;
    if !secs.is_finite() || secs < 0.0 {
        bail!("start seconds must be finite and non-negative");
    }
    Ok(secs)
}

pub fn resources() -> Result<Resources> {
    let exe_dir = std::env::current_exe()?
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let dev_root =
        cfg!(debug_assertions).then(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    Ok(Resources::locate(&exe_dir, dev_root.as_deref())?)
}

fn load_session(paths: &AppPaths) -> Result<(SessionStore, u64, CookieJar)> {
    let store = SessionStore::new(paths.session_file());
    let (session_id, jar) = store.load_with_id()?.context(
        "not signed in: run `ytm-revamped-cli login` or `ytm-revamped-cli import-cookies <file>`",
    )?;
    Ok((store, session_id, jar))
}

// One writer owns the last successful save, including the final snapshot.
pub(crate) async fn persist_session(
    mut events: broadcast::Receiver<BridgeEvent>,
    mut stop: oneshot::Receiver<()>,
    mut last_saved: CookieJar,
    current: impl Fn() -> Option<CookieJar>,
    mut save: impl FnMut(&CookieJar) -> std::io::Result<()>,
) {
    loop {
        let jar = tokio::select! {
            _ = &mut stop => break,
            event = events.recv() => match event {
                Ok(BridgeEvent::CookiesUpdated(jar)) => jar,
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        };
        if jar != last_saved {
            match save(&jar) {
                Ok(()) => last_saved = jar,
                Err(e) => tracing::warn!(kind = ?e.kind(), "could not save rotated cookies"),
            }
        }
    }
    if let Some(jar) = current()
        && jar != last_saved
        && let Err(e) = save(&jar)
    {
        tracing::warn!(kind = ?e.kind(), "could not save final session");
    }
}

pub(crate) struct Services {
    pub(crate) bridge: BridgeHandle,
    fallback: YtDlp,
    resolver: Arc<StreamResolver<BridgeSource, YtDlp>>,
    resources: Resources,
    stop_persistence: oneshot::Sender<()>,
    persistence: tokio::task::JoinHandle<()>,
}

impl Services {
    pub(crate) async fn finish(self) {
        let _ = self.stop_persistence.send(());
        if self.persistence.await.is_err() {
            tracing::warn!("session persistence task failed");
        }
    }
}

pub(crate) async fn start_services(paths: &AppPaths, resources: Resources) -> Result<Services> {
    start_services_with(paths, resources, false).await
}

/// Parent-run diagnostic. Never creates, migrates, recovers or writes history.db.
pub async fn history_identify(paths: &AppPaths) -> Result<()> {
    let session = SessionStore::new(paths.session_file()).load_with_id();
    let id = match session {
        Ok(Some((id, _))) => id,
        other => {
            let outcome = if matches!(other, Ok(None)) {
                "not_signed_in"
            } else {
                "request_failed"
            };
            println!("outcome={outcome} source=datasync session_accounts_row=false");
            return Ok(());
        }
    };
    let services = match resources() {
        Ok(resources) => start_services(paths, resources).await,
        Err(e) => Err(e),
    };
    match services {
        Ok(services) => {
            let result = services.bridge.account_id().await;
            let current = SessionStore::new(paths.session_file())
                .load_with_id()
                .ok()
                .flatten()
                .is_some_and(|(saved, _)| saved == id);
            let report = identity_report(&paths.history_file(), id, result, current);
            services.finish().await;
            println!("{}", report?);
        }
        Err(_) => println!(
            "{}",
            identity_report(
                &paths.history_file(),
                id,
                ytm_core::bridge::AccountIdentity::request_failed(),
                true,
            )?
        ),
    }
    Ok(())
}

fn identity_report(
    path: &Path,
    id: u64,
    result: ytm_core::bridge::AccountIdentity,
    current: bool,
) -> Result<String> {
    let outcome = if !current {
        "session_changed".into()
    } else {
        match result.id {
            Ok(_) => "resolved".into(),
            Err(reason) => reason.outcome(),
        }
    };
    let row = if path
        .try_exists()
        .map_err(|_| anyhow::anyhow!("history row inspection failed"))?
    {
        ytm_core::history::HistoryDb::open_read_only(path)
            .and_then(|db| db.has_session_account(id))
            .map_err(|_| anyhow::anyhow!("history row inspection failed"))?
    } else {
        false
    };
    Ok(format!(
        "outcome={outcome} source={} session_accounts_row={row}",
        result.source.as_str()
    ))
}

pub(crate) async fn start_services_with(
    paths: &AppPaths,
    resources: Resources,
    capture: bool,
) -> Result<Services> {
    let (services, jar) = prepare_services_with(paths, resources, capture)?;
    set_session(&services.bridge, jar).await;
    Ok(services)
}

async fn set_session(bridge: &BridgeHandle, jar: CookieJar) {
    if bridge.set_session(jar).await.is_err() {
        tracing::warn!("bridge session setup failed; yt-dlp fallback remains available");
    }
}

fn prepare_services(paths: &AppPaths, resources: Resources) -> Result<(Services, CookieJar)> {
    prepare_services_with(paths, resources, false)
}

fn prepare_services_with(
    paths: &AppPaths,
    resources: Resources,
    capture: bool,
) -> Result<(Services, CookieJar)> {
    let (store, session_id, jar) = load_session(paths)?;
    let mut config = BridgeConfig::new(resources.node.clone(), resources.bridge_script.clone());
    if capture {
        config.script_args.push("--fixture-capture".into());
    }
    let bridge = BridgeHandle::start(config);
    let events = bridge.subscribe();
    let (stop_persistence, stop) = oneshot::channel();
    let persistence_bridge = bridge.clone();
    let saved = jar.clone();
    let persistence = tokio::spawn(persist_session(
        events,
        stop,
        saved,
        move || persistence_bridge.current_session(),
        move |jar| store.save_if_current(session_id, jar).map(|_| ()),
    ));
    let initial = jar.clone();
    let session_bridge = bridge.clone();
    let session = Arc::new(move || {
        session_bridge
            .current_session()
            .or_else(|| Some(jar.clone()))
    });
    let mut fallback = YtDlp::new(resources.ytdlp.clone(), resources.node.clone(), session);
    fallback.temp_root = crate::profile::cookie_temp_root(paths)?;
    Ok((
        Services {
            resolver: Arc::new(StreamResolver::new(
                BridgeSource::new(bridge.clone()),
                Some(fallback.clone()),
            )),
            bridge,
            fallback,
            resources,
            stop_persistence,
            persistence,
        },
        initial,
    ))
}

pub async fn resolve(paths: &AppPaths, video_id: &str, via_ytdlp: bool) -> Result<()> {
    resolve_until_stop(
        async {
            sweep_cookie_dirs(paths)?;
            resolve_with_resources(paths, video_id, via_ytdlp, resources()?).await
        },
        tokio::signal::ctrl_c(),
    )
    .await
}

fn sweep_cookie_dirs(paths: &AppPaths) -> std::io::Result<()> {
    let root = crate::profile::cookie_temp_root(paths)?.unwrap_or_else(std::env::temp_dir);
    if let Err(e) = ytm_stream::sweep_stale_cookie_dirs(&root) {
        tracing::warn!(kind = ?e.kind(), "could not sweep stale yt-dlp directories");
    }
    Ok(())
}

async fn resolve_until_stop(
    resolution: impl std::future::Future<Output = Result<()>>,
    signal: impl std::future::Future<Output = std::io::Result<()>>,
) -> Result<()> {
    tokio::pin!(resolution);
    tokio::select! {
        biased;
        signal = signal => {
            // Poll/register Ctrl+C before starting work; retain the bounded fallback worker on stop.
            if resolution.await.is_err() {
                tracing::warn!("resolution failed while draining after stop");
            }
            signal?;
            bail!("Stopped.")
        }
        result = &mut resolution => result,
    }
}

async fn resolve_with_resources(
    paths: &AppPaths,
    video_id: &str,
    via_ytdlp: bool,
    resources: Resources,
) -> Result<()> {
    let started = Instant::now();
    let stream = if via_ytdlp {
        let (_, _, jar) = load_session(paths)?;
        let mut ytdlp = YtDlp::new(
            resources.ytdlp,
            resources.node,
            Arc::new(move || Some(jar.clone())),
        );
        ytdlp.temp_root = crate::profile::cookie_temp_root(paths)?;
        FallbackSource::resolve(&ytdlp, video_id)
            .await
            .map_err(|e| anyhow!("yt-dlp resolution failed ({:?})", e.kind))?
    } else {
        let services = start_services(paths, resources).await?;
        let result = services.resolver.resolve(video_id).await;
        services.finish().await;
        result.map_err(|e| anyhow!("{}", ytm_core::redact::redact(&e.to_string())))?
    };
    let expires_in = stream
        .expires_at
        .map(|t| t.saturating_sub(ytm_core::now_unix()));
    println!(
        "itag {} · {} · {} kbps · source {:?} · expires in {} s · resolved in {} ms",
        stream.itag,
        ytm_core::redact::redact(stream.codec.as_deref().unwrap_or("?")),
        stream.bitrate.map(|b| b / 1000).unwrap_or(0),
        stream.source,
        expires_in.map_or("?".into(), |s| s.to_string()),
        started.elapsed().as_millis()
    );
    Ok(())
}

#[derive(Debug, PartialEq)]
pub struct PlayArgs {
    pub ids: Vec<String>,
    pub start: Option<String>,
}

fn is_video_id(s: &str) -> bool {
    s.len() == 11
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// `<id> [<id>...] [secs|pct%]`: an argument that is not an 11-character id is the start offset, and only the last one may be.
pub fn parse_play_args(args: &[&str]) -> Result<PlayArgs> {
    let mut ids = Vec::new();
    let mut start = None;
    for (i, arg) in args.iter().enumerate() {
        if is_video_id(arg) && start.is_none() {
            ids.push(arg.to_string());
        } else if i + 1 == args.len() && !ids.is_empty() && !is_video_id(arg) {
            start = Some(arg.to_string());
        } else {
            bail!("expected video ids followed by an optional start offset, got {arg:?}");
        }
    }
    if ids.is_empty() {
        bail!("give at least one video id");
    }
    if let Some(s) = &start {
        parse_start(s, Some(f64::MAX)).context("invalid start offset")?;
    }
    Ok(PlayArgs { ids, start })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Next,
    Back,
    Pause,
    Shuffle,
    Repeat,
    List,
    Quit,
    Unknown,
}

pub fn parse_key(line: &str) -> Action {
    match line.trim() {
        "n" => Action::Next,
        "b" => Action::Back,
        "p" => Action::Pause,
        "s" => Action::Shuffle,
        "r" => Action::Repeat,
        "l" => Action::List,
        "q" => Action::Quit,
        _ => Action::Unknown,
    }
}

pub fn track_line(item: &QueueItem) -> String {
    let artists = item.track.artist_line();
    let mut line = item.track.title.clone();
    if !artists.is_empty() {
        line.push_str(" — ");
        line.push_str(&artists);
    }
    if item.suggested {
        line.push_str(" (radio)");
    }
    line
}

enum Start {
    Play(PlayArgs),
    Resume,
}

pub async fn play(paths: &AppPaths, args: PlayArgs) -> Result<()> {
    run_player(paths, Start::Play(args)).await
}

pub async fn resume(paths: &AppPaths) -> Result<()> {
    run_player(paths, Start::Resume).await
}

pub fn open_db(paths: &AppPaths) -> Arc<Db> {
    match Db::open(&paths.database_file()) {
        Ok(db) => Arc::new(db),
        Err(e) => {
            tracing::warn!(error = %e, "database unavailable; the queue won't be saved");
            Arc::new(Db::open_in_memory().expect("in-memory SQLite"))
        }
    }
}

fn bare_track(id: &str) -> Track {
    Track {
        video_id: id.into(),
        title: id.into(),
        artists: vec![],
        album: None,
        duration_s: None,
        thumbnail: None,
    }
}

/// Metadata for a video id: the seed entry of its up-next list.
async fn track_for(bridge: &BridgeHandle, id: &str) -> Track {
    match bridge.up_next(id).await {
        Ok(up) => up
            .tracks
            .into_iter()
            .find(|t| t.video_id == id)
            .unwrap_or_else(|| bare_track(id)),
        Err(e) => {
            tracing::warn!(kind = ?e.kind(), "no metadata for a track");
            bare_track(id)
        }
    }
}

fn stdin_lines() -> mpsc::UnboundedReceiver<String> {
    let (tx, rx) = mpsc::unbounded_channel();
    std::thread::Builder::new()
        .name("stdin".into())
        .spawn(move || {
            for line in std::io::stdin().lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        })
        .expect("stdin thread");
    rx
}

// A biased first poll installs the signal handler before any startup work runs.
async fn until_stop<T>(
    work: impl std::future::Future<Output = Result<T>>,
    signal: impl std::future::Future<Output = std::io::Result<()>>,
) -> Result<Option<T>> {
    tokio::select! {
        biased;
        stopped = signal => { stopped?; Ok(None) }
        result = work => result.map(Some),
    }
}

async fn run_player(paths: &AppPaths, start: Start) -> Result<()> {
    let signal = tokio::signal::ctrl_c();
    tokio::pin!(signal);
    let Some((services, jar)) = until_stop(
        async {
            sweep_cookie_dirs(paths)?;
            prepare_services(paths, resources()?)
        },
        signal.as_mut(),
    )
    .await?
    else {
        return Ok(());
    };
    let resume = matches!(&start, Start::Resume);
    let mut controller = None;
    let result = until_stop(async {
        set_session(&services.bridge, jar).await;
        let player = Arc::new(Player::start(PlayerConfig {
            libmpv: services.resources.libmpv.clone(),
            audio_output: None,
            normalization: true,
        })?);
        let command = match start {
            Start::Play(args) => {
                let mut metadata = tokio::task::JoinSet::new();
                for (i, id) in args.ids.iter().cloned().enumerate() {
                    let bridge = services.bridge.clone();
                    metadata.spawn(async move { (i, track_for(&bridge, &id).await) });
                }
                // Resolve the first stream for percentage offsets, warming the controller's cache.
                let duration = if args.start.as_deref().is_some_and(|s| s.ends_with('%')) {
                    services.resolver.resolve(&args.ids[0]).await?.duration_s
                } else { None };
                let mut tracks: Vec<_> = args.ids.iter().map(|id| bare_track(id)).collect();
                while let Some(track) = metadata.join_next().await {
                    let (i, track) = track.context("metadata task failed")?;
                    tracks[i] = track;
                }
                let start_secs = args.start.as_deref()
                    .map(|s| parse_start(s, duration)).transpose()?.unwrap_or(0.0);
                Command::PlayNow { tracks, start: 0, start_secs }
            }
            Start::Resume => {
                Command::Restore
            }
        };
        let ctl = spawn_controller(Deps {
        play_log: Arc::new(()),
            engine: player,
            streams: services.resolver.clone(),
            radio: Arc::new(services.bridge.clone()),
            history: Arc::new(services.bridge.clone()),
            store: Arc::new(DbQueueStore::new(open_db(paths))),
            seed: ytm_core::now_unix() as u64 ^ u64::from(std::process::id()),
            shuffle_mode: crate::settings::Settings::load(&paths.config_file()).shuffle_mode,
            autoplay: true,
        });
        let mut events = ctl.subscribe();
        controller = Some(ctl.clone());
        ctl.send(command);
        println!("Keys (then Enter): n next · b back · p pause · s shuffle · r repeat · l list · q quit");
        let mut lines = stdin_lines();
        let mut stdin_open = true;
        let mut view: Option<QueueView> = None;
        let mut track_seen = false;
        loop {
            tokio::select! {
                line = lines.recv(), if stdin_open => match line {
                    None => stdin_open = false, // no keyboard (e.g. piped); keep playing
                    Some(line) => match parse_key(&line) {
                        Action::Quit => break,
                        Action::Next => { ctl.send(Command::Next); }
                        Action::Back => { ctl.send(Command::Previous); }
                        Action::Pause => { ctl.send(Command::TogglePause); }
                        Action::Shuffle => { ctl.send(Command::ToggleShuffle); }
                        Action::Repeat => { ctl.send(Command::CycleRepeat); }
                        Action::List => print_queue(view.as_ref()),
                        Action::Unknown => println!("? keys: n b p s r l q"),
                    },
                },
                event = events.recv() => match event {
                    Ok(PlaybackEvent::TrackChanged(Some(item))) => {
                        track_seen = true;
                        println!("▶ {}", track_line(&item));
                    }
                    Ok(PlaybackEvent::QueueChanged(v)) => view = Some(v),
                    Ok(PlaybackEvent::State(PlaybackStatus::Paused)) => println!("Paused."),
                    Ok(PlaybackEvent::State(PlaybackStatus::Stopped)) => {
                        println!("Stopped.");
                        break;
                    }
                    Ok(PlaybackEvent::Notice(n)) => {
                        println!("! {}", notice_text(&n));
                        if restore_notice_exits(resume, track_seen, &n) { break; }
                    }
                    Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => break,
                },
            }
        }
        Ok(())
    }, signal.as_mut()).await.map(|_| ());
    if let Some(controller) = controller {
        controller.shutdown().await;
    }
    let fallback = services.fallback.clone();
    services.finish().await;
    let cleanup = fallback
        .wait_idle(Duration::from_secs(35))
        .await
        .map_err(anyhow::Error::msg);
    let result = cleanup.and(result);
    result.map_err(|e: anyhow::Error| anyhow!("{}", ytm_core::redact::redact(&e.to_string())))
}

fn print_queue(view: Option<&QueueView>) {
    let Some(v) = view else { return };
    for (i, item) in v.items.iter().enumerate() {
        let marker = if Some(i) == v.current { "▶" } else { " " };
        println!("{marker} {:>3}. {}", i + 1, track_line(item));
    }
    println!(
        "repeat: {:?} · shuffle: {}",
        v.repeat,
        if v.shuffled { "on" } else { "off" }
    );
}

fn restore_notice_exits(resume: bool, track_seen: bool, notice: &Notice) -> bool {
    resume
        && !track_seen
        && matches!(
            notice,
            Notice::NothingToRestore | Notice::RestoreFailed { .. }
        )
}

fn notice_text(n: &Notice) -> String {
    match n {
        Notice::NothingToRestore => "no saved queue is available to restore".into(),
        Notice::RestoreFailed { reason } => format!("could not restore the saved queue: {reason}"),
        Notice::Skipped { title, reason, .. } => format!("skipped {title}: {reason}"),
        Notice::PausedAfterFailures => "paused after 3 tracks in a row could not be played".into(),
        Notice::Error { context, message } => format!("{context}: {message}"),
        Notice::SignedOut => "signed out: run `ytm-revamped-cli login`".into(),
        Notice::RadioUnavailable => "radio is unavailable right now".into(),
    }
}

#[cfg(test)]
mod tests {
    use ytm_core::models::{ArtistRef, Track};
    use ytm_player::QueueItem;

    #[test]
    fn identity_report_is_read_only_and_contains_no_identity() {
        use ytm_core::{
            bridge::{AccountIdentity, IdentitySource},
            history::HistoryDb,
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("history.db");
        let raw = format!("{}||", "a".repeat(22));
        let result = || AccountIdentity {
            id: Ok(raw.clone()),
            source: IdentitySource::Datasync,
        };
        assert_eq!(
            identity_report(&path, 1, result(), true).unwrap(),
            "outcome=resolved source=datasync session_accounts_row=false"
        );
        assert!(!path.exists());
        let mut db = HistoryDb::open(&path).unwrap();
        let key = crate::listening_history::account_key(&raw);
        db.resolve(1, &key).unwrap();
        let files = [path.clone(), dir.path().join("history.db-wal")];
        let before: Vec<_> = files.iter().map(|p| std::fs::read(p).unwrap()).collect();
        assert_eq!(
            identity_report(&path, 1, result(), true).unwrap(),
            "outcome=resolved source=datasync session_accounts_row=true"
        );
        assert_eq!(
            identity_report(&path, 2, result(), false).unwrap(),
            "outcome=session_changed source=datasync session_accounts_row=false"
        );
        let report = identity_report(&path, 1, result(), true).unwrap();
        assert!(!report.contains(&raw) && !report.contains(&key));
        for (p, b) in files.iter().zip(before) {
            assert!(std::fs::read(p).unwrap() == b);
        }
    }

    #[test]
    fn restore_outcomes_exit_only_resume_before_a_track() {
        for notice in [
            Notice::NothingToRestore,
            Notice::RestoreFailed {
                reason: "current out of range".into(),
            },
        ] {
            assert!(restore_notice_exits(true, false, &notice));
            assert!(!restore_notice_exits(false, false, &notice));
            assert!(!restore_notice_exits(true, true, &notice));
            assert!(notice_text(&notice).contains("saved queue"));
        }
        assert!(!restore_notice_exits(
            true,
            false,
            &Notice::RadioUnavailable
        ));
    }

    #[tokio::test]
    async fn stop_is_polled_before_startup_and_cancels_pending_work() {
        use std::cell::Cell;
        use std::task::Poll;
        let registered = Cell::new(false);
        let signal = std::future::poll_fn(|_| {
            registered.set(true);
            Poll::<std::io::Result<()>>::Pending
        });
        assert_eq!(
            until_stop(
                async {
                    assert!(registered.get());
                    Ok(42)
                },
                signal
            )
            .await
            .unwrap(),
            Some(42)
        );
        let result: Option<()> = until_stop(
            async {
                panic!("already stopped startup must not run");
            },
            std::future::ready(Ok(())),
        )
        .await
        .unwrap();
        assert!(result.is_none());

        struct Dropped<'a>(&'a Cell<bool>);
        impl Drop for Dropped<'_> {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }
        let dropped = Cell::new(false);
        let (started, ready) = oneshot::channel();
        let result: Option<()> = until_stop(
            async {
                let _guard = Dropped(&dropped);
                started.send(()).unwrap();
                std::future::pending().await
            },
            async {
                ready.await.unwrap();
                Ok(())
            },
        )
        .await
        .unwrap();
        assert!(result.is_none());
        assert!(
            dropped.get(),
            "cancel metadata/resolve before cleanup begins"
        );
        assert!(
            until_stop(
                async { Ok(()) },
                std::future::ready(Err(std::io::ErrorKind::Other.into()))
            )
            .await
            .is_err()
        );
    }

    #[test]
    fn all_controller_notices_have_text() {
        for notice in [
            Notice::Skipped {
                video_id: "synthetic".into(),
                title: "fake title".into(),
                reason: "fake failure".into(),
            },
            Notice::PausedAfterFailures,
            Notice::SignedOut,
            Notice::RadioUnavailable,
            Notice::Error {
                context: "load",
                message: "fake failure".into(),
            },
        ] {
            assert!(!notice_text(&notice).is_empty());
        }
    }

    #[test]
    fn play_args_ids_then_optional_start() {
        let a = parse_play_args(&["4D7u5KF7SP8", "LUjGtyYEi90", "70%"]).unwrap();
        assert_eq!(a.ids, ["4D7u5KF7SP8", "LUjGtyYEi90"]);
        assert_eq!(a.start.as_deref(), Some("70%"));
        let a = parse_play_args(&["4D7u5KF7SP8"]).unwrap();
        assert_eq!(a.start, None);
        assert!(parse_play_args(&[]).is_err());
        assert!(parse_play_args(&["70%"]).is_err());
        assert!(parse_play_args(&["4D7u5KF7SP8", "30", "LUjGtyYEi90"]).is_err());
        assert!(parse_play_args(&["not-an-id!"]).is_err());
    }

    #[test]
    fn keys() {
        assert_eq!(parse_key("n"), Action::Next);
        assert_eq!(parse_key(" b \r"), Action::Back);
        assert_eq!(parse_key("p"), Action::Pause);
        assert_eq!(parse_key("s"), Action::Shuffle);
        assert_eq!(parse_key("r"), Action::Repeat);
        assert_eq!(parse_key("l"), Action::List);
        assert_eq!(parse_key("q"), Action::Quit);
        assert_eq!(parse_key("zz"), Action::Unknown);
    }

    #[test]
    fn track_lines() {
        let mut item = QueueItem {
            entry: 1,
            track: Track {
                video_id: "aaaaaaaaaaa".into(),
                title: "Song".into(),
                artists: vec![
                    ArtistRef {
                        name: "A".into(),
                        id: None,
                    },
                    ArtistRef {
                        name: "B".into(),
                        id: None,
                    },
                ],
                album: None,
                duration_s: None,
                thumbnail: None,
            },
            suggested: false,
            dj: false,
        };
        assert_eq!(track_line(&item), "Song — A, B");
        item.suggested = true;
        item.track.artists.clear();
        assert_eq!(track_line(&item), "Song (radio)");
    }

    use super::*;

    #[tokio::test]
    async fn revoked_writer_skips_rotation_and_final_snapshot() {
        for replacement in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let paths = AppPaths::under(root.path());
            let store = SessionStore::new(paths.session_file());
            let initial = fake_jar("fake-initial");
            store.save(&initial).unwrap();
            let (writer, id, loaded) = load_session(&paths).unwrap();
            let (tx, rx) = broadcast::channel(4);
            let (_stop, stopped) = oneshot::channel();
            let task = tokio::spawn(persist_session(
                rx,
                stopped,
                loaded,
                || Some(fake_jar("fake-final")),
                move |jar| writer.save_if_current(id, jar).map(|_| ()),
            ));
            let expected = if replacement {
                store.save(&fake_jar("fake-new-login")).unwrap();
                store.load_with_id().unwrap()
            } else {
                store.clear().unwrap();
                None
            };
            tx.send(BridgeEvent::CookiesUpdated(fake_jar("fake-rotation")))
                .unwrap();
            drop(tx);
            task.await.unwrap();
            assert_eq!(store.load_with_id().unwrap(), expected);
        }
    }

    #[tokio::test]
    async fn resolve_stop_drains_file_holding_child_and_reports_stopped() {
        let root = tempfile::tempdir().unwrap();
        let cookies = tempfile::tempdir_in(root.path()).unwrap();
        let file = cookies.path().join("cookies.txt");
        std::fs::write(&file, "SAPISID=fake-sapisid").unwrap();
        let ready = root.path().join("ready");
        let script = root.path().join("hold.ps1");
        std::fs::write(
            &script,
            r#"param($CookieFile, $ReadyFile)
$ErrorActionPreference = 'Stop'
$f = [IO.File]::Open($CookieFile, 'Open', 'ReadWrite', 'None')
[IO.File]::WriteAllText($ReadyFile, 'ready')
Start-Sleep -Seconds 60
"#,
        )
        .unwrap();
        let started = std::time::Instant::now();
        let mut child = tokio::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-File"])
            .arg(script)
            .arg(&file)
            .arg(&ready)
            .creation_flags(0x08000000)
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        // Cold PowerShell startup must not consume the cancellation/drain window.
        let readiness = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            while !ready.exists() {
                if let Some(status) = child.try_wait()? {
                    bail!("helper exited before readiness: {status}");
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            anyhow::Ok(())
        })
        .await;
        if !matches!(readiness, Ok(Ok(()))) {
            let status_before_kill = child.try_wait().unwrap();
            child.kill().await.unwrap();
            let output = child.wait_with_output().await.unwrap();
            panic!(
                "helper readiness failed after {:?}: {readiness:?}; status before kill: \
                 {status_before_kill:?}; final status: {}; stderr: {}",
                started.elapsed(),
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
        }
        assert!(
            std::fs::File::open(&file).is_err(),
            "helper must hold the file"
        );
        let work = async {
            if tokio::time::timeout(std::time::Duration::from_secs(3), child.wait())
                .await
                .is_err()
            {
                child.kill().await?;
                child.wait().await?;
            }
            cookies.close()?;
            bail!("fake resolution timed out")
        };
        let signal = async { Ok(()) };
        let error = resolve_until_stop(work, signal).await.unwrap_err();
        assert_eq!(error.to_string(), "Stopped.");
        assert!(!file.exists(), "stop must drain child and cookie cleanup");
    }

    #[test]
    fn seconds_and_percent() {
        assert_eq!(parse_start("42", None).unwrap(), 42.0);
        assert_eq!(parse_start("70%", Some(200.0)).unwrap(), 140.0);
        assert!(parse_start("70%", None).is_err());
        assert!(parse_start("150%", Some(200.0)).is_err());
        assert!(parse_start("abc", None).is_err());
    }

    #[test]
    fn start_rejects_negative_and_nonfinite_values() {
        for arg in [
            "-1", "NaN", "inf", "-inf", "1e309", "-1%", "NaN%", "inf%", "100.1%", "",
        ] {
            assert!(parse_start(arg, Some(200.0)).is_err(), "{arg}");
        }
        for duration in [f64::NAN, f64::INFINITY, -1.0] {
            assert!(parse_start("50%", Some(duration)).is_err());
        }
        assert_eq!(parse_start("0", None).unwrap(), 0.0);
        assert_eq!(parse_start("0%", Some(200.0)).unwrap(), 0.0);
        assert_eq!(parse_start("100%", Some(200.0)).unwrap(), 200.0);
        assert_eq!(parse_start("100%", Some(f64::MAX)).unwrap(), f64::MAX);
    }

    fn fake_jar(value: &str) -> CookieJar {
        CookieJar::parse_netscape(
            &format!("youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\t{value}"),
            1_790_000_000,
        )
        .unwrap()
    }

    #[tokio::test]
    async fn persistence_survives_lag_and_saves_final_snapshot_once() {
        let initial = fake_jar("fake-initial");
        let rotated = fake_jar("fake-rotated");
        let final_jar = fake_jar("fake-final");
        let (tx, rx) = broadcast::channel(1);
        tx.send(BridgeEvent::CookiesUpdated(initial.clone()))
            .unwrap();
        tx.send(BridgeEvent::CookiesUpdated(rotated.clone()))
            .unwrap();
        drop(tx);
        let (_stop, stopped) = oneshot::channel();
        let mut saves = Vec::new();
        persist_session(
            rx,
            stopped,
            initial,
            || Some(final_jar.clone()),
            |jar| {
                saves.push(jar.clone());
                Ok(())
            },
        )
        .await;
        assert_eq!(saves, vec![rotated, final_jar]);
    }

    #[tokio::test]
    async fn persistence_does_not_repeat_successful_save_but_retries_failed_save() {
        for fail_first in [false, true] {
            let initial = fake_jar("fake-initial");
            let rotated = fake_jar("fake-rotated");
            let (tx, rx) = broadcast::channel(4);
            tx.send(BridgeEvent::CookiesUpdated(rotated.clone()))
                .unwrap();
            drop(tx);
            let (_stop, stopped) = oneshot::channel();
            let mut saves = 0;
            persist_session(
                rx,
                stopped,
                initial,
                || Some(rotated.clone()),
                |_| {
                    saves += 1;
                    if fail_first && saves == 1 {
                        Err(std::io::ErrorKind::PermissionDenied.into())
                    } else {
                        Ok(())
                    }
                },
            )
            .await;
            assert_eq!(saves, if fail_first { 2 } else { 1 });
        }
    }

    #[tokio::test]
    async fn stopping_persistence_saves_changed_snapshot_only() {
        for changed in [false, true] {
            let initial = fake_jar("fake-initial");
            let current = if changed {
                fake_jar("fake-final")
            } else {
                initial.clone()
            };
            let (_tx, rx) = broadcast::channel(1);
            let (stop, stopped) = oneshot::channel();
            stop.send(()).unwrap();
            let mut saves = Vec::new();
            persist_session(
                rx,
                stopped,
                initial,
                || Some(current.clone()),
                |jar| {
                    saves.push(jar.clone());
                    Ok(())
                },
            )
            .await;
            assert_eq!(saves, if changed { vec![current] } else { vec![] });
        }
    }

    #[tokio::test]
    async fn rejected_bridge_setup_still_attempts_fallback_with_saved_session() {
        let root = tempfile::tempdir().unwrap();
        let paths = AppPaths::under(root.path());
        let jar = fake_jar("fake-sapisid");
        SessionStore::new(paths.session_file()).save(&jar).unwrap();
        let resources = Resources {
            node: PathBuf::from("node"),
            bridge_script: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../core/tests/fixtures/fake-bridge-v2.mjs"),
            libmpv: root.path().join("unused.dll"),
            ytdlp: root.path().join("missing-ytdlp.exe"),
        };
        let services = start_services(&paths, resources).await.unwrap();
        let error = services.resolver.resolve("fake-id").await.unwrap_err();
        assert!(
            matches!(error, ytm_stream::ResolveError::Failed(ref message) if message.contains("could not run yt-dlp")),
            "{error}"
        );
        services.finish().await;
        assert_eq!(
            SessionStore::new(paths.session_file()).load().unwrap(),
            Some(jar)
        );
    }

    #[tokio::test]
    async fn direct_ytdlp_does_not_wait_for_or_start_bridge() {
        let root = tempfile::tempdir().unwrap();
        let paths = AppPaths::under(root.path());
        SessionStore::new(paths.session_file())
            .save(&fake_jar("fake-sapisid"))
            .unwrap();
        let marker = root.path().join("bridge-started");
        let script = root.path().join("marker.mjs");
        std::fs::write(&script, format!(
            "import {{ writeFileSync }} from 'node:fs'; writeFileSync({}, 'started'); setInterval(() => {{}}, 1000);",
            serde_json::to_string(&marker).unwrap()
        )).unwrap();
        let resources = Resources {
            node: PathBuf::from("node"),
            bridge_script: script,
            libmpv: root.path().join("unused.dll"),
            ytdlp: root.path().join("missing-ytdlp.exe"),
        };
        let error = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            resolve_with_resources(&paths, "fake-id", true, resources),
        )
        .await
        .unwrap()
        .unwrap_err();
        assert_eq!(error.to_string(), "yt-dlp resolution failed (Internal)");
        assert!(!marker.exists());
    }
}
