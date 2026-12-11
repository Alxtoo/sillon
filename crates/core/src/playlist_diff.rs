//! Ordered playlist diff. Occurrence numbers distinguish repeated video IDs.
use std::collections::HashMap;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Diff {
    pub added: Vec<usize>,
    pub removed: Vec<usize>,
    /// (old position, new position), in new order.
    pub moved: Vec<(usize, usize)>,
    pub common: Vec<(usize, usize)>,
    pub reorder_only: bool,
}
impl Diff {
    pub fn counts(&self) -> (usize, usize, usize) {
        (self.added.len(), self.removed.len(), self.moved.len())
    }
}

/// O((n + m) log n) time and O(n + m) space. The LIS of matched old
/// positions is the LCS of occurrence-labelled IDs; its complement moved.
pub fn diff(old: &[String], new: &[String]) -> Diff {
    fn occurrences(ids: &[String]) -> Vec<(&str, usize)> {
        let mut counts = HashMap::new();
        ids.iter()
            .map(|id| {
                let n = counts.entry(id.as_str()).or_insert(0);
                *n += 1;
                (id.as_str(), *n)
            })
            .collect()
    }
    let old_keys = occurrences(old);
    let positions: HashMap<_, _> = old_keys.iter().copied().zip(0..).collect();
    let mut result = Diff::default();
    let mut seen = vec![false; old.len()];
    for (j, key) in occurrences(new).iter().enumerate() {
        if let Some(&i) = positions.get(key) {
            seen[i] = true;
            result.common.push((i, j));
        } else {
            result.added.push(j);
        }
    }
    result.removed = seen
        .iter()
        .enumerate()
        .filter_map(|(i, s)| (!s).then_some(i))
        .collect();
    let mut tails: Vec<usize> = vec![];
    let mut previous = vec![None; result.common.len()];
    for (k, &(i, _)) in result.common.iter().enumerate() {
        let at = tails.partition_point(|&t| result.common[t].0 < i);
        previous[k] = at.checked_sub(1).map(|p| tails[p]);
        if at == tails.len() {
            tails.push(k);
        } else {
            tails[at] = k;
        }
    }
    let mut stable = vec![false; result.common.len()];
    let mut last = tails.last().copied();
    while let Some(k) = last {
        stable[k] = true;
        last = previous[k];
    }
    result.moved = result
        .common
        .iter()
        .enumerate()
        .filter_map(|(k, &p)| (!stable[k]).then_some(p))
        .collect();
    result.reorder_only =
        result.added.is_empty() && result.removed.is_empty() && !result.moved.is_empty();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ids(s: &str) -> Vec<String> {
        s.chars().map(|c| c.to_string()).collect()
    }
    #[test]
    fn examples() {
        for (a, b, counts, reorder) in [
            ("", "", (0, 0, 0), false),
            ("abc", "abc", (0, 0, 0), false),
            ("", "aa", (2, 0, 0), false),
            ("aa", "", (0, 2, 0), false),
            ("ab", "cabd", (2, 0, 0), false),
            ("abcd", "bd", (0, 2, 0), false),
            ("abc", "cba", (0, 0, 2), true),
            ("aaba", "abaa", (0, 0, 1), true),
            ("aabc", "cad", (1, 2, 1), false),
        ] {
            let d = diff(&ids(a), &ids(b));
            assert_eq!(d.counts(), counts, "{a} -> {b}");
            assert_eq!(d.reorder_only, reorder);
        }
    }
    #[test]
    fn exhaustive_occurrence_round_trip() {
        fn sequence(mut n: usize) -> Vec<String> {
            let mut v = vec![];
            while n > 0 {
                v.push((n % 3).to_string());
                n /= 3;
            }
            v
        }
        for a in 0..120 {
            for b in 0..120 {
                let (old, new) = (sequence(a), sequence(b));
                let d = diff(&old, &new);
                assert_eq!(d, diff(&old, &new));
                let mut reconstructed = vec![String::new(); new.len()];
                for &(i, j) in &d.common {
                    reconstructed[j] = old[i].clone();
                }
                for &j in &d.added {
                    reconstructed[j] = new[j].clone();
                }
                assert_eq!(reconstructed, new);
                assert_eq!(d.common.len() + d.removed.len(), old.len());
                let stable: Vec<_> = d.common.iter().filter(|p| !d.moved.contains(p)).collect();
                assert!(
                    stable
                        .windows(2)
                        .all(|p| p[0].0 < p[1].0 && p[0].1 < p[1].1)
                );
            }
        }
    }
    #[test]
    fn high_churn_5000_performance() {
        let old: Vec<_> = (0..5000).map(|i| format!("video-{i}")).collect();
        let new: Vec<_> = (1000..6000).rev().map(|i| format!("video-{i}")).collect();
        let start = std::time::Instant::now();
        let result = diff(&old, &new);
        let elapsed = start.elapsed();
        assert_eq!(result.counts(), (1000, 1000, 3999));
        eprintln!("snapshot diff 5000 high-churn: {elapsed:?}");
        if !cfg!(debug_assertions) {
            assert!(elapsed < std::time::Duration::from_millis(100));
        }
    }
}
