//! App adapter: allowlisted metadata only; commands only reach the local controller.
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tokio::sync::{broadcast, watch};
use ytm_core::bridge::BridgeHandle;
use ytm_core::models::Track;
use ytm_extensions::manifest::{Capability, Preferences};
use ytm_extensions::protocol::{self, Backend, Event, Job, Snapshot};
use ytm_extensions::{Action, Host, State};
use ytm_player::{Command, ControllerHandle, PlaybackEvent, PlaybackStatus};

pub trait ExtensionsPort: Send + Sync {
    fn action(&self, action: Action) -> bool;
    fn state(&self) -> watch::Receiver<State>;
    fn open_folder(&self);
    fn view_error(&self, id: &str);
}

trait Metadata: Send + Sync + 'static {
    fn track(&self, id: &str) -> Job<'_, Result<Track, ()>>;
}
impl Metadata for BridgeHandle {
    fn track(&self, id: &str) -> Job<'_, Result<Track, ()>> {
        let id = id.to_owned();
        Box::pin(async move {
            // Reuse the existing next/metadata route; never resolve or export a stream URL.
            self.up_next(&id)
                .await
                .map_err(|_| ())?
                .tracks
                .into_iter()
                .find(|t| t.video_id == id)
                .ok_or(())
        })
    }
}

struct Commands<M> {
    metadata: M,
    send: Box<dyn Fn(Command) -> bool + Send + Sync>,
    session: watch::Receiver<Option<u64>>,
}
impl<M: Metadata> Backend for Commands<M> {
    fn command(&self, command: protocol::Command) -> Job<'_, Result<(), ()>> {
        Box::pin(async move {
            let scope = (*self.session.borrow()).ok_or(())?;
            let command = match command {
                protocol::Command::Play => Command::SetPaused(false),
                protocol::Command::Pause => Command::SetPaused(true),
                protocol::Command::Next => Command::Next,
                protocol::Command::Previous => Command::Previous,
                protocol::Command::Seek(p) if p.is_finite() && p >= 0. => Command::Seek(p),
                protocol::Command::Seek(_) => return Err(()),
                protocol::Command::Add { video_ids, next } => {
                    if video_ids.is_empty()
                        || video_ids.len() > 50
                        || !video_ids.iter().all(|v| protocol::video_id(v))
                    {
                        return Err(());
                    }
                    let mut tracks = Vec::with_capacity(video_ids.len());
                    for id in video_ids {
                        tracks.push(self.metadata.track(&id).await?);
                    }
                    if next {
                        Command::PlayNext(tracks)
                    } else {
                        Command::Add(tracks)
                    }
                }
            };
            // Keep this watch read guard until the synchronous send completes.
            let current = self.session.borrow();
            if *current != Some(scope) {
                return Err(());
            }
            (self.send)(command).then_some(()).ok_or(())
        })
    }
}

fn bounded(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(128).collect()
}
fn track(t: &Track) -> protocol::Track {
    protocol::Track {
        video_id: if protocol::video_id(&t.video_id) {
            t.video_id.clone()
        } else {
            String::new()
        },
        title: bounded(&t.title),
        artists: t.artists.iter().take(8).map(|a| bounded(&a.name)).collect(),
        album: t.album.as_ref().map(|a| bounded(&a.name)),
        duration_s: t.duration_s,
    }
}

fn queue(view: &ytm_player::QueueView) -> Vec<protocol::QueueItem> {
    view.items
        .iter()
        .take(500)
        .enumerate()
        .map(|(i, item)| {
            let t = track(&item.track);
            protocol::QueueItem {
                video_id: t.video_id,
                title: t.title,
                artists: t.artists,
                current: view.current == Some(i),
            }
        })
        .collect()
}

pub struct Extensions {
    host: Arc<Host>,
    root: PathBuf,
    shown: watch::Sender<bool>,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}
