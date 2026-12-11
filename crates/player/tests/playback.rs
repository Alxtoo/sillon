use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::sync::broadcast::Receiver;
use ytm_core::models::{ResolvedStream, StreamSourceKind};
use ytm_player::{EndReason, PlaybackState, Player, PlayerConfig, PlayerEvent};

fn libmpv() -> PathBuf {
    let path = std::env::var_os("YTM_LIBMPV")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../vendor/mpv/libmpv-2.dll")
        });
    assert!(
        path.exists(),
        "libmpv not found at {}; run tools/fetch-deps.ps1",
        path.display()
    );
    path
}

fn write_sine_wav(path: &Path, secs: f32) {
    let rate = 44_100u32;
    let n = (rate as f32 * secs) as u32;
    let mut data = Vec::with_capacity(n as usize * 2);
    for i in 0..n {
        let s = ((i as f32 / rate as f32) * 440.0 * std::f32::consts::TAU).sin();
        data.extend_from_slice(&((s * 8_000.0) as i16).to_le_bytes());
    }
    let mut f = Vec::new();
    f.extend_from_slice(b"RIFF");
    f.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    f.extend_from_slice(b"WAVEfmt ");
    f.extend_from_slice(&16u32.to_le_bytes());
    f.extend_from_slice(&1u16.to_le_bytes());
    f.extend_from_slice(&1u16.to_le_bytes());
    f.extend_from_slice(&rate.to_le_bytes());
    f.extend_from_slice(&(rate * 2).to_le_bytes());
    f.extend_from_slice(&2u16.to_le_bytes());
    f.extend_from_slice(&16u16.to_le_bytes());
    f.extend_from_slice(b"data");
    f.extend_from_slice(&(data.len() as u32).to_le_bytes());
    f.extend_from_slice(&data);
    std::fs::write(path, f).unwrap();
}

fn local(path: &Path) -> ResolvedStream {
    ResolvedStream {
        url: path.to_string_lossy().into_owned(),
        itag: 0,
        mime: "audio/wav".into(),
        codec: None,
        bitrate: None,
        expires_at: None,
        loudness_db: None,
        duration_s: None,
        headers: Default::default(),
        source: StreamSourceKind::Bridge,
    }
}

fn player() -> Player {
    Player::start(PlayerConfig {
        libmpv: libmpv(),
        audio_output: Some("null".into()),
        normalization: true,
    })
    .unwrap()
}

#[test]
fn missing_libmpv_reports_runtime_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let error = match Player::start(PlayerConfig {
        libmpv: dir.path().join("libmpv-2.dll"),
        audio_output: Some("null".into()),
        normalization: false,
    }) {
        Ok(_) => panic!("a missing DLL must fail to load"),
        Err(error) => error,
    };
    assert!(matches!(error, ytm_player::MpvError::Load(_)));
    let message = error.to_string();
    println!("{message}");
    assert!(message.contains("libmpv-2.dll"));
    assert!(message.contains("vulkan-1.dll"));
    assert!(message.contains("graphics driver"));
    assert!(message.contains("extract"));
}

#[test]
fn audio_devices_include_auto_and_selection_round_trips() {
    let player = player();
    let mut events = player.subscribe();
    let devices = player.audio_devices().unwrap();
    assert!(devices.iter().any(|d| d.name == "auto"), "{devices:?}");
    player.set_audio_device("auto").unwrap();
    drop(player);
    loop {
        match events.try_recv() {
            Ok(_) => {}
            Err(tokio::sync::broadcast::error::TryRecvError::Closed) => break,
            Err(error) => panic!("drop returned before device-monitor shutdown: {error}"),
        }
    }
}

