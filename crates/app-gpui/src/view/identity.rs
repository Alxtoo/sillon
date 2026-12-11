use super::Item;
use std::collections::{BTreeSet, HashMap, HashSet};

// History rebuilds occurrence keys, so save semantic identity and nearest-position context.
#[derive(Clone)]
pub(super) struct Position {
    identity: String,
    video_id: String,
    track: bool,
    pub cards: bool,
    index: usize,
}

impl Position {
    pub fn capture(items: &[Item], index: usize) -> Option<Self> {
        items.get(index).map(|item| Self {
            identity: item.identity.clone(),
            video_id: item.video_id.clone(),
            track: item.track,
            cards: item.card,
            index,
        })
    }

    pub fn resolve(&self, items: &[Item]) -> Option<usize> {
        items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                item.identity == self.identity
                    || (self.track && item.track && item.video_id == self.video_id)
            })
            .min_by_key(|(index, item)| {
                (item.identity != self.identity, index.abs_diff(self.index))
            })
            .map(|(index, _)| index)
    }
}

// Align unchanged prefix/suffix context, then pair remaining occurrences by proximity.
// No provider occurrence identity exists for indistinguishable duplicate songs.
pub(super) fn reconcile(old: &[Item], new: &mut [Item]) {
    let mut available: HashMap<&str, BTreeSet<usize>> = HashMap::new();
    for (i, item) in old.iter().enumerate() {
        available.entry(&item.identity).or_default().insert(i);
    }
    let prefix = old
        .iter()
        .zip(new.iter())
        .take_while(|(a, b)| a.identity == b.identity)
        .count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a.identity == b.identity)
        .count();
    let mut matched = vec![false; new.len()];
    let new_len = new.len();
    for (n, o) in (0..prefix)
        .map(|i| (i, i))
        .chain((0..suffix).map(|i| (new_len - 1 - i, old.len() - 1 - i)))
    {
        new[n].id.clone_from(&old[o].id);
        available
            .get_mut(old[o].identity.as_str())
            .unwrap()
            .remove(&o);
        matched[n] = true;
    }
    let mut used: HashSet<String> = old.iter().map(|i| i.id.clone()).collect();
    let mut counters = HashMap::<String, usize>::new();
    for (n, item) in new.iter_mut().enumerate().filter(|(n, _)| !matched[*n]) {
        let previous = available
            .get_mut(item.identity.as_str())
            .and_then(|positions| {
                let before = positions.range(..=n).next_back().copied();
                let after = positions.range(n..).next().copied();
                let position = before
                    .into_iter()
                    .chain(after)
                    .min_by_key(|i| (i.abs_diff(n), *i));
                if let Some(i) = position {
                    positions.remove(&i);
                }
                position
            });
        if let Some(o) = previous {
            item.id.clone_from(&old[o].id);
        } else {
            let count = counters.entry(item.identity.clone()).or_default();
            loop {
                item.id = format!("{}#{}", item.identity, count);
                *count += 1;
                if used.insert(item.id.clone()) {
                    break;
                }
            }
        }
    }
}

pub(super) fn selected(old: &Item, position: usize, new: &[Item]) -> Option<usize> {
    new.iter().position(|i| i.id == old.id).or_else(|| {
        new.iter()
            .enumerate()
            .filter(|(_, i)| {
                i.identity == old.identity || (old.track && i.track && i.video_id == old.video_id)
            })
            .min_by_key(|(n, _)| n.abs_diff(position))
            .map(|(n, _)| n)
    })
}
