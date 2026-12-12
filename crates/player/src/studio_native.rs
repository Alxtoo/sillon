//! Synthetic libmpv checks: local generated PCM, ao=null, no application services.
use super::*;
use std::time::Duration;

fn sine(path: &std::path::Path) {
    let rate = 48_000u32;
    let count = rate * 60;
    let mut wav = Vec::with_capacity(count as usize * 2 + 44);
    wav.extend(b"RIFF");
    wav.extend((36 + count * 2).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(rate.to_le_bytes());
    wav.extend((rate * 2).to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend((count * 2).to_le_bytes());
    for i in 0..count {
        let sample =
            ((i as f64 * 440. * std::f64::consts::TAU / f64::from(rate)).sin() * 8000.) as i16;
        wav.extend(sample.to_le_bytes());
    }
    std::fs::write(path, wav).unwrap();
}
fn setup() -> (tempfile::TempDir, Player, ResolvedStream) {
    setup_output("null")
}
fn setup_output(output: &str) -> (tempfile::TempDir, Player, ResolvedStream) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("SYN_sine.wav");
    sine(&path);
    let player = Player::start(PlayerConfig {
        libmpv: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../vendor/mpv/libmpv-2.dll"),
        audio_output: Some(output.into()),
        normalization: true,
    })
    .unwrap();
    let stream = ResolvedStream {
        url: path.to_string_lossy().into_owned(),
        loudness_db: Some(4.5),
        itag: 0,
        mime: "audio/wav".into(),
        codec: None,
        bitrate: None,
        expires_at: None,
        duration_s: None,
        headers: Default::default(),
        source: ytm_core::models::StreamSourceKind::Bridge,
    };
    (dir, player, stream)
}
fn until(mut pred: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !pred() {
        assert!(
            Instant::now() < deadline,
            "native audio condition timed out"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn full() -> StudioSettings {
    StudioSettings {
        enabled: true,
        preamp: 2.,
        bands: [3.; 10],
        ..Default::default()
    }
}
fn readback(player: &Player) -> String {
    player.mpv.get_string("af").unwrap()
}
fn assert_chain(player: &Player, gain: f64, studio: &StudioSettings) {
    let graph = crate::audio_filter_chain(studio).unwrap_or_default();
    let inner = graph
        .strip_prefix("lavfi=[")
        .and_then(|v| v.strip_suffix(']'))
        .unwrap_or("");
    let actual = readback(player);
    assert_eq!(player.mpv.get_f64("volume-gain").unwrap(), gain);
    assert!(
        actual.contains(inner),
        "af readback: {actual}; expected graph: {inner}"
    );
    assert_eq!(
        actual.matches("equalizer=").count(),
        if studio.enabled {
            studio.bands.iter().filter(|v| **v != 0.).count()
        } else {
            0
        }
    );
}

#[test]
fn native_session_restore_confirms_paused_after_start_without_playing() {
    use crate::{Engine, PlaybackState};
    let (_dir, p, stream) = setup();
    let mut events = p.subscribe();
    let id = Engine::load(&p, &stream, 12.5, true).unwrap();
    let mut started = false;
    until(|| {
        while let Ok(event) = events.try_recv() {
            match event {
                PlayerEvent::TrackStarted { entry_id } => started = entry_id == id,
                PlayerEvent::State(PlaybackState::Playing) => panic!("restore autoplayed"),
                PlayerEvent::State(PlaybackState::Paused) if started => return true,
                _ => {}
            }
        }
        false
    });
    until(|| p.position().is_some_and(|s| (s - 12.5).abs() < 0.1));
}

#[test]
fn native_lyric_seek_cannot_follow_a_prefetched_entry() {
    check_lyric_seek(false);
}

#[test]
fn native_lyric_seek_cannot_follow_a_same_index_replacement() {
    check_lyric_seek(true);
}

fn check_lyric_seek(replace: bool) {
    use crate::Engine;
    let (_dir, mut p, stream) = setup();
    p.set_paused(true).unwrap();
    let first = p.load(&stream, 0.).unwrap();
    until(|| p.position().is_some());
    assert!(Engine::seek_entry(&p, first, 12.5).unwrap());
    until(|| p.position().is_some_and(|s| (s - 12.5).abs() < 0.1));
    if replace {
        p.before_entry_write = Some(|p| {
            let path = p.mpv.get_string("path").unwrap();
            p.mpv.command(&["loadfile", &path, "replace"]).unwrap();
            until(|| p.position().is_some_and(|s| s < 0.1));
        });
    } else {
        p.set_next(&stream).unwrap();
        p.before_entry_write = Some(|p| {
            p.mpv.command(&["playlist-next", "force"]).unwrap();
            until(|| p.position().is_some_and(|s| s < 0.1));
        });
    }
    // Hold event delivery after the controller's last drain, while mpv keeps running.
    let delivery = p.audio.lock().unwrap();
    let applied = Engine::seek_entry(&p, first, 42.);
    drop(delivery);
    p.before_entry_write = None;
    let second = p.entry_id_at(if replace { 0 } else { 1 }).unwrap();
    assert_ne!(first, second);
    assert!(!applied.unwrap());
    assert!(!Engine::seek_entry(&p, first, 43.).unwrap());
    until(|| p.mpv.get_string("seeking").as_deref().ok() == Some("no"));
    assert!(
        p.position().unwrap() < 0.1,
        "successor at {:?}",
        p.position()
    );
    assert!(Engine::seek_entry(&p, second, 17.25).unwrap());
    until(|| p.position().is_some_and(|s| (s - 17.25).abs() < 0.1));
    p.before_entry_write = Some(|p| {
        p.stop().unwrap();
        until(|| p.position().is_none());
    });
    assert!(!Engine::seek_entry(&p, second, 44.).unwrap());
}

#[test]
fn native_fade_is_local_to_the_entry_and_preserves_eq_volume_and_mute() {
    let (_dir, p, mut stream) = setup();
    p.set_volume(37.).unwrap();
    p.set_mute(true).unwrap();
    let studio = full();
    p.set_audio_studio(studio.clone());
    let first = p.load(&stream, 0.).unwrap();
    until(|| p.position().is_some_and(|v| v > 0.1));
    p.set_fade(first, 0.1).unwrap();
    assert_chain(&p, -24.5, &studio);
    p.set_fade(first, 0.01).unwrap();
    assert_chain(&p, -44.5, &studio);
    p.set_fade(first, 1.).unwrap();
    assert_chain(&p, -4.5, &studio);
    p.set_fade(first, 0.).unwrap();
    stream.loudness_db = None;
    let second = p.load(&stream, 2.).unwrap();
    until(|| p.position().is_some_and(|v| v > 2.1));
    p.set_fade(first, 0.1).unwrap();
    assert_chain(&p, 0., &studio);
    p.set_fade(second, 0.1).unwrap();
    assert_chain(&p, -20., &studio);
    p.set_fade(second, 1.).unwrap();
    assert_chain(&p, 0., &studio);
    assert_eq!(p.audio(), (Some(37.), Some(true)));
}

#[test]
fn native_fade_cannot_cross_an_interleaved_entry_change() {
    let (_dir, mut p, mut stream) = setup();
    p.set_paused(true).unwrap();
    p.set_volume(37.).unwrap();
    p.set_mute(true).unwrap();
    p.set_audio_studio(full());
    let first = p.load(&stream, 0.).unwrap();
    until(|| p.position().is_some() && readback(&p).contains("equalizer"));
    assert_chain(&p, -4.5, &full());
    stream.loudness_db = Some(2.);
    let second = p.set_next(&stream).unwrap();
    p.before_entry_write = Some(|p| {
        p.mpv.command(&["playlist-next", "force"]).unwrap();
        until(|| p.mpv.get_f64("volume-gain").ok() == Some(-2.) && p.position().is_some());
    });
    p.set_fade(first, 0.1).unwrap();
    p.before_entry_write = None;
    assert_chain(&p, -2., &full());
    p.set_fade(second, 0.1).unwrap();
    assert_chain(&p, -22., &full());
    p.set_fade(second, 1.).unwrap();
    assert_chain(&p, -2., &full());
    assert_eq!(p.audio(), (Some(37.), Some(true)));
}

#[test]
fn native_fade_restore_cannot_cross_a_replacement_at_the_same_index() {
    let (_dir, mut p, stream) = setup();
    p.set_paused(true).unwrap();
    let first = p.load(&stream, 0.).unwrap();
    until(|| p.position().is_some());
    p.set_fade(first, 0.1).unwrap();
    assert_eq!(p.mpv.get_f64("volume-gain").unwrap(), -24.5);
    p.before_entry_write = Some(|p| {
        let path = p.mpv.get_string("path").unwrap();
        p.mpv.command(&["loadfile", &path, "replace"]).unwrap();
        until(|| p.position().is_some() && p.mpv.get_f64("volume-gain").ok() == Some(0.));
    });
    p.set_fade(first, 1.).unwrap();
    p.before_entry_write = None;
    let second = p.entry_id_at(0).unwrap();
    assert_ne!(first, second);
    assert_eq!(p.mpv.get_f64("volume-gain").unwrap(), 0.);
    p.set_fade(second, 0.1).unwrap();
    assert_eq!(p.mpv.get_f64("volume-gain").unwrap(), -20.);
    p.set_fade(second, 1.).unwrap();
    assert_eq!(p.mpv.get_f64("volume-gain").unwrap(), 0.);
}

#[test]
fn native_fade_during_a_failed_load_leaves_the_following_entry_clean() {
    let (_dir, mut p, mut stream) = setup();
    p.set_paused(true).unwrap();
    let first = p.load(&stream, 0.).unwrap();
    until(|| p.position().is_some());
    p.before_entry_write = Some(|p| {
        let mut events = p.subscribe();
        let missing = format!("{}.missing", p.mpv.get_string("path").unwrap());
        p.mpv.command(&["loadfile", &missing, "replace"]).unwrap();
        until(|| {
            while let Ok(event) = events.try_recv() {
                if matches!(
                    event,
                    PlayerEvent::Ended {
                        reason: crate::EndReason::Error(_),
                        ..
                    }
                ) {
                    return true;
                }
            }
            false
        });
    });
    p.set_fade(first, 0.1).unwrap();
    p.before_entry_write = None;
    stream.loudness_db = None;
    let next = p.load(&stream, 0.).unwrap();
    until(|| p.position().is_some());
    assert_eq!(p.mpv.get_f64("volume-gain").unwrap(), 0.);
    p.set_fade(next, 0.1).unwrap();
    assert_eq!(p.mpv.get_f64("volume-gain").unwrap(), -20.);
    p.set_fade(next, 1.).unwrap();
    assert_eq!(p.mpv.get_f64("volume-gain").unwrap(), 0.);
}

#[test]
fn native_studio_full_chain_live_normalization_bypass_and_device() {
    let (_dir, p, stream) = setup();
    let mut studio = full();
    p.set_audio_studio(studio.clone());
    p.load(&stream, 0.).unwrap();
    until(|| p.position().is_some_and(|v| v > 0.1));
    assert!(!p.audio_studio_failed());
    assert_eq!(
        p.mpv.get_string("audio-out-params/format").unwrap(),
        "float"
    );
    assert_chain(&p, -4.5, &studio);
    let before = p.position().unwrap();
    studio.bands[0] = 4.;
    p.set_audio_studio(studio.clone());
    until(|| readback(&p).contains("f=31:t=o:w=1:g=4.00"));
    assert_chain(&p, -4.5, &studio);
    assert!(p.position().unwrap() >= before - 0.05);
    // Like master's per-file normalization, the switch affects subsequent loads.
    p.set_normalization(false);
    assert_chain(&p, -4.5, &studio);
    p.load(&stream, 0.).unwrap();
    until(|| p.mpv.get_f64("volume-gain").ok() == Some(0.));
    assert_chain(&p, 0., &studio);
    p.set_audio_device("auto").unwrap();
    assert_chain(&p, 0., &studio);
    studio.enabled = false;
    p.set_audio_studio(studio.clone());
    until(|| !readback(&p).contains("equalizer"));
    p.set_normalization(true);
    p.load(&stream, 0.).unwrap();
    until(|| p.mpv.get_f64("volume-gain").ok() == Some(-4.5));
    assert_chain(&p, -4.5, &studio);
    studio.enabled = true;
    p.set_audio_studio(studio.clone());
    until(|| readback(&p).contains("equalizer"));
    let mut next = stream.clone();
    next.loudness_db = Some(8.);
    p.set_next(&next).unwrap();
    studio.bands[1] = -2.;
    p.set_audio_studio(studio.clone());
    until(|| readback(&p).contains("g=-2.00"));
    assert_chain(&p, -4.5, &studio);
    p.mpv.command(&["playlist-next", "force"]).unwrap();
    until(|| p.mpv.get_f64("volume-gain").ok() == Some(-8.) && readback(&p).contains("g=-2.00"));
    assert_chain(&p, -8., &studio);
    assert_eq!(p.audio.lock().unwrap().underruns, 0);
}

#[test]
fn native_filter_init_log_falls_back_without_retry() {
    let (_dir, p, stream) = setup();
    p.set_audio_studio(full());
    p.load(&stream, 0.).unwrap();
    until(|| p.position().is_some_and(|v| v > 0.1));
    // Parsed graph with a runtime-invalid option exercises actual lavfi initialization logging.
    let _ = p
        .mpv
        .set_property("af", "lavfi=[equalizer=f=100:t=o:w=-1:g=3]");
    until(|| p.audio_studio_failed());
    until(|| !readback(&p).contains("equalizer"));
    assert_chain(&p, -4.5, &StudioSettings::default());
    let before = p.position().unwrap();
    std::thread::sleep(Duration::from_millis(250));
    assert!(p.position().unwrap() > before);
    assert!(p.audio_studio_failed());
    assert!(!readback(&p).contains("equalizer"));
    p.load(&stream, 0.).unwrap();
    until(|| p.position().is_some_and(|v| v > 0.1));
    assert!(p.audio_studio_failed());
    assert_chain(&p, -4.5, &StudioSettings::default());
    let mut corrected = full();
    corrected.bands[0] = 4.;
    p.set_audio_studio(corrected);
    until(|| readback(&p).contains("g=4.00"));
    assert!(!p.audio_studio_failed());
}

#[test]
fn native_immediate_prefetch_and_replacement_keep_current_entry_gain() {
    let (_dir, p, stream) = setup();
    let mut events = p.subscribe();
    for loudness in [4.5, 8., 2., 0.] {
        let mut current = stream.clone();
        current.loudness_db = Some(loudness);
        let id = p.load(&current, 0.).unwrap();
        let mut next = stream.clone();
        next.loudness_db = Some(11.);
        p.set_next(&next).unwrap();
        p.set_audio_studio(full());
        // Position can still describe the previous file while replacement is pending.
        let mut started = false;
        until(|| {
            while let Ok(event) = events.try_recv() {
                if event == (PlayerEvent::TrackStarted { entry_id: id }) {
                    started = true;
                }
                if started && event == PlayerEvent::State(crate::PlaybackState::Playing) {
                    return true;
                }
            }
            false
        });
        assert_chain(&p, -loudness, &full());
        assert!(!readback(&p).contains("volume=-11.00dB"));
    }
}

#[test]
fn native_transition_during_live_apply_keeps_each_files_mixer_gain() {
    let (_dir, p, stream) = setup();
    p.set_audio_studio(full());
    let first = p.load(&stream, 0.).unwrap();
    until(|| p.position().is_some_and(|v| v > 0.1));
    let mut next = stream.clone();
    next.loudness_db = Some(11.);
    let second = p.set_next(&next).unwrap();
    let mut studio = full();
    studio.bands[0] = 5.;
    {
        let mut state = p.audio.lock().unwrap();
        state.edit(studio.clone());
        assert_eq!(p.mpv.get_f64("volume-gain").unwrap(), -4.5);
        assert_eq!(p.entry_id_at(0).unwrap(), first);
        // Force native advancement at the former identity-check/property-write boundary.
        p.mpv.command(&["playlist-next", "force"]).unwrap();
        until(|| p.mpv.get_f64("volume-gain").ok() == Some(-11.));
        let pos = p.mpv.get_f64("playlist-pos").unwrap() as i64;
        assert_eq!(p.entry_id_at(pos).unwrap(), second);
        state.apply(Instant::now(), |chain| {
            p.mpv.set_property("af", chain).is_ok()
        });
        assert_chain(&p, -11., &studio);
        assert!(!readback(&p).contains("volume=-11.00dB"));
        assert!(!readback(&p).contains("volume=-4.50dB"));
        // Revisiting entry one proves that its saved gain was not changed either.
        p.mpv.command(&["playlist-prev", "force"]).unwrap();
        until(|| p.mpv.get_f64("volume-gain").ok() == Some(-4.5));
        assert_chain(&p, -4.5, &studio);
    }
    next.loudness_db = None;
    p.set_next(&next).unwrap();
    p.mpv.command(&["playlist-next", "force"]).unwrap();
    until(|| p.mpv.get_f64("volume-gain").ok() == Some(0.));
    assert_chain(&p, 0., &studio);
}

#[test]
fn native_queued_initialization_error_does_not_discard_newer_edit() {
    let (_dir, p, stream) = setup();
    p.set_audio_studio(full());
    p.load(&stream, 0.).unwrap();
    until(|| p.position().is_some_and(|v| v > 0.1));
    {
        let mut state = p.audio.lock().unwrap();
        state.apply(Instant::now(), |_| {
            p.mpv
                .set_property("af", "lavfi=[equalizer=f=100:t=o:w=-1:g=3]")
                .is_ok()
        });
        assert!(!state.failed); // Accepted property, queued native initialization failure.
        let mut corrected = full();
        corrected.bands[0] = 5.;
        state.edit(corrected);
    }
    until(|| readback(&p).contains("g=5.00"));
    std::thread::sleep(Duration::from_millis(250));
    assert!(!p.audio_studio_failed());
    assert_eq!(p.mpv.get_f64("volume-gain").unwrap(), -4.5);
    assert!(readback(&p).contains("g=5.00"));
}

#[test]
fn native_integer_override_keeps_playing_with_same_mixer_gain() {
    let (_dir, p, stream) = setup();
    p.mpv.set_property("audio-format", "s16").unwrap();
    p.load(&stream, 0.).unwrap();
    until(|| p.position().is_some_and(|v| v > 0.1));
    assert_eq!(p.mpv.get_string("audio-out-params/format").unwrap(), "s16");
    assert!(check_audio_output(&p.mpv));
    assert_eq!(p.mpv.get_f64("volume-gain").unwrap(), -4.5);
    assert_eq!(readback(&p), "");
    let before = p.position().unwrap();
    until(|| p.position().is_some_and(|v| v > before));
}

fn rendered_level(
    volume: f64,
    loudness: Option<f64>,
    studio: StudioSettings,
    legacy: Option<f64>,
) -> (f64, f64) {
    let (dir, p, mut stream) = setup_output("pcm");
    let output = dir.path().join("SYN_output.pcm");
    p.mpv
        .set_property("ao-pcm-file", output.to_str().unwrap())
        .unwrap();
    p.mpv.set_property("ao-pcm-waveheader", "no").unwrap();
    p.mpv.set_property("end", "2").unwrap();
    p.set_paused(true).unwrap();
    p.set_volume(volume).unwrap();
    p.set_audio_studio(studio.clone());
    until(|| !p.audio.lock().unwrap().dirty);
    if let Some(gain) = legacy {
        p.mpv
            .set_property("af", &format!("lavfi=[volume={gain:.2}dB]"))
            .unwrap();
    }
    stream.loudness_db = loudness;
    let mut events = p.subscribe();
    p.load(&stream, 0.).unwrap();
    until(|| p.mpv.get_string("audio-out-params/format").is_ok());
    assert_eq!(
        p.mpv.get_string("audio-out-params/format").unwrap(),
        "float"
    );
    assert_eq!(
        p.mpv.get_f64("volume-gain").unwrap(),
        crate::normalization_gain_db(loudness, true)
    );
    p.set_paused(false).unwrap();
    until(|| {
        while let Ok(event) = events.try_recv() {
            if let PlayerEvent::Ended { reason, .. } = event {
                assert_eq!(reason, crate::EndReason::Eof);
                return true;
            }
        }
        false
    });
    assert!(!p.audio_studio_failed());
    drop(p);
    let bytes = std::fs::read(output).unwrap();
    let (frames, tail) = bytes.as_chunks::<4>();
    assert!(tail.is_empty());
    let samples: Vec<_> = frames
        .iter()
        .map(|b| f64::from(f32::from_le_bytes(*b)))
        .collect();
    assert!(samples.len() > 9600);
    let samples = &samples[4800..samples.len() - 4800];
    let rms = (samples.iter().map(|v| v * v).sum::<f64>() / samples.len() as f64).sqrt();
    let peak = samples.iter().map(|v| v.abs()).fold(0., f64::max);
    println!(
        "RENDER volume={volume} loudness={loudness:?} legacy={legacy:?} studio={} rms={rms:.15} peak={peak:.15}",
        studio.enabled
    );
    (rms, peak)
}

#[test]
fn native_float_output_rms_matches_legacy_and_combines_user_volume_and_studio() {
    for (volume, loudness) in [(15., 11.), (100., 4.5)] {
        let old = rendered_level(volume, None, StudioSettings::default(), Some(-loudness));
        let new = rendered_level(volume, Some(loudness), StudioSettings::default(), None);
        assert!(new.0 > 0.);
        assert!((new.0 / old.0 - 1.).abs() < 0.001, "RMS tolerance: 0.1%");
    }
    let base = rendered_level(100., None, full(), None);
    let normalized = rendered_level(100., Some(4.5), full(), None);
    let user = rendered_level(50., Some(4.5), full(), None);
    let attenuation = 10_f64.powf(-4.5 / 20.);
    assert!((normalized.0 / base.0 - attenuation).abs() < 0.001);
    assert!((user.0 / normalized.0 - 0.5_f64.powi(3)).abs() < 0.001);
    assert!(normalized.1 <= 0.95 * attenuation + 0.001);
}

#[cfg(all(windows, not(debug_assertions)))]
fn cpu_secs() -> f64 {
    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn GetProcessTimes(
            handle: *mut std::ffi::c_void,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
    }
    let mut values = [const { FileTime { low: 0, high: 0 } }; 4];
    // SAFETY: four valid FILETIME outputs and the current-process pseudo handle.
    unsafe {
        let p = values.as_mut_ptr();
        assert_ne!(
            GetProcessTimes(GetCurrentProcess(), p, p.add(1), p.add(2), p.add(3)),
            0
        );
    }
    values[2..]
        .iter()
        .map(|v| ((u64::from(v.high) << 32) | u64::from(v.low)) as f64 / 10_000_000.)
        .sum()
}

#[test]
#[cfg(all(windows, not(debug_assertions)))]
#[ignore = "release-only CPU/latency measurement; run explicitly with one test thread"]
fn studio_release_measurement() {
    let (_dir, p, stream) = setup();
    p.load(&stream, 0.).unwrap();
    until(|| p.position().is_some_and(|v| v > 0.1));
    for round in 0..3 {
        for enabled in [false, true] {
            let mut studio = full();
            studio.enabled = enabled;
            p.set_audio_studio(studio);
            until(|| readback(&p).contains("equalizer") == enabled);
            std::thread::sleep(Duration::from_millis(200));
            let cpu = cpu_secs();
            let wall = Instant::now();
            std::thread::sleep(Duration::from_secs(3));
            println!(
                "CPU round={round} enabled={enabled} process_ms={:.3} wall_ms={:.3}",
                (cpu_secs() - cpu) * 1000.,
                wall.elapsed().as_secs_f64() * 1000.
            );
        }
    }
    for n in 0..10 {
        std::thread::sleep(Duration::from_millis(120));
        let mut studio = full();
        studio.bands[0] = if n % 2 == 0 { 4. } else { 3.5 };
        let expected = format!("f=31:t=o:w=1:g={:.2}", studio.bands[0]);
        let position = p.position().unwrap();
        let events = {
            let a = p.audio.lock().unwrap();
            (a.reconfigs, a.underruns)
        };
        let start = Instant::now();
        p.set_audio_studio(studio);
        until(|| readback(&p).contains(&expected));
        let ms = start.elapsed().as_secs_f64() * 1000.;
        let delta = p.position().unwrap() - position;
        std::thread::sleep(Duration::from_millis(60));
        let a = p.audio.lock().unwrap();
        println!(
            "LIVE n={n} apply_ms={ms:.3} position_delta_s={delta:.6} audio_reconfig={} underruns={}",
            a.reconfigs - events.0,
            a.underruns - events.1
        );
        assert!(!a.failed);
    }
    println!("ao=null: no acoustic output; audible gap cannot be assessed.");
    drop(p);
    // Accelerate a fixed amount of audio to rise above Windows' process-time quantization.
    for round in 0..3 {
        for (force_float, enabled) in [(false, false), (true, false), (true, true)] {
            let (_dir, p, stream) = setup();
            // s16 is the verified automatic output for this fixture with Studio bypassed.
            p.mpv
                .set_property("audio-format", if force_float { "float" } else { "s16" })
                .unwrap();
            p.mpv.set_property("ao-null-untimed", "yes").unwrap();
            p.mpv.set_property("loop-file", "9").unwrap(); // 10 passes = 600 media seconds.
            let mut studio = full();
            studio.enabled = enabled;
            p.set_audio_studio(studio);
            until(|| !p.audio.lock().unwrap().dirty);
            let mut events = p.subscribe();
            p.set_paused(true).unwrap();
            p.load(&stream, 0.).unwrap();
            until(|| p.mpv.get_string("audio-out-params/format").is_ok());
            let format = p.mpv.get_string("audio-out-params/format").unwrap();
            if force_float {
                assert_eq!(format, "float");
            }
            let cpu = cpu_secs();
            let wall = Instant::now();
            p.set_paused(false).unwrap();
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                match events.try_recv() {
                    Ok(PlayerEvent::Ended {
                        reason: crate::EndReason::Eof,
                        ..
                    }) => break,
                    Ok(PlayerEvent::Ended {
                        reason: crate::EndReason::Error(_),
                        ..
                    }) => panic!("benchmark playback failed"),
                    _ => {}
                }
                assert!(Instant::now() < deadline, "untimed benchmark timed out");
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(!p.audio_studio_failed());
            println!(
                "UNTIMED round={round} force_float={force_float} enabled={enabled} format={format} media_s=600 process_ms={:.3} wall_ms={:.3}",
                (cpu_secs() - cpu) * 1000.,
                wall.elapsed().as_secs_f64() * 1000.
            );
        }
    }
}
