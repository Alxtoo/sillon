use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use tokio::sync::broadcast;
use ytm_core::models::ResolvedStream;

use crate::events::{EventMapper, PlayerEvent, RawEvent};
use crate::ffi::format;
use crate::mpv::{Mpv, MpvError};
use crate::options::per_file_options;
use crate::studio::StudioSettings;
use crate::studio_live::AudioState;

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct AudioDevice {
    pub name: String,
    pub description: String,
}

/// mpv's `audio-device-list` JSON. Bad input gives an empty list; `auto` sorts first.
pub fn parse_audio_devices(json: &str) -> Vec<AudioDevice> {
    let Ok(list) = serde_json::from_str::<Vec<AudioDevice>>(json) else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    let mut devices: Vec<_> = list
        .into_iter()
        .filter(|d| !d.name.trim().is_empty() && seen.insert(d.name.clone()))
        .collect();
    devices.sort_by_key(|d| d.name != "auto");
    devices
}

#[derive(Debug, Clone)]
pub struct PlayerConfig {
    pub libmpv: PathBuf,
    /// mpv `ao` override; tests use `null`.
    pub audio_output: Option<String>,
    pub normalization: bool,
}

pub struct Player {
    mpv: Arc<Mpv>,
    // The per-file normalization gain before the first fade step on this mpv entry.
    fade_base: Mutex<Option<(i64, f64)>>,
    #[cfg(test)]
    before_entry_write: Option<fn(&Player)>,
    events: broadcast::Sender<PlayerEvent>,
    audio: Arc<Mutex<AudioState>>,
    event_thread: Option<std::thread::JoinHandle<()>>,
}

