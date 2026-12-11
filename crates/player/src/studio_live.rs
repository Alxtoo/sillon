//! Global Studio intent and apply generations; normalization is owned by mpv per file.
use crate::{StudioSettings, audio_filter_chain};
use std::time::{Duration, Instant};

pub(crate) const APPLY_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Attempt {
    generation: u64,
    intent: u64,
}

pub(crate) struct AudioState {
    pub normalization: bool,
    pub studio: StudioSettings,
    pub failed: bool,
    pub dirty: bool,
    immediate: bool,
    intent: u64,
    generation: u64,
    pub applied: Option<Attempt>,
    last_apply: Option<Instant>,
    pub reconfigs: u64,
    pub underruns: u64,
}

impl AudioState {
    pub fn new(normalization: bool) -> Self {
        Self {
            normalization,
            studio: StudioSettings::default(),
            failed: false,
            dirty: false,
            immediate: false,
            intent: 0,
            generation: 0,
            applied: None,
            last_apply: None,
            reconfigs: 0,
            underruns: 0,
        }
    }
    pub fn edit(&mut self, mut studio: StudioSettings) {
        studio.sanitize();
        if self.studio == studio {
            return;
        }
        self.immediate |= self.studio.enabled != studio.enabled;
        self.studio = studio;
        self.intent += 1;
        self.failed = false;
        self.dirty = true;
    }
    pub fn chain(&self) -> String {
        if self.failed {
            String::new()
        } else {
            audio_filter_chain(&self.studio).unwrap_or_default()
        }
    }
    pub fn due(&self, now: Instant) -> bool {
        self.dirty
            && (self.immediate
                || self
                    .last_apply
                    .is_none_or(|last| now.duration_since(last) >= APPLY_INTERVAL))
    }
    fn send(&mut self, chain: &str, mut set: impl FnMut(&str) -> bool) -> bool {
        self.generation += 1;
        self.applied = Some(Attempt {
            generation: self.generation,
            intent: self.intent,
        });
        set(chain)
    }
    pub fn apply(&mut self, now: Instant, mut set: impl FnMut(&str) -> bool) {
        self.dirty = false;
        self.immediate = false;
        self.last_apply = Some(now);
        if !self.send(&self.chain(), &mut set) {
            self.reject(self.applied, set);
        }
    }
    pub fn reject(&mut self, attempt: Option<Attempt>, mut set: impl FnMut(&str) -> bool) {
        // An older apply cannot reject an edit that has not yet been attempted.
        if attempt != self.applied
            || attempt.is_none_or(|a| a.intent != self.intent)
            || self.failed
            || !self.studio.enabled
        {
            return;
        }
        self.failed = true;
        self.dirty = false;
        // One generation-tagged bypass attempt; never retry a rejected EQ automatically.
        if !self.send("", &mut set) {
            tracing::warn!(kind = "audio_fallback_rejected");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn enabled() -> StudioSettings {
        StudioSettings {
            enabled: true,
            preamp: 2.,
            ..Default::default()
        }
    }
    #[test]
    fn latest_edit_is_coalesced_and_global_chain_has_no_normalization() {
        let mut state = AudioState::new(true);
        let now = Instant::now();
        let mut studio = enabled();
        studio.bands[0] = 2.;
        state.edit(studio.clone());
        let mut sent = vec![];
        assert!(state.due(now));
        state.apply(now, |v| {
            sent.push(v.to_owned());
            true
        });
        for n in 1..=9 {
            studio.bands[0] = f64::from(n) * 0.5;
            state.edit(studio.clone());
            assert!(!state.due(now + Duration::from_millis(n as u64 * 10)));
        }
        assert!(state.due(now + APPLY_INTERVAL));
        state.apply(now + APPLY_INTERVAL, |v| {
            sent.push(v.to_owned());
            true
        });
        assert_eq!(sent.len(), 2);
        assert!(sent[1].contains("g=4.50"));
        assert_eq!(sent[1], audio_filter_chain(&studio).unwrap());
        state.normalization = false;
        assert_eq!(state.chain(), sent[1]);
    }
    #[test]
    fn stale_error_preserves_newer_intent_and_newest_rejection_latches_once() {
        let mut state = AudioState::new(true);
        let now = Instant::now();
        let mut studio = enabled();
        state.edit(studio.clone());
        state.apply(now, |_| true);
        let old = state.applied;
        studio.bands[0] = 5.;
        state.edit(studio.clone());
        for _ in 0..3 {
            state.reject(old, |_| panic!("stale failure must not latch"));
        }
        assert!(!state.failed);
        assert!(state.due(now + APPLY_INTERVAL));
        state.apply(now + APPLY_INTERVAL, |chain| {
            assert!(chain.contains("g=5.00"));
            true
        });
        state.reject(old, |_| panic!("old generation must stay stale"));
        let newest = state.applied;
        let mut fallback_count = 0;
        state.reject(newest, |chain| {
            fallback_count += 1;
            assert_eq!(chain, "");
            true
        });
        assert_eq!(fallback_count, 1);
        assert!(state.failed);
        studio.sanitize();
        assert_eq!(state.studio, studio);
        assert!(!state.due(now + APPLY_INTERVAL * 2));
        state.reject(newest, |_| panic!("no retry"));
        state.reject(state.applied, |_| panic!("fallback failure must not loop"));
        assert_eq!(state.generation, 3);
    }
    #[test]
    fn synchronous_rejection_falls_back_once_and_bypass_is_immediate() {
        let mut state = AudioState::new(true);
        let mut studio = enabled();
        state.edit(studio.clone());
        let now = Instant::now();
        let mut sent = vec![];
        state.apply(now, |v| {
            sent.push(v.to_owned());
            false
        });
        assert!(state.failed);
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1], "");
        assert!(!state.due(now + APPLY_INTERVAL));
        state.normalization = false;
        assert_eq!(state.chain(), "");
        assert!(state.failed);
        studio.enabled = false;
        state.edit(studio);
        assert!(state.due(now));
        assert_eq!(state.studio.preamp, 2.);
    }
}
