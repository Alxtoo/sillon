//! Immutable, account-local familiarity snapshot. No history or account I/O in the player.
use std::collections::HashMap;

/// Keep the most recently played videos; ties are ordered by video ID.
pub use crate::history::discovery::MAX_DISCOVERY_SIGNALS;
const DAY: i64 = 86_400;
const OLD: i64 = 60 * DAY;
const RECENT: i64 = 3 * DAY;
const NEVER_WEIGHT: f64 = 4.;
const PLAYED_WEIGHT: f64 = 2.;
const OLD_MULTIPLIER: f64 = 1.5;
const RECENT_MULTIPLIER: f64 = 0.5;
const MIN_WEIGHT: f64 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiscoveryPlay {
    pub plays: u32,
    pub last_played: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiscoverySignals {
    plays: HashMap<String, DiscoveryPlay>,
    pub as_of: i64,
}

impl DiscoverySignals {
    pub fn new(mut plays: Vec<(String, DiscoveryPlay)>, as_of: i64) -> Self {
        plays.sort_unstable_by(|a, b| b.1.last_played.cmp(&a.1.last_played).then(a.0.cmp(&b.0)));
        Self {
            plays: plays
                .into_iter()
                .filter(|(_, p)| p.plays > 0)
                .take(MAX_DISCOVERY_SIGNALS)
                .collect(),
            as_of,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.plays.is_empty()
    }

    pub fn len(&self) -> usize {
        self.plays.len()
    }

    pub fn get(&self, video: &str) -> Option<DiscoveryPlay> {
        self.plays.get(video).copied()
    }

    /// Never played: 4. Otherwise 2 / (1 + ln(1 + plays)), multiplied by 1.5
    /// after strictly more than 60 days, or 0.5 within 3 days (inclusive).
    /// Clamp to [0.05, 4]. Future timestamps count as recent.
    pub fn weight(&self, video: &str) -> f64 {
        weight(self.get(video), self.as_of)
    }
}

fn weight(play: Option<DiscoveryPlay>, as_of: i64) -> f64 {
    let Some(play) = play.filter(|p| p.plays > 0) else {
        return NEVER_WEIGHT;
    };
    let age = as_of.saturating_sub(play.last_played);
    let factor = if age > OLD {
        OLD_MULTIPLIER
    } else if age <= RECENT {
        RECENT_MULTIPLIER
    } else {
        1.
    };
    (PLAYED_WEIGHT / (1. + f64::from(play.plays).ln_1p()) * factor).clamp(MIN_WEIGHT, NEVER_WEIGHT)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn weights_cover_count_age_boundaries_and_clamp() {
        let w = |plays, age| {
            weight(
                Some(DiscoveryPlay {
                    plays,
                    last_played: 0,
                }),
                age,
            )
        };
        assert_eq!(weight(None, 0), 4.);
        assert_eq!(w(0, 0), 4.);
        let base = 2. / (1. + 2_f64.ln());
        assert_eq!(w(1, RECENT), base * 0.5);
        assert_eq!(w(1, RECENT + 1), base);
        assert_eq!(w(1, OLD), base);
        assert_eq!(w(1, OLD + 1), base * 1.5);
        assert_eq!(w(1, -1), base * 0.5);
        assert!(w(100, OLD) < w(1, OLD));
        assert_eq!(w(u32::MAX, 0), MIN_WEIGHT);
        assert_eq!(w(0, i64::MAX), NEVER_WEIGHT);
        assert!(
            weight(
                Some(DiscoveryPlay {
                    plays: 1,
                    last_played: i64::MIN
                }),
                i64::MAX
            )
            .is_finite()
        );
    }
    #[test]
    fn cap_keeps_recent_signals() {
        let s = DiscoverySignals::new(
            (0..MAX_DISCOVERY_SIGNALS + 2)
                .map(|i| {
                    (
                        i.to_string(),
                        DiscoveryPlay {
                            plays: 1,
                            last_played: i as i64,
                        },
                    )
                })
                .collect(),
            0,
        );
        assert_eq!(s.len(), MAX_DISCOVERY_SIGNALS);
        assert!(s.get("0").is_none() && s.get("1").is_none());
        assert!(s.get("200001").is_some());
    }
}
