// Real controller, SQLite persistence and VM queue contracts preserved from the Slint fixture.
use crate::vm::model::tests::{FakeUi, dj_actor, track};
use crate::vm::model::{UiCommand, UiUpdate, dj_model};
use crate::vm::ports::PlayerPort;
use std::sync::atomic::AtomicI64;
use std::sync::{Arc, atomic::Ordering};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc};
use ytm_core::models::Track;
use ytm_core::{db::Db, models::ResolvedStream};
use ytm_player::{AudioDevice, Command, PlaybackEvent};
use ytm_player::{ControllerHandle, DbQueueStore, Engine, QueueStore, QueueView};

struct Audio {
    events: broadcast::Sender<ytm_player::PlayerEvent>,
    ids: AtomicI64,
}
impl Audio {
    fn id(&self) -> i64 {
        self.ids.fetch_add(1, Ordering::SeqCst) + 1
    }
}
impl Engine for Audio {
    fn subscribe(&self) -> broadcast::Receiver<ytm_player::PlayerEvent> {
        self.events.subscribe()
    }
    fn load(&self, _: &ResolvedStream, _: f64, _: bool) -> Result<i64, String> {
        let id = self.id();
        self.events
            .send(ytm_player::PlayerEvent::TrackStarted { entry_id: id })
            .unwrap();
        Ok(id)
    }
    fn set_next(&self, _: &ResolvedStream) -> Result<i64, String> {
        Ok(self.id())
    }
    fn clear_next(&self) -> Result<(), String> {
        Ok(())
    }
    fn set_paused(&self, _: bool) -> Result<(), String> {
        Ok(())
    }
    fn seek(&self, _: f64) -> Result<(), String> {
        Ok(())
    }
    fn stop(&self) -> Result<(), String> {
        Ok(())
    }
}
struct Offline;
impl ytm_player::Streams for Offline {
    async fn resolve(&self, _: &str) -> Result<ResolvedStream, ytm_stream::ResolveError> {
        Ok(ResolvedStream {
            url: "https://fake.invalid/audio".into(),
            itag: 1,
            mime: "audio/webm".into(),
            codec: None,
            bitrate: None,
            expires_at: None,
            loudness_db: None,
            duration_s: Some(180.),
            headers: Default::default(),
            source: Default::default(),
        })
    }
    async fn recover(&self, id: &str) -> Result<ResolvedStream, ytm_stream::ResolveError> {
        self.resolve(id).await
    }
}
impl ytm_player::Radio for Offline {
    async fn up_next(&self, _: &str) -> Result<Vec<Track>, String> {
        Ok(vec![])
    }
}
impl ytm_player::History for Offline {
    async fn report(&self, _: &str, _: ytm_core::models::HistoryReport) {}
}
struct RealPlayer(ControllerHandle);
impl PlayerPort for RealPlayer {
    fn send(&self, command: Command) {
        self.0.send(command);
    }
    fn subscribe(&self) -> broadcast::Receiver<PlaybackEvent> {
        self.0.subscribe()
    }
    fn set_volume(&self, _: f64) {}
    fn set_mute(&self, _: bool) {}
    fn set_normalization(&self, _: bool) {}
    fn set_audio_studio(&self, _: ytm_player::StudioSettings) {}
    fn audio_studio_failed(&self) -> bool {
        false
    }
    fn audio_devices(&self) -> Vec<AudioDevice> {
        vec![]
    }
    fn set_audio_device(&self, _: &str) -> bool {
        true
    }
}