impl Extensions {
    pub fn start(
        root: PathBuf,
        node: PathBuf,
        preferences: Preferences,
        controller: ControllerHandle,
        bridge: BridgeHandle,
        mut session: watch::Receiver<Option<u64>>,
    ) -> Arc<Self> {
        let (shown, mut visible) = watch::channel(false);
        let commands = controller.clone();
        let backend = Arc::new(Commands {
            metadata: bridge,
            send: Box::new(move |c| commands.send(c)),
            session: session.clone(),
        });
        let host = Arc::new(Host::start(root.clone(), node, preferences, backend, false));
        let mut events = controller.subscribe();
        let target = host.clone();
        let task = tokio::spawn(async move {
            let mut snapshot = Snapshot::default();
            let mut duration = 0.;
            let mut scope = None;
            let mut refresh = true;
            loop {
                if refresh {
                    target.set_ready(false);
                    snapshot = Snapshot::default();
                    target.snapshot(snapshot.clone());
                    duration = 0.;
                    scope = *session.borrow_and_update();
                    if scope.is_some() {
                        // The controller supplies state and a new subscription atomically:
                        // pre-readiness/backlogged events cannot overwrite the fresh view.
                        let current = tokio::select! {
                            biased;
                            result = session.changed() => {
                                if result.is_err() { break; }
                                continue;
                            },
                            current = controller.snapshot() => {
                                let Some(current) = current else { break; };
                                current
                            }
                        };
                        let fence = session.borrow();
                        if *fence != scope || session.has_changed().unwrap_or(true) {
                            continue;
                        }
                        snapshot.track = current.track.as_ref().map(|i| track(&i.track));
                        snapshot.queue = queue(&current.queue);
                        duration = snapshot
                            .track
                            .as_ref()
                            .and_then(|t| t.duration_s)
                            .unwrap_or(0) as f64;
                        events = current.events;
                        target.snapshot(snapshot.clone());
                        target.set_ready(*visible.borrow());
                    }
                    refresh = false;
                }
                tokio::select! {
                    biased;
                    result = session.changed() => {
                        if result.is_err() { break; }
                        refresh = true;
                    },
                    result = visible.changed() => {
                        if result.is_err() { break; }
                        target.set_ready(scope.is_some() && *visible.borrow_and_update());
                    },
                    event = events.recv() => {
                        let event = match event {
                            Ok(e) => e,
                            Err(broadcast::error::RecvError::Lagged(_)) => {
                                refresh = true; continue;
                            },
                            Err(_) => break,
                        };
                        let fence = session.borrow();
                        if scope.is_none() || *fence != scope || session.has_changed().unwrap_or(true) { continue; }
                        let snapshot_changed = matches!(&event, PlaybackEvent::TrackChanged(_) | PlaybackEvent::QueueChanged(_));
                        let notification = match event {
                            PlaybackEvent::TrackChanged(item) => {
                                snapshot.track = item.as_ref().map(|i| track(&i.track));
                                duration = snapshot.track.as_ref().and_then(|t| t.duration_s).unwrap_or(0) as f64;
                                Some(Event { capability: Capability::Track, method: "track.changed", params: serde_json::json!(snapshot.track) })
                            },
                            PlaybackEvent::QueueChanged(view) => {
                                snapshot.queue = queue(&view);
                                None
                            },
                            PlaybackEvent::State(state) => {
                                let state = match state { PlaybackStatus::Playing => "playing", PlaybackStatus::Paused => "paused",
                                    PlaybackStatus::Stopped => "stopped", _ => "buffering" };
                                Some(Event { capability: Capability::Playback, method: "playback.state", params: serde_json::json!({"state":state}) })
                            },
                            PlaybackEvent::Position { secs } if secs.is_finite() && secs >= 0. => Some(Event {
                                capability: Capability::Position, method: "playback.position", params: serde_json::json!({"position_s":secs,"duration_s":duration}),
                            }),
                            PlaybackEvent::Duration { secs } if secs.is_finite() && secs >= 0. => { duration = secs; None },
                            _ => None,
                        };
                        if snapshot_changed { target.snapshot(snapshot.clone()); }
                        if let Some(event) = notification { target.event(event); }
                    }
                }
            }
        });
        Arc::new(Self {
            host,
            root,
            shown,
            tasks: Mutex::new(vec![task]),
        })
    }
    pub fn window_shown(&self) {
        self.shown.send_replace(true);
    }
    pub async fn finish(&self) {
        for task in self.tasks.lock().unwrap().drain(..) {
            task.abort();
        }
        self.host.finish().await;
    }
}
impl Drop for Extensions {
    fn drop(&mut self) {
        for task in self.tasks.get_mut().unwrap().drain(..) {
            task.abort();
        }
    }
}
impl ExtensionsPort for Extensions {
    fn view_error(&self, id: &str) {
        if !self
            .host
            .state()
            .borrow()
            .rows
            .iter()
            .any(|r| r.id == id && r.status.starts_with("Failed:"))
        {
            return;
        }
        let root = self.root.with_file_name("extensions-data");
        let id = id.to_owned();
        tokio::task::spawn_blocking(move || {
            if let Some(path) = error_file(&root, &id)
                && let Some(system) = std::env::var_os("SystemRoot")
            {
                use std::os::windows::process::CommandExt;
                let _ =
                    std::process::Command::new(PathBuf::from(system).join("System32/notepad.exe"))
                        .arg(path)
                        .creation_flags(0x08000000)
                        .spawn();
            }
        });
    }
    fn action(&self, action: Action) -> bool {
        self.host.action(action)
    }
    fn state(&self) -> watch::Receiver<State> {
        self.host.state()
    }
    fn open_folder(&self) {
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || {
            if std::fs::create_dir_all(&root).is_err()
                || ytm_extensions::manifest::no_reparse(&root).is_err()
            {
                return;
            }
            if let Ok(system) = std::env::var("SystemRoot") {
                use std::os::windows::process::CommandExt;
                let _ = std::process::Command::new(PathBuf::from(system).join("explorer.exe"))
                    .arg(root)
                    .creation_flags(0x08000000)
                    .spawn();
            }
        });
    }
}