async fn until(
    rx: &mut Receiver<PlayerEvent>,
    mut pred: impl FnMut(&PlayerEvent) -> bool,
) -> Vec<PlayerEvent> {
    let mut seen = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let e = rx.recv().await.unwrap();
            let done = pred(&e);
            seen.push(e);
            if done {
                break;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out; saw {seen:?}"));
    seen
}

#[tokio::test]
async fn plays_a_file_to_the_end() {
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("a.wav");
    write_sine_wav(&wav, 1.5);
    let p = player();
    let mut rx = p.subscribe();
    p.load(&local(&wav), 0.0).unwrap();
    let seen = until(&mut rx, |e| matches!(e, PlayerEvent::Ended { .. })).await;
    assert!(
        seen.contains(&PlayerEvent::State(PlaybackState::Playing)),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .any(|e| matches!(e, PlayerEvent::Position { .. })),
        "{seen:?}"
    );
    assert!(matches!(
        seen.last(),
        Some(PlayerEvent::Ended {
            reason: EndReason::Eof,
            ..
        })
    ));
}

#[tokio::test]
async fn pause_and_seek() {
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("b.wav");
    write_sine_wav(&wav, 4.0);
    let p = player();
    let mut rx = p.subscribe();
    p.load(&local(&wav), 0.0).unwrap();
    until(&mut rx, |e| {
        *e == PlayerEvent::State(PlaybackState::Playing)
    })
    .await;
    p.set_paused(true).unwrap();
    until(&mut rx, |e| *e == PlayerEvent::State(PlaybackState::Paused)).await;
    p.seek(3.0).unwrap();
    // Seeked can precede the position update; allow one 250 ms position cadence.
    let seek_window = 2.75..=3.25;
    until(
        &mut rx,
        |e| matches!(e, PlayerEvent::Position { secs } if seek_window.contains(secs)),
    )
    .await;
    let pos = p.position().unwrap();
    assert!(seek_window.contains(&pos), "position {pos}");
}

#[tokio::test]
async fn start_offset_is_applied() {
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("c.wav");
    write_sine_wav(&wav, 3.0);
    let p = player();
    let mut rx = p.subscribe();
    let mut stream = local(&wav);
    stream.loudness_db = Some(4.5);
    stream.headers.insert(
        "User-Agent".into(),
        "Mozilla/5.0 (KHTML, like Gecko) Chrome/130".into(),
    );
    stream
        .headers
        .insert("Referer".into(), "https://music.youtube.com/".into());
    p.load(&stream, 1.5).unwrap();
    let seen = until(&mut rx, |e| matches!(e, PlayerEvent::Position { .. })).await;
    let Some(PlayerEvent::Position { secs }) = seen.last() else {
        unreachable!()
    };
    assert!(*secs >= 1.4, "first position {secs}");
}

#[tokio::test]
async fn missing_file_reports_an_error() {
    let p = player();
    let mut rx = p.subscribe();
    p.load(&local(Path::new("C:/definitely/missing.wav")), 0.0)
        .unwrap();
    let seen = until(&mut rx, |e| matches!(e, PlayerEvent::Ended { .. })).await;
    assert!(
        matches!(
            seen.last(),
            Some(PlayerEvent::Ended {
                reason: EndReason::Error(_),
                ..
            })
        ),
        "{seen:?}"
    );
}

#[tokio::test]
async fn volume_toggle_stop_and_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("controls.wav");
    write_sine_wav(&wav, 4.0);
    let p = player();
    let mut rx = p.subscribe();
    p.load(&local(&wav), 0.0).unwrap();
    until(&mut rx, |e| {
        *e == PlayerEvent::State(PlaybackState::Playing)
    })
    .await;
    p.toggle_pause().unwrap();
    until(&mut rx, |e| *e == PlayerEvent::State(PlaybackState::Paused)).await;
    p.set_volume(-10.0).unwrap();
    until(&mut rx, |e| *e == PlayerEvent::Volume(0.0)).await;
    p.set_volume(110.0).unwrap();
    until(&mut rx, |e| *e == PlayerEvent::Volume(100.0)).await;
    p.set_mute(true).unwrap();
    until(&mut rx, |e| *e == PlayerEvent::Mute(true)).await;
    p.set_mute(false).unwrap();
    until(&mut rx, |e| *e == PlayerEvent::Mute(false)).await;
    p.stop().unwrap();
    until(&mut rx, |e| {
        matches!(
            e,
            PlayerEvent::Ended {
                reason: EndReason::Stopped,
                ..
            }
        )
    })
    .await;
    until(&mut rx, |e| *e == PlayerEvent::State(PlaybackState::Idle)).await;
    drop(p);
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match rx.recv().await {
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                Err(e) => panic!("unexpected receive error: {e}"),
                Ok(_) => {}
            }
        }
    })
    .await
    .expect("event thread did not shut down");
}