impl Player {
    pub fn start(config: PlayerConfig) -> Result<Self, MpvError> {
        let mut options = vec![
            ("config", "no"),
            ("load-scripts", "no"),
            ("vid", "no"),
            ("ytdl", "no"),
            ("audio-display", "no"),
            ("audio-format", "float"),
            ("input-default-bindings", "no"),
            ("cache", "yes"),
            ("demuxer-max-bytes", "50MiB"),
            ("gapless-audio", "yes"),
            ("prefetch-playlist", "yes"),
            ("network-timeout", "10"),
            ("volume-max", "100"),
            ("idle", "yes"),
        ];
        if let Some(ao) = config.audio_output.as_deref() {
            options.push(("ao", ao));
        }
        let mpv = Arc::new(Mpv::new(&config.libmpv, &options)?);
        for (name, fmt) in [
            ("time-pos", format::DOUBLE),
            ("duration", format::DOUBLE),
            ("volume", format::DOUBLE),
            ("mute", format::FLAG),
            ("pause", format::FLAG),
            ("paused-for-cache", format::FLAG),
            ("idle-active", format::FLAG),
        ] {
            mpv.observe(name, fmt)?;
        }
        let (events, _) = broadcast::channel(256);
        let thread_mpv = mpv.clone();
        let thread_events = events.clone();
        let audio = Arc::new(Mutex::new(AudioState::new(config.normalization)));
        let thread_audio = audio.clone();
        let event_thread = std::thread::Builder::new()
            .name("mpv-events".into())
            .spawn(move || event_loop(thread_mpv, thread_events, thread_audio))
            .map_err(|e| MpvError::Api(e.to_string()))?;
        Ok(Self {
            mpv,
            fade_base: Mutex::default(),
            #[cfg(test)]
            before_entry_write: None,
            events,
            audio,
            event_thread: Some(event_thread),
        })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<PlayerEvent> {
        self.events.subscribe()
    }

    /// Replaces mpv's playlist with `stream`. Returns mpv's playlist entry id for it.
    pub fn load(&self, stream: &ResolvedStream, start_secs: f64) -> Result<i64, MpvError> {
        let audio = self.audio.lock().unwrap();
        self.load_file(stream, start_secs, "replace", audio.normalization)?;
        self.entry_id_at(0)
    }

    /// Keeps the current entry and makes `stream` the only one after it, for gapless prefetch.
    pub fn set_next(&self, stream: &ResolvedStream) -> Result<i64, MpvError> {
        let audio = self.audio.lock().unwrap();
        self.mpv.command(&["playlist-clear"])?;
        self.load_file(stream, 0., "append", audio.normalization)?;
        let count = self.mpv.get_f64("playlist-count")? as i64;
        self.entry_id_at(count - 1)
    }

    /// Removes everything after the current entry.
    pub fn clear_next(&self) -> Result<(), MpvError> {
        self.mpv.command(&["playlist-clear"])
    }

    fn load_file(
        &self,
        stream: &ResolvedStream,
        start: f64,
        mode: &str,
        normalize: bool,
    ) -> Result<(), MpvError> {
        let opts = per_file_options(stream, start, normalize);
        if opts.is_empty() {
            self.mpv.command(&["loadfile", &stream.url, mode])
        } else {
            self.mpv
                .command(&["loadfile", &stream.url, mode, "-1", &opts])
        }
    }

    fn entry_id_at(&self, index: i64) -> Result<i64, MpvError> {
        Ok(self.mpv.get_f64(&format!("playlist/{index}/id"))? as i64)
    }

    pub fn set_normalization(&self, enabled: bool) {
        self.audio.lock().unwrap().normalization = enabled;
    }

    pub fn set_audio_studio(&self, settings: StudioSettings) {
        self.audio.lock().unwrap().edit(settings);
    }

    pub fn audio_studio_failed(&self) -> bool {
        self.audio.lock().unwrap().failed
    }

    pub fn set_paused(&self, paused: bool) -> Result<(), MpvError> {
        self.mpv
            .set_property("pause", if paused { "yes" } else { "no" })
    }

    pub fn toggle_pause(&self) -> Result<(), MpvError> {
        self.mpv.command(&["cycle", "pause"])
    }

    pub fn seek(&self, secs: f64) -> Result<(), MpvError> {
        self.mpv
            .command(&["seek", &format!("{secs:.3}"), "absolute"])
    }

    pub(crate) fn seek_entry(&self, id: i64, secs: f64) -> Result<bool, MpvError> {
        let Some(index) = self.playing_index(id)? else {
            return Ok(false);
        };
        self.set_for_entry(index, id, "time-pos", secs)
    }

    pub fn set_volume(&self, percent: f64) -> Result<(), MpvError> {
        self.mpv
            .set_property("volume", &format!("{:.1}", percent.clamp(0.0, 100.0)))
    }

    fn playing_index(&self, id: i64) -> Result<Option<i64>, MpvError> {
        let index = self.mpv.get_f64("playlist-playing-pos")? as i64;
        if index < 0 {
            return Ok(None);
        }
        match self.entry_id_at(index) {
            Ok(current) => Ok((current == id).then_some(index)),
            // A stop or replacement can remove this slot between the two reads.
            Err(_) if self.mpv.get_f64("playlist-playing-pos")? as i64 != index => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn set_fade(&self, id: i64, amplitude: f64) -> Result<(), MpvError> {
        let mut base = self.fade_base.lock().unwrap();
        let Some(index) = self.playing_index(id)? else {
            return Ok(());
        };
        let gain = match *base {
            Some((entry, gain)) if entry == id => gain,
            _ => self.mpv.get_f64("volume-gain")?,
        };
        let db = (gain + 20. * amplitude.clamp(0.0001, 1.).log10()).max(-96.);
        if self.set_for_entry(index, id, "file-local-options/volume-gain", db)? {
            *base = (amplitude < 1.).then_some((id, gain));
        }
        Ok(())
    }

    fn set_for_entry(
        &self,
        index: i64,
        id: i64,
        property: &str,
        value: f64,
    ) -> Result<bool, MpvError> {
        // mpv expands the property name and executes set in the same core command.
        // A moved or replaced entry resolves to no property.
        let target = format!(
            "${{?playlist/{index}/playing==yes:${{?playlist/{index}/id=={id}:{property}}}}}"
        );
        #[cfg(test)]
        if let Some(hook) = self.before_entry_write {
            hook(self);
        }
        if let Err(error) =
            self.mpv
                .command(&["expand-properties", "set", &target, &format!("{value:.3}")])
        {
            // An empty target rejects a stale write. Surface failures on a live entry.
            if self.playing_index(id)?.is_none() {
                return Ok(false);
            }
            return Err(error);
        }
        Ok(true)
    }

    /// Never set at startup, so every start is unmuted.
    pub fn set_mute(&self, muted: bool) -> Result<(), MpvError> {
        self.mpv
            .set_property("mute", if muted { "yes" } else { "no" })
    }

    /// The current volume and mute as mpv has them now; `None` where a read fails.
    pub fn audio(&self) -> (Option<f64>, Option<bool>) {
        let muted = match self.mpv.get_string("mute").as_deref() {
            Ok("yes") => Some(true),
            Ok("no") => Some(false),
            _ => None,
        };
        (self.mpv.get_f64("volume").ok(), muted)
    }

    pub fn audio_devices(&self) -> Result<Vec<AudioDevice>, MpvError> {
        Ok(parse_audio_devices(
            &self.mpv.get_string("audio-device-list")?,
        ))
    }

    /// Switches output now; mpv reopens the device without stopping playback.
    pub fn set_audio_device(&self, name: &str) -> Result<(), MpvError> {
        self.mpv.set_property("audio-device", name)
    }

    pub fn stop(&self) -> Result<(), MpvError> {
        self.mpv.command(&["stop"])
    }

    pub fn position(&self) -> Option<f64> {
        self.mpv.get_f64("time-pos").ok()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        // Keep native teardown on the dropping thread, after the event reader exits.
        let _ = self.mpv.command(&["quit"]);
        if let Some(thread) = self.event_thread.take() {
            let _ = thread.join();
        }
    }
}

fn event_loop(
    mpv: Arc<Mpv>,
    events: broadcast::Sender<PlayerEvent>,
    audio: Arc<Mutex<AudioState>>,
) {
    let mut mapper = EventMapper::default();
    let mut last_failed = false;
    let mut check_output = false;
    loop {
        let mut raw = mpv.wait_event(0.02);
        let mut state = audio.lock().unwrap();
        let attempt = state.applied;
        let mut filter_error = false;
        // Drain the old attempt's queued logs before issuing any newer af write.
        while let Some(event) = raw {
            match &event {
                RawEvent::Shutdown => return,
                RawEvent::FileLoaded => check_output = !check_audio_output(&mpv),
                RawEvent::EndFile { .. } => check_output = false,
                RawEvent::AudioFilterError => filter_error = true,
                RawEvent::AudioReconfig => state.reconfigs += 1,
                RawEvent::AudioUnderrun => state.underruns += 1,
                _ => {}
            }
            for event in mapper.map(event, Instant::now()) {
                let _ = events.send(event);
            }
            raw = mpv.wait_event(0.);
        }
        if check_output && check_audio_output(&mpv) {
            check_output = false;
        }
        if filter_error {
            state.reject(attempt, |chain| mpv.set_property("af", chain).is_ok());
        }
        if state.due(Instant::now()) {
            state.apply(Instant::now(), |chain| {
                mpv.set_property("af", chain).is_ok()
            });
        }
        if state.failed != last_failed {
            last_failed = state.failed;
            let _ = events.send(PlayerEvent::AudioStudioFailed(last_failed));
        }
    }
}

fn check_audio_output(mpv: &Mpv) -> bool {
    // FILE_LOADED can precede AO initialization; inspect once the format is available.
    let Ok(format) = mpv.get_string("audio-out-params/format") else {
        return false;
    };
    if !matches!(format.as_str(), "float" | "floatp") {
        tracing::warn!(kind = "audio_output_not_float");
    }
    true
}

#[cfg(test)]
#[path = "studio_native.rs"]
mod studio_native;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_device_list_parsing() {
        let json = r#"[{"name":"wasapi/{x}","description":"Speakers"},{"name":"auto","description":"Autoselect device"},{"name":"auto","description":"dup"},{"name":"","description":"blank"}]"#;
        let devices = parse_audio_devices(json);
        assert_eq!(
            devices.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(),
            ["auto", "wasapi/{x}"]
        );
        assert_eq!(devices[1].description, "Speakers");
        assert!(parse_audio_devices("not json").is_empty());
        assert!(parse_audio_devices("{}").is_empty());
        assert!(parse_audio_devices(r#"[{"name":5}]"#).is_empty());
    }
}