struct Session {
    controller: ControllerHandle,
    events: broadcast::Receiver<PlaybackEvent>,
    queue: Option<QueueView>,
    ui: Arc<FakeUi>,
    commands: mpsc::UnboundedSender<UiCommand>,
    actor: tokio::task::JoinHandle<()>,
    store: Arc<DbQueueStore>,
}
impl Session {
    fn new(path: &std::path::Path) -> Self {
        let store = Arc::new(DbQueueStore::new(Arc::new(Db::open(path).unwrap())));
        let controller = ytm_player::spawn_controller(ytm_player::Deps {
            engine: Arc::new(Audio {
                events: broadcast::channel(64).0,
                ids: AtomicI64::new(0),
            }),
            streams: Arc::new(Offline),
            radio: Arc::new(Offline),
            history: Arc::new(Offline),
            store: store.clone(),
            play_log: Arc::new(()),
            seed: 9,
            shuffle_mode: ytm_player::ShuffleMode::Balanced,
            autoplay: true,
        });
        let events = controller.subscribe();
        let (actor, commands, ui) = dj_actor(Arc::new(RealPlayer(controller.clone())));
        let actor = tokio::spawn(actor);
        Self {
            controller,
            events,
            queue: None,
            ui,
            commands,
            actor,
            store,
        }
    }
    fn drain(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            if let PlaybackEvent::QueueChanged(q) = event {
                self.queue = Some(q);
            }
        }
    }
    fn dj(&self) -> Option<dj_model::View> {
        self.ui.all().into_iter().rev().find_map(|u| match u {
            UiUpdate::Dj(v) => Some(v),
            _ => None,
        })
    }
    async fn until(&mut self, label: &str, predicate: impl Fn(&Self) -> bool) {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                self.drain();
                if predicate(self) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "timed out: {label}; queue={:?}; dj={:?}",
                self.queue,
                self.dj()
            )
        });
    }
    fn queue_open(&self) -> bool {
        self.ui
            .all()
            .into_iter()
            .rev()
            .find_map(|update| match update {
                UiUpdate::QueueOpen(open) => Some(open),
                _ => None,
            })
            .unwrap_or(false)
    }
    fn assert_panel(&self) {
        let q = self.queue.as_ref().unwrap();
        let from = q.current.map_or(0, |i| i + 1);
        let expected = &q.items[from..];
        let panel = self
            .ui
            .all()
            .into_iter()
            .rev()
            .find_map(|update| match update {
                UiUpdate::Queue { rows, .. } => Some(rows),
                _ => None,
            })
            .expect("the VM must publish the controller's upcoming queue");
        assert_eq!(panel.len(), expected.len());
        for (index, (row, item)) in panel.iter().zip(expected).enumerate() {
            assert_eq!(
                row.title, item.track.title,
                "panel row {index} differs from controller"
            );
            assert_eq!(row.subtitle, item.track.artist_line());
            assert_eq!(row.thumbnail, item.track.thumbnail);
            assert_eq!(row.suggested, item.suggested);
            assert_eq!(row.dj, item.dj);
            assert_eq!(row.duration_s, item.track.duration_s);
            assert_eq!(row.current, q.current == Some(from + index));
        }
    }
    fn action(&self, action: &str) {
        self.commands
            .send(UiCommand::Dj(action.into(), 0, self.dj().unwrap().revision))
            .unwrap();
    }
    async fn close(self) {
        // Dropping the command sender finishes the actor without an explicit DJ Stop.
        drop(self.commands);
        tokio::time::timeout(Duration::from_secs(5), self.actor)
            .await
            .unwrap()
            .unwrap();
        self.controller.shutdown().await;
    }
}