#[tokio::test]
async fn appended_entry_plays_gaplessly() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a.wav"), dir.path().join("b.wav"));
    write_sine_wav(&a, 1.0);
    write_sine_wav(&b, 1.0);
    let p = player();
    let mut rx = p.subscribe();
    let a_id = p.load(&local(&a), 0.0).unwrap();
    let b_id = p.set_next(&local(&b)).unwrap();
    assert_ne!(a_id, b_id);
    let seen = until(
        &mut rx,
        |e| matches!(e, PlayerEvent::TrackStarted { entry_id } if *entry_id == b_id),
    )
    .await;
    let end = seen
        .iter()
        .position(|e| {
            *e == PlayerEvent::Ended {
                reason: EndReason::Eof,
                entry_id: a_id,
            }
        })
        .unwrap_or_else(|| panic!("a should end with EOF: {seen:?}"));
    assert!(
        !seen[end..].contains(&PlayerEvent::State(PlaybackState::Idle)),
        "no idle gap between tracks: {seen:?}"
    );
    let seen = until(&mut rx, |e| matches!(e, PlayerEvent::Ended { .. })).await;
    assert_eq!(
        seen.last(),
        Some(&PlayerEvent::Ended {
            reason: EndReason::Eof,
            entry_id: b_id
        })
    );
}

#[tokio::test]
async fn set_next_replaces_the_previous_next() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, c) = (
        dir.path().join("a.wav"),
        dir.path().join("b.wav"),
        dir.path().join("c.wav"),
    );
    write_sine_wav(&a, 1.0);
    write_sine_wav(&b, 1.0);
    write_sine_wav(&c, 1.0);
    let p = player();
    let mut rx = p.subscribe();
    p.load(&local(&a), 0.0).unwrap();
    let b_id = p.set_next(&local(&b)).unwrap();
    let c_id = p.set_next(&local(&c)).unwrap();
    let seen = until(
        &mut rx,
        |e| matches!(e, PlayerEvent::TrackStarted { entry_id } if *entry_id == c_id),
    )
    .await;
    assert!(
        !seen.contains(&PlayerEvent::TrackStarted { entry_id: b_id }),
        "{seen:?}"
    );
}

#[tokio::test]
async fn clear_next_stops_after_the_current_entry() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a.wav"), dir.path().join("b.wav"));
    write_sine_wav(&a, 1.0);
    write_sine_wav(&b, 1.0);
    let p = player();
    let mut rx = p.subscribe();
    let a_id = p.load(&local(&a), 0.0).unwrap();
    let b_id = p.set_next(&local(&b)).unwrap();
    p.clear_next().unwrap();
    let seen = until(
        &mut rx,
        |e| matches!(e, PlayerEvent::Ended { entry_id, .. } if *entry_id == a_id),
    )
    .await;
    assert!(
        seen.contains(&PlayerEvent::Ended {
            entry_id: a_id,
            reason: EndReason::Eof
        }),
        "{seen:?}"
    );
    assert!(
        !seen.contains(&PlayerEvent::TrackStarted { entry_id: b_id }),
        "{seen:?}"
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Ok(event) = tokio::time::timeout(Duration::from_millis(1500), rx.recv()).await {
            let event = event.expect("event channel must remain open without lag");
            assert_ne!(
                event,
                PlayerEvent::TrackStarted { entry_id: b_id },
                "b must not start"
            );
        }
    })
    .await
    .expect("player did not become quiet after A ended");
}

#[tokio::test]
async fn engine_trait_loads_paused() {
    use ytm_player::Engine;
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("a.wav");
    write_sine_wav(&wav, 2.0);
    let p = player();
    let mut rx = p.subscribe();
    Engine::load(&p, &local(&wav), 0.0, true).unwrap();
    until(&mut rx, |e| *e == PlayerEvent::State(PlaybackState::Paused)).await;
    Engine::set_paused(&p, false).unwrap();
    until(&mut rx, |e| {
        *e == PlayerEvent::State(PlaybackState::Playing)
    })
    .await;
}

