//! What the app knows about which songs are liked. Unknown means "show as not liked".

use std::collections::HashMap;

pub const MAX_KNOWN: usize = 20_000;

#[derive(Debug, Default)]
pub struct LikeIndex {
    known: HashMap<String, bool>,
    owned: HashMap<String, bool>,
}

impl LikeIndex {
    pub fn get(&self, video_id: &str) -> Option<bool> {
        self.owned
            .get(video_id)
            .or_else(|| self.known.get(video_id))
            .copied()
    }

    pub fn set(&mut self, video_id: &str, liked: bool) {
        self.set_observed(video_id, liked, |_| {});
    }

    /// None resets the mirror; surviving owned values precede the new effective value.
    pub fn set_observed(
        &mut self,
        video_id: &str,
        liked: bool,
        mut observe: impl FnMut(Option<(&str, bool)>),
    ) {
        if self.known.len() >= MAX_KNOWN && !self.known.contains_key(video_id) {
            // Passive knowledge may be forgotten; user-owned state survives until clear.
            self.known.clear();
            observe(None);
            for (id, liked) in &self.owned {
                observe(Some((id, *liked)));
            }
        }
        self.known.insert(video_id.to_owned(), liked);
        observe(Some((video_id, self.get(video_id).unwrap())));
    }

    pub fn learn_liked<'a>(&mut self, ids: impl IntoIterator<Item = &'a str>) {
        for id in ids {
            self.set(id, true);
        }
    }

    /// Drops passive knowledge; true when something was forgotten. Owned values are kept.
    pub fn forget(&mut self, video_id: &str) -> bool {
        self.known.remove(video_id).is_some() && !self.owned.contains_key(video_id)
    }

    /// Forgets everything about one song, owned value included.
    pub fn unset(&mut self, video_id: &str) {
        self.known.remove(video_id);
        self.owned.remove(video_id);
    }

    pub fn set_owned(&mut self, video_id: &str, liked: bool) {
        self.owned.insert(video_id.to_owned(), liked);
    }

    pub fn clear(&mut self) {
        self.known.clear();
        self.owned.clear();
    }

    pub fn len(&self) -> usize {
        self.known.len() + self.owned.len()
    }

    pub fn is_empty(&self) -> bool {
        self.known.is_empty() && self.owned.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learns_sets_and_clears() {
        let mut l = LikeIndex::default();
        assert_eq!(l.get("a"), None);
        l.learn_liked(["a", "b"]);
        assert_eq!(l.get("a"), Some(true));
        l.set("a", false);
        assert_eq!(l.get("a"), Some(false));
        l.clear();
        assert_eq!(l.get("b"), None);
    }

    #[test]
    fn stays_bounded() {
        let mut l = LikeIndex::default();
        for i in 0..(MAX_KNOWN + 100) {
            l.set(&format!("id{i}"), true);
        }
        assert!(l.len() <= MAX_KNOWN);
    }

    #[test]
    fn owned_values_survive_passive_overflow_until_clear() {
        let mut l = LikeIndex::default();
        l.set_owned("a", true);
        l.set_owned("b", false);
        assert!(!l.is_empty());
        assert_eq!(l.len(), 2);
        for i in 0..3 * MAX_KNOWN {
            l.set(&format!("passive{i}"), true);
            assert_eq!(l.get("a"), Some(true));
            assert_eq!(l.get("b"), Some(false));
        }
        l.set("a", false);
        l.learn_liked(["b"]);
        assert_eq!(l.get("a"), Some(true));
        assert_eq!(l.get("b"), Some(false));
        assert_eq!(l.len(), l.known.len() + 2);
        l.set_owned("a", false);
        assert_eq!(l.get("a"), Some(false));
        l.clear();
        assert!(l.is_empty());
        assert_eq!(l.len(), 0);
        assert_eq!(l.get("a"), None);
        assert_eq!(l.get("b"), None);
    }

    #[test]
    fn updating_at_capacity_keeps_known_songs() {
        let mut l = LikeIndex::default();
        assert!(l.is_empty());
        for i in 0..MAX_KNOWN {
            l.set(&format!("id{i}"), true);
        }
        l.set("id0", false);
        assert_eq!(l.len(), MAX_KNOWN);
        assert_eq!(l.get("id0"), Some(false));
        assert_eq!(l.get("id1"), Some(true));
        l.set("new", true);
        assert_eq!(l.get("new"), Some(true));
        assert!(l.len() <= MAX_KNOWN);
        l.clear();
        assert!(l.is_empty());
    }

    #[test]
    fn observed_set_preserves_policy_and_replays_owned_values_on_reset() {
        let mut plain = LikeIndex::default();
        let mut observed = LikeIndex::default();
        for index in [&mut plain, &mut observed] {
            index.set_owned("owned", false);
        }
        let mut mirror = HashMap::from([("owned".to_owned(), false)]);
        let mut resets = 0;
        for i in 0..=MAX_KNOWN {
            let id = if i == 0 {
                "owned".to_owned()
            } else {
                format!("id{i}")
            };
            plain.set(&id, true);
            observed.set_observed(&id, true, |change| match change {
                None => {
                    resets += 1;
                    mirror.clear();
                }
                Some((id, value)) => {
                    mirror.insert(id.to_owned(), value);
                }
            });
            assert_eq!(mirror.get(&id).copied(), plain.get(&id));
            assert_eq!(observed.get(&id), plain.get(&id));
            assert_eq!(mirror.get("owned"), Some(&false));
            assert!(mirror.len() <= plain.len());
        }
        assert_eq!(resets, 1);
        assert_eq!(mirror.len(), 2);
        assert_eq!(observed.known, plain.known);
        assert_eq!(observed.owned, plain.owned);
    }
}