async fn scenario(prefix: usize) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("queue.db");
    let mut session = Session::new(&path);
    session.until("startup", |s| s.dj().is_some()).await;
    session.controller.send(Command::PlayNow {
        tracks: (0..prefix + 30)
            .map(|i| track(&format!("user{i:07}")))
            .collect(),
        start: prefix,
        start_secs: 0.,
    });
    session
        .until("initial queue", |s| {
            s.queue
                .as_ref()
                .is_some_and(|q| q.items.len() == prefix + 30)
        })
        .await;
    session
        .commands
        .send(UiCommand::NavKey("dj".into()))
        .unwrap();
    session
        .until("preview", |s| {
            s.dj()
                .is_some_and(|v| v.ready && !v.busy && !v.preview.is_empty())
        })
        .await;
    session.commands.send(UiCommand::ToggleQueue).unwrap();
    session.until("panel opened", |s| s.queue_open()).await;
    session.assert_panel();
    session.action("toggle");
    session
        .until("top-up", |s| {
            s.queue
                .as_ref()
                .is_some_and(|q| q.items.len() == prefix + 40)
                && s.dj()
                    .is_some_and(|v| v.on && !v.busy && v.status.contains("29 queued songs"))
        })
        .await;
    session.assert_panel();
    session.action("play-now");
    session
        .until("takeover", |s| {
            s.queue.as_ref().is_some_and(|q| {
                q.items.len() == prefix + 31 && q.items[prefix + 1..].iter().all(|i| i.dj)
            }) && s.dj().is_some_and(|v| v.on && !v.busy && !v.play_now)
        })
        .await;
    session.assert_panel();
    session.commands.send(UiCommand::Next).unwrap();
    session
        .until("next DJ pick", |s| {
            s.queue
                .as_ref()
                .is_some_and(|q| q.current == Some(prefix + 1))
        })
        .await;
    let expected = session.queue.clone().unwrap();
    session.commands.send(UiCommand::ToggleQueue).unwrap();
    session.until("panel hidden", |s| !s.queue_open()).await;
    session.commands.send(UiCommand::ToggleQueue).unwrap();
    session.until("panel reopened", |s| s.queue_open()).await;
    session.assert_panel();
    session
        .until("debounced persistence before close", |s| {
            s.store
                .load()
                .is_some_and(|snap| snap.items == expected.items)
        })
        .await;
    session.close().await;
    let mut session = Session::new(&path);
    session
        .until("restored queue", |s| {
            s.queue
                .as_ref()
                .is_some_and(|q| q.items.len() == expected.items.len())
        })
        .await;
    assert_eq!(
        session
            .queue
            .as_ref()
            .unwrap()
            .items
            .iter()
            .map(|i| i.dj)
            .collect::<Vec<_>>(),
        expected.items.iter().map(|i| i.dj).collect::<Vec<_>>(),
        "normal app shutdown must preserve saved DJ origins"
    );
    assert_eq!(session.queue.as_ref(), Some(&expected));
    session.commands.send(UiCommand::ToggleQueue).unwrap();
    session
        .until("restored panel opened", |s| s.queue_open())
        .await;
    session.assert_panel();
    session
        .commands
        .send(UiCommand::NavKey("dj".into()))
        .unwrap();
    session
        .until("restored DJ preview", |s| {
            s.dj().is_some_and(|v| v.ready && !v.busy)
        })
        .await;
    session.action("toggle");
    session
        .until("restarted DJ", |s| s.dj().is_some_and(|v| v.on && !v.busy))
        .await;
    assert!(
        !session.dj().unwrap().status.contains("queued songs"),
        "saved DJ picks must not become user backlog"
    );
    assert_eq!(session.queue.as_ref(), Some(&expected));
    session.action("toggle");
    session
        .until("explicit Stop", |s| {
            s.dj().is_some_and(|v| !v.on)
                && s.queue
                    .as_ref()
                    .is_some_and(|q| q.items.iter().all(|i| !i.dj))
        })
        .await;
    let mut ordinary = expected;
    ordinary.items.iter_mut().for_each(|i| i.dj = false);
    assert_eq!(
        session.queue.as_ref(),
        Some(&ordinary),
        "explicit Stop still keeps ordinary queued tracks"
    );
    session.close().await;
}

#[tokio::test]
async fn timed_dj_plays_only_the_preview_and_never_tops_up_after_advancing() {
    let dir = tempfile::tempdir().unwrap();
    let mut session = Session::new(&dir.path().join("timed.db"));
    session
        .commands
        .send(UiCommand::NavKey("dj".into()))
        .unwrap();
    session
        .until("preview", |s| s.dj().is_some_and(|v| v.ready && !v.busy))
        .await;
    session.action("lock");
    session
        .until("locked", |s| s.dj().is_some_and(|v| !v.busy && v.locked[0]))
        .await;
    let locked = session.dj().unwrap().preview[0].track.clone();
    session
        .commands
        .send(UiCommand::Dj(
            "duration".into(),
            15,
            session.dj().unwrap().revision,
        ))
        .unwrap();
    session
        .until("timed preview", |s| {
            s.dj().is_some_and(|v| v.minutes == 15 && !v.busy)
        })
        .await;
    let plan = session
        .dj()
        .unwrap()
        .preview
        .into_iter()
        .map(|p| p.track)
        .collect::<Vec<_>>();
    assert_eq!(plan.len(), 5);
    assert_eq!(plan[0], locked);
    session.action("toggle");
    for current in 0..5 {
        if current > 0 {
            session.commands.send(UiCommand::Next).unwrap();
        }
        session
            .until("timed mix playing", |s| {
                s.queue.as_ref().is_some_and(|q| q.current == Some(current))
                    && s.dj().is_some_and(|v| {
                        v.on && !v.busy && v.estimate.contains(&format!("{} already", 5 - current))
                    })
            })
            .await;
        let q = session.queue.as_ref().unwrap();
        assert!(q.items.iter().all(|i| i.dj));
        assert!(q.items.iter().map(|i| &i.track).eq(&plan));
    }
    session.close().await;
}

#[tokio::test]
async fn dj_queue_real_controller_db_vm_queue_view_restart() {
    scenario(0).await;
}

#[tokio::test]
async fn dj_queue_panel_shows_upcoming_after_takeover_with_played_prefix() {
    scenario(12).await;
}