#[tokio::test]
async fn controller_plays_two_local_files_gaplessly() {
    use std::sync::{Arc, Mutex};
    use ytm_core::models::{HistoryReport, Track};
    use ytm_player::{
        Command, Deps, Engine, History, PlaybackEvent, QueueSnapshot, QueueStore, Radio, Streams,
        spawn_controller,
    };
    use ytm_stream::ResolveError;

    // Observe controller calls while every operation still reaches the real Player adapter.
    struct ObservedPlayer {
        player: Player,
        loads: Mutex<Vec<String>>,
        appended: Mutex<Vec<(String, i64)>>,
    }
    impl Engine for ObservedPlayer {
        fn subscribe(&self) -> Receiver<PlayerEvent> {
            self.player.subscribe()
        }
        fn load(&self, s: &ResolvedStream, start: f64, paused: bool) -> Result<i64, String> {
            self.loads.lock().unwrap().push(s.url.clone());
            Engine::load(&self.player, s, start, paused)
        }
        fn set_next(&self, s: &ResolvedStream) -> Result<i64, String> {
            let id = Engine::set_next(&self.player, s)?;
            self.appended.lock().unwrap().push((s.url.clone(), id));
            Ok(id)
        }
        fn clear_next(&self) -> Result<(), String> {
            Engine::clear_next(&self.player)
        }
        fn set_paused(&self, paused: bool) -> Result<(), String> {
            Engine::set_paused(&self.player, paused)
        }
        fn seek(&self, secs: f64) -> Result<(), String> {
            Engine::seek(&self.player, secs)
        }
        fn stop(&self) -> Result<(), String> {
            Engine::stop(&self.player)
        }
    }
    struct LocalStreams(PathBuf);
    impl Streams for LocalStreams {
        async fn resolve(&self, id: &str) -> Result<ResolvedStream, ResolveError> {
            Ok(local(&self.0.join(format!("{id}.wav"))))
        }
        async fn recover(&self, _: &str) -> Result<ResolvedStream, ResolveError> {
            panic!("local playback must not require recovery")
        }
    }
    struct Noop;
    impl Radio for Noop {
        async fn up_next(&self, _: &str) -> Result<Vec<Track>, String> {
            Ok(vec![])
        }
    }
    impl History for Noop {
        async fn report(&self, _: &str, _: HistoryReport) {}
    }
    impl QueueStore for Noop {
        fn load(&self) -> Option<QueueSnapshot> {
            None
        }
        fn save(&self, _: &QueueSnapshot) {}
    }
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.wav");
    let b = dir.path().join("b.wav");
    write_sine_wav(&a, 2.0);
    write_sine_wav(&b, 2.0);
    let engine = Arc::new(ObservedPlayer {
        player: player(),
        loads: Mutex::default(),
        appended: Mutex::default(),
    });
    let mut raw = engine.subscribe();
    let ctl = spawn_controller(Deps {
        play_log: Arc::new(()),
        engine: engine.clone(),
        streams: Arc::new(LocalStreams(dir.path().into())),
        radio: Arc::new(Noop),
        history: Arc::new(Noop),
        store: Arc::new(Noop),
        seed: 1,
        shuffle_mode: ytm_player::ShuffleMode::Random,
        autoplay: false,
    });
    let mut events = ctl.subscribe();
    let tracks = ["a", "b"]
        .into_iter()
        .map(|id| Track {
            video_id: id.into(),
            title: id.into(),
            artists: vec![],
            album: None,
            duration_s: Some(2),
            thumbnail: None,
        })
        .collect();
    ctl.send(Command::PlayNow {
        tracks,
        start: 0,
        start_secs: 0.0,
    });
    let changed = tokio::time::timeout(Duration::from_secs(10), async {
        let mut changed = Vec::new();
        loop {
            if let PlaybackEvent::TrackChanged(Some(item)) = events.recv().await.unwrap() {
                changed.push(item.track.video_id.clone());
                if item.track.video_id == "b" {
                    break;
                }
            }
        }
        changed
    })
    .await;
    ctl.sync().await;
    let mut seen = Vec::new();
    while let Ok(event) = raw.try_recv() {
        seen.push(event);
    }
    ctl.shutdown().await;
    assert_eq!(changed.unwrap(), ["a", "b"]);
    assert_eq!(
        *engine.loads.lock().unwrap(),
        [a.to_string_lossy().into_owned()]
    );
    let appended = engine.appended.lock().unwrap();
    assert_eq!(appended.len(), 1);
    assert_eq!(appended[0].0, b.to_string_lossy());
    let eof = seen
        .iter()
        .position(|e| {
            matches!(
                e,
                PlayerEvent::Ended {
                    reason: EndReason::Eof,
                    ..
                }
            )
        })
        .expect("first track EOF");
    assert!(seen[eof..].contains(&PlayerEvent::TrackStarted {
        entry_id: appended[0].1
    }));
    assert!(
        !seen[eof..].contains(&PlayerEvent::State(PlaybackState::Idle)),
        "no idle gap: {seen:?}"
    );
}
