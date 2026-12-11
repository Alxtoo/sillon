//! Bounded-horizon extension of Balanced's separator feasibility to subsets and locks.
use std::{
    collections::HashSet,
    sync::atomic::{AtomicBool, Ordering},
};

/// Balanced's lower bound: only the excess artist can spend adjacent repeats.
pub fn minimum_repeats(count: usize, remaining: usize, previous: bool, terminal: bool) -> usize {
    (2 * count + usize::from(previous) + usize::from(terminal)).saturating_sub(remaining + 1)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct Bucket {
    pub count: usize,
    pub ready: usize,
    pub locks: u32,
}

pub(super) struct Feasibility<'a> {
    pub gap: usize,
    cancel: &'a AtomicBool,
    failed: HashSet<(usize, usize, Vec<Bucket>)>,
}

impl<'a> Feasibility<'a> {
    pub fn new(gap: usize, cancel: &'a AtomicBool) -> Self {
        Self {
            gap,
            cancel,
            failed: HashSet::new(),
        }
    }

    pub fn advance(&self, buckets: &mut [Bucket], chosen: usize) -> usize {
        let repeat = usize::from(buckets[chosen].ready > 0);
        if buckets[chosen].locks & 1 == 0 {
            buckets[chosen].count -= 1;
        }
        for b in buckets.iter_mut() {
            b.ready = b.ready.saturating_sub(1);
            b.locks >>= 1;
        }
        buckets[chosen].ready = self.gap;
        repeat
    }

    pub fn possible(&mut self, buckets: &[Bucket], remaining: usize, repeats: usize) -> bool {
        if remaining == 0 {
            return true;
        }
        if self.cancel.load(Ordering::Relaxed) {
            return false;
        }
        // Artist identities are interchangeable once counts, cooldowns and locks agree.
        // Keep at most `remaining` of each kind, even for a 25k distinct-artist pool.
        let mut kinds = std::collections::BTreeMap::new();
        for b in buckets.iter().filter(|b| b.count > 0 || b.locks > 0) {
            let b = Bucket {
                count: b.count.min(remaining),
                ready: b.ready.min(remaining),
                ..*b
            };
            let count = kinds.entry(b).or_insert(0usize);
            *count = (*count + 1).min(remaining);
        }
        let state: Vec<_> = kinds
            .into_iter()
            .rev()
            .flat_map(|(b, count)| std::iter::repeat_n(b, count))
            .collect();
        let key = (remaining, repeats, state.clone());
        if self.failed.contains(&key) {
            return false;
        }
        let locks = state.iter().fold(0, |mask, b| mask | b.locks);
        let free = remaining - locks.count_ones() as usize;
        let total: usize = state.iter().map(|b| b.count).sum();
        if total < free {
            return false;
        }
        let surplus = total - free;
        let mut capacity = 0;
        for b in &state {
            let required = b.count.saturating_sub(surplus) + b.locks.count_ones() as usize;
            if minimum_repeats(required, remaining, b.ready > 0, false) > repeats {
                return false;
            }
            if repeats == 0 {
                let mut ready = b.ready;
                let mut available = b.count;
                for slot in 0..remaining {
                    if b.locks & (1 << slot) != 0 {
                        if slot < ready {
                            return false;
                        }
                        ready = slot + self.gap + 1;
                    } else if available > 0
                        && slot >= ready
                        && locks & (1 << slot) == 0
                        && !(slot + 1..=(slot + self.gap).min(remaining - 1))
                            .any(|s| b.locks & (1 << s) != 0)
                    {
                        capacity += 1;
                        available -= 1;
                        ready = slot + self.gap + 1;
                    }
                }
            }
        }
        if repeats == 0 && capacity < free {
            return false;
        }
        let forced = state.iter().position(|b| b.locks & 1 != 0);
        for i in 0..state.len() {
            if forced.is_some_and(|f| f != i)
                || (forced.is_none() && state[i].count == 0)
                || (state[i].ready > 0 && repeats == 0)
                || (i > 0 && state[i] == state[i - 1])
            {
                continue;
            }
            let mut next = state.clone();
            let cost = self.advance(&mut next, i);
            if self.possible(&next, remaining - 1, repeats - cost) {
                return true;
            }
        }
        self.failed.insert(key);
        false
    }
}
