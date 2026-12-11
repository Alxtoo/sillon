//! The search box: debounced suggestions (spec §6) and result filters.

use std::time::Duration;

use ytm_core::browse::{SearchFilter, Suggestions};

use crate::vm::rows::Row;

pub const DEBOUNCE: Duration = Duration::from_millis(150);
/// The bridge's limit (JavaScript string length = UTF-16 units).
pub const MAX_QUERY_UNITS: usize = 200;

pub fn normalize_query(text: &str) -> Option<String> {
    // Match the bridge's ECMAScript trim: preserve NEL, remove BOM.
    let q = text.trim_matches(|c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}');
    let units = q.encode_utf16().count();
    (1..=MAX_QUERY_UNITS).contains(&units).then(|| q.to_owned())
}

#[derive(Debug, Default)]
pub struct Suggest {
    seq: u64,
}

impl Suggest {
    /// Records an edit. Returns the ticket and query to fetch after `DEBOUNCE`, or None if the box is empty.
    pub fn edit(&mut self, text: &str) -> Option<(u64, String)> {
        self.seq += 1;
        normalize_query(text).map(|q| (self.seq, q))
    }

    pub fn is_current(&self, seq: u64) -> bool {
        seq == self.seq
    }

    /// Closes suggestions: anything pending for an older edit is dropped.
    pub fn cancel(&mut self) {
        self.seq += 1;
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SuggestionsView {
    pub queries: Vec<String>,
    pub rows: Vec<Row>,
}

impl From<&Suggestions> for SuggestionsView {
    fn from(s: &Suggestions) -> Self {
        Self {
            queries: s.queries.iter().take(7).cloned().collect(),
            rows: s.items.iter().take(3).map(Row::from_item).collect(),
        }
    }
}

pub const FILTERS: [(&str, Option<SearchFilter>); 6] = [
    ("All", None),
    ("Songs", Some(SearchFilter::Songs)),
    ("Videos", Some(SearchFilter::Videos)),
    ("Albums", Some(SearchFilter::Albums)),
    ("Artists", Some(SearchFilter::Artists)),
    ("Playlists", Some(SearchFilter::Playlists)),
];

pub fn filter_index(filter: Option<SearchFilter>) -> usize {
    FILTERS.iter().position(|(_, f)| *f == filter).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ytm_core::browse::{ArtistSummary, Item, SearchFilter, Suggestions};

    #[test]
    fn queries_are_trimmed_and_bounded_like_the_bridge() {
        assert_eq!(normalize_query("  daft punk \n"), Some("daft punk".into()));
        assert_eq!(normalize_query("   "), None);
        assert_eq!(normalize_query(&"a".repeat(200)), Some("a".repeat(200)));
        assert_eq!(normalize_query(&"a".repeat(201)), None);
        // 100 emoji are 200 UTF-16 units: the bridge's limit, not 100 chars.
        assert!(normalize_query(&"😀".repeat(100)).is_some());
        assert!(normalize_query(&"😀".repeat(101)).is_none());
        assert_eq!(
            normalize_query("AC/DC & \"quotes\" <x>"),
            Some("AC/DC & \"quotes\" <x>".into())
        );
    }

    #[test]
    fn bom_only_query_is_rejected_like_the_bridge() {
        assert_eq!(normalize_query("\u{feff}"), None);
    }

    #[test]
    fn nel_query_is_preserved_like_the_bridge() {
        assert_eq!(normalize_query("\u{85}"), Some("\u{85}".into()));
    }

    #[test]
    fn bom_is_trimmed_before_counting_query_units() {
        let query = "a".repeat(200);
        assert_eq!(normalize_query(&format!("\u{feff}{query}")), Some(query));
    }

    #[test]
    fn only_the_latest_edit_counts() {
        let mut s = Suggest::default();
        let (first, q) = s.edit("da").unwrap();
        assert_eq!(q, "da");
        let (second, _) = s.edit("daf").unwrap();
        assert!(!s.is_current(first) && s.is_current(second));
        assert_eq!(s.edit("  "), None, "an empty box closes suggestions");
        assert!(!s.is_current(second));
        let (third, _) = s.edit("x").unwrap();
        s.cancel();
        assert!(
            !s.is_current(third),
            "submitting cancels pending suggestions"
        );
    }

    #[test]
    fn suggestion_view_is_capped() {
        let sug = Suggestions {
            queries: (0..20).map(|i| format!("q{i}")).collect(),
            items: vec![],
        };
        assert_eq!(SuggestionsView::from(&sug).queries.len(), 7);
        assert_eq!(filter_index(Some(SearchFilter::Albums)), 3);
        assert_eq!(FILTERS[filter_index(None)].1, None);
    }

    #[test]
    fn overlong_edit_invalidates_pending_suggestions() {
        let mut s = Suggest::default();
        let (seq, _) = s.edit("valid").unwrap();
        assert_eq!(s.edit(&"a".repeat(201)), None);
        assert!(!s.is_current(seq));
        let (next, query) = s.edit(" valid ").unwrap();
        assert_ne!(seq, next);
        assert!(s.is_current(next));
        assert_eq!(query, "valid");
    }

    #[test]
    fn suggestion_rows_and_queries_preserve_order_within_caps() {
        let sug = Suggestions {
            queries: (0..10).map(|i| format!("q{i}")).collect(),
            items: (0..5)
                .map(|i| {
                    Item::Artist(ArtistSummary {
                        id: format!("UC{i}"),
                        name: format!("Artist {i}"),
                        subscribers: None,
                        thumbnail: None,
                    })
                })
                .collect(),
        };
        let view = SuggestionsView::from(&sug);
        assert_eq!(view.queries, ["q0", "q1", "q2", "q3", "q4", "q5", "q6"]);
        assert_eq!(
            view.rows
                .iter()
                .map(|row| row.id.as_str())
                .collect::<Vec<_>>(),
            ["UC0", "UC1", "UC2"]
        );
        assert_eq!(view.rows[0].title, "Artist 0");
        assert_eq!(view.rows[0].kind, crate::vm::rows::RowKind::Artist);
        assert_eq!(
            SuggestionsView::from(&Suggestions {
                queries: vec![],
                items: vec![]
            }),
            SuggestionsView::default()
        );
    }
}