fn error_file(root: &std::path::Path, id: &str) -> Option<PathBuf> {
    use ytm_extensions::manifest::{no_reparse, valid_id};
    if !valid_id(id) {
        return None;
    }
    let own = root.join(id);
    let path = own.join("last-error.txt");
    if [root, own.as_path(), path.as_path()]
        .into_iter()
        .all(|p| no_reparse(p).is_ok())
        && path.is_file()
    {
        Some(path)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn error_file_requires_an_id_and_a_regular_file_inside_its_data_folder() {
        let fixtures =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/extension-fixtures");
        std::fs::create_dir_all(&fixtures).unwrap();
        let dir = tempfile::tempdir_in(fixtures).unwrap();
        let own = dir.path().join("fake-ext");
        std::fs::create_dir(&own).unwrap();
        assert!(error_file(dir.path(), "fake-ext").is_none());
        let path = own.join("last-error.txt");
        std::fs::write(&path, "synthetic child output").unwrap();
        assert_eq!(error_file(dir.path(), "fake-ext"), Some(path.clone()));
        for id in ["../fake-ext", "..", "C:\\fake-ext", "fake-ext/other"] {
            assert!(error_file(dir.path(), id).is_none());
        }
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(error_file(dir.path(), "fake-ext").is_none());
    }
    struct FakeMetadata;
    impl Metadata for FakeMetadata {
        fn track(&self, id: &str) -> Job<'_, Result<Track, ()>> {
            let id = id.to_owned();
            Box::pin(async move {
                Ok(Track {
                    video_id: id,
                    title: "Synthetic".into(),
                    artists: vec![],
                    album: None,
                    duration_s: Some(10),
                    thumbnail: Some("https://fake.invalid/private".into()),
                })
            })
        }
    }
    #[tokio::test]
    async fn extension_commands_map_to_local_player_commands_only() {
        let (session, scope) = watch::channel(Some(1));
        let sent = Arc::new(Mutex::new(Vec::new()));
        let output = sent.clone();
        let backend = Commands {
            metadata: FakeMetadata,
            session: scope,
            send: Box::new(move |c| {
                output.lock().unwrap().push(format!("{c:?}"));
                true
            }),
        };
        for c in [
            protocol::Command::Play,
            protocol::Command::Pause,
            protocol::Command::Next,
            protocol::Command::Previous,
            protocol::Command::Seek(3.),
        ] {
            backend.command(c).await.unwrap();
        }
        assert_eq!(
            *sent.lock().unwrap(),
            [
                "SetPaused(false)",
                "SetPaused(true)",
                "Next",
                "Previous",
                "Seek(3.0)"
            ]
        );
        for next in [false, true] {
            backend
                .command(protocol::Command::Add {
                    video_ids: vec!["fake_ID-001".into()],
                    next,
                })
                .await
                .unwrap();
            assert!(sent.lock().unwrap().last().unwrap().starts_with(if next {
                "PlayNext("
            } else {
                "Add("
            }));
        }
        let count = sent.lock().unwrap().len();
        assert!(
            backend
                .command(protocol::Command::Add {
                    video_ids: vec!["bad".into()],
                    next: false
                })
                .await
                .is_err()
        );
        session.send_replace(None);
        assert!(backend.command(protocol::Command::Play).await.is_err());
        assert_eq!(sent.lock().unwrap().len(), count);
    }
    #[test]
    fn metadata_projection_omits_ids_urls_and_private_fields() {
        let input = Track {
            video_id: "fake_ID-001".into(),
            title: "Synthetic".into(),
            artists: vec![ytm_core::models::ArtistRef {
                name: "Artist".into(),
                id: Some("fake-private-artist".into()),
            }],
            album: Some(ytm_core::models::AlbumRef {
                name: "Album".into(),
                id: Some("fake-private-album".into()),
            }),
            duration_s: Some(1),
            thumbnail: Some("https://fake.invalid/private".into()),
        };
        let json = serde_json::to_value(track(&input)).unwrap();
        assert_eq!(json.as_object().unwrap().len(), 5);
        assert_eq!(json["artists"], serde_json::json!(["Artist"]));
        assert_eq!(json["album"], "Album");
        assert!(!json.to_string().contains("private"));
        assert!(!json.to_string().contains("https"));
    }
    struct Gated {
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    }
    impl Metadata for Gated {
        fn track(&self, id: &str) -> Job<'_, Result<Track, ()>> {
            let id = id.to_owned();
            Box::pin(async move {
                self.entered.notify_one();
                self.release.notified().await;
                FakeMetadata.track(&id).await
            })
        }
    }
    #[tokio::test]
    async fn late_metadata_after_session_change_cannot_change_queue() {
        let (session, scope) = watch::channel(Some(1));
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let backend = Arc::new(Commands {
            metadata: Gated {
                entered: entered.clone(),
                release: release.clone(),
            },
            session: scope,
            send: Box::new(|_| panic!("late command")),
        });
        let task = tokio::spawn(async move {
            backend
                .command(protocol::Command::Add {
                    video_ids: vec!["fake_ID-001".into()],
                    next: false,
                })
                .await
        });
        entered.notified().await;
        session.send_replace(Some(2));
        release.notify_one();
        assert!(task.await.unwrap().is_err());
    }
}
