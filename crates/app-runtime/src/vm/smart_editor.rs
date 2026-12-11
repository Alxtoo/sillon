//! Flat editor; nested stored rules are preserved verbatim while metadata remains editable.
use ytm_core::smart::*;
pub const FIELDS: &[&str] = &[
    "Liked",
    "In playlist",
    "In library songs",
    "Artist",
    "Title",
    "Album",
    "Duration",
    "Plays",
    "Skips",
    "Last played",
];
pub const SORTS: [Sort; 7] = [
    Sort::Random,
    Sort::MostPlayed,
    Sort::LeastPlayed,
    Sort::RecentlyPlayed,
    Sort::TitleAz,
    Sort::DurationAsc,
    Sort::DurationDesc,
];
#[derive(Clone, Debug, PartialEq)]
pub struct ConditionForm {
    pub field: usize,
    pub op: usize,
    pub value: String,
}
impl Default for ConditionForm {
    fn default() -> Self {
        Self {
            field: 0,
            op: 0,
            value: "yes".into(),
        }
    }
}
impl ConditionForm {
    pub fn operators(&self) -> Vec<String> {
        match self.field {
            0 | 2 => vec!["is"],
            1 => vec!["is in", "is not in"],
            3 => vec!["is", "is not", "contains"],
            4 => vec!["contains", "does not contain"],
            5 => vec!["is", "contains"],
            6 => vec!["shorter than", "longer than"],
            7 => vec!["at least", "at most", "exactly"],
            8 => vec!["at least", "at most"],
            9 => vec!["within days", "not within days", "never"],
            _ => vec![],
        }
        .into_iter()
        .map(str::to_owned)
        .collect()
    }
    pub fn kind(&self) -> &'static str {
        match self.field {
            0 | 2 => "bool",
            1 => "playlist",
            3..=5 => "text",
            6 => "duration",
            9 if self.op == 2 => "none",
            _ => "number",
        }
    }
    pub fn condition(&self) -> Result<Condition, String> {
        if self.kind() == "bool" && !matches!(self.value.as_str(), "yes" | "no") {
            return Err("Choose yes or no".into());
        }
        if self.op >= self.operators().len() {
            return Err("Choose an operator".into());
        }
        let n = || {
            self.value
                .trim()
                .parse::<u32>()
                .map_err(|_| "Enter a whole nonnegative number".to_owned())
        };
        Ok(match self.field {
            0 => Condition::Liked {
                value: self.value == "yes",
            },
            1 => Condition::InPlaylist {
                playlist_id: self.value.clone(),
                negate: self.op == 1,
            },
            2 => Condition::InLibrarySongs {
                value: self.value == "yes",
            },
            3 => Condition::Artist {
                op: [ArtistOp::Is, ArtistOp::IsNot, ArtistOp::Contains][self.op],
                text: self.value.clone(),
            },
            4 => Condition::Title {
                op: [TitleOp::Contains, TitleOp::NotContains][self.op],
                text: self.value.clone(),
            },
            5 => Condition::Album {
                op: [AlbumOp::Is, AlbumOp::Contains][self.op],
                text: self.value.clone(),
            },
            6 => {
                let (m, s) = self
                    .value
                    .trim()
                    .split_once(':')
                    .ok_or("Use m:ss for duration")?;
                let m = m.parse::<u32>().map_err(|_| "Use m:ss for duration")?;
                let s = s.parse::<u32>().map_err(|_| "Use m:ss for duration")?;
                if s >= 60 {
                    return Err("Seconds must be 00–59".into());
                }
                Condition::Duration {
                    op: [DurationOp::ShorterThan, DurationOp::LongerThan][self.op],
                    seconds: m
                        .checked_mul(60)
                        .and_then(|m| m.checked_add(s))
                        .ok_or("Duration is too large")?,
                }
            }
            7 => Condition::Plays {
                op: [PlaysOp::AtLeast, PlaysOp::AtMost, PlaysOp::Exactly][self.op],
                n: n()?,
            },
            8 => Condition::Skips {
                op: [SkipsOp::AtLeast, SkipsOp::AtMost][self.op],
                n: n()?,
            },
            9 => Condition::LastPlayed {
                op: match self.op {
                    0 => LastPlayedOp::WithinDays(n()?),
                    1 => LastPlayedOp::NotWithinDays(n()?),
                    _ => LastPlayedOp::Never,
                },
            },
            _ => return Err("Choose a field".into()),
        })
    }
    /// A new field starts at its first operator and default value.
    pub(crate) fn set_field(&mut self, field: usize, playlists: &[(String, String)]) {
        self.field = field;
        self.op = 0;
        self.value = match self.kind() {
            "bool" => "yes".into(),
            "playlist" => playlists.first().map(|p| p.0.clone()).unwrap_or_default(),
            "duration" => "3:00".into(),
            "number" => "1".into(),
            _ => String::new(),
        };
    }
    pub(crate) fn from_condition(c: &Condition) -> Self {
        let (field, op, value) = match c {
            Condition::Liked { value } => (0, 0, if *value { "yes" } else { "no" }.into()),
            Condition::InPlaylist {
                playlist_id,
                negate,
            } => (1, usize::from(*negate), playlist_id.clone()),
            Condition::InLibrarySongs { value } => (2, 0, if *value { "yes" } else { "no" }.into()),
            Condition::Artist { op, text } => (
                3,
                match op {
                    ArtistOp::Is => 0,
                    ArtistOp::IsNot => 1,
                    ArtistOp::Contains => 2,
                },
                text.clone(),
            ),
            Condition::Title { op, text } => {
                (4, usize::from(*op == TitleOp::NotContains), text.clone())
            }
            Condition::Album { op, text } => {
                (5, usize::from(*op == AlbumOp::Contains), text.clone())
            }
            Condition::Duration { op, seconds } => (
                6,
                usize::from(*op == DurationOp::LongerThan),
                format!("{}:{:02}", seconds / 60, seconds % 60),
            ),
            Condition::Plays { op, n } => (
                7,
                match op {
                    PlaysOp::AtLeast => 0,
                    PlaysOp::AtMost => 1,
                    PlaysOp::Exactly => 2,
                },
                n.to_string(),
            ),
            Condition::Skips { op, n } => (8, usize::from(*op == SkipsOp::AtMost), n.to_string()),
            Condition::LastPlayed { op } => match op {
                LastPlayedOp::WithinDays(n) => (9, 0, n.to_string()),
                LastPlayedOp::NotWithinDays(n) => (9, 1, n.to_string()),
                LastPlayedOp::Never => (9, 2, String::new()),
            },
        };
        Self { field, op, value }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Editor {
    pub existing: bool,
    pub name: String,
    pub mode: usize,
    pub conditions: Vec<ConditionForm>,
    pub sort: usize,
    pub limit: String,
    pub nested: Option<Group>,
    pub playlists: Vec<(String, String)>,
    pub error: String,
    pub preview: String,
    pub can_save: bool,
    /// The nested tree editor (GPUI only, see `AppModel::with_smart_tree`). When present it is
    /// the only source of the rules; Slint never enables it.
    pub tree: Option<crate::vm::smart_tree::Tree>,
    pub assistant: Option<Box<crate::vm::model::smart_assist::View>>,
}
impl Editor {
    pub fn new(r: &SmartPlaylist, playlists: Vec<(String, String)>) -> Self {
        Self {
            existing: false,
            name: r.name.clone(),
            mode: usize::from(r.root.mode == Mode::Any),
            conditions: r
                .root
                .items
                .iter()
                .filter_map(|n| {
                    if let Node::Condition(c) = n {
                        Some(ConditionForm::from_condition(c))
                    } else {
                        None
                    }
                })
                .collect(),
            sort: SORTS.iter().position(|s| s == &r.sort).unwrap_or(4),
            limit: r.limit.map(|n| n.to_string()).unwrap_or_default(),
            nested: r.nested().then(|| r.root.clone()),
            playlists,
            error: String::new(),
            preview: "Evaluating…".into(),
            can_save: false,
            tree: None,
            assistant: None,
        }
    }
    pub fn rules(&self) -> Result<SmartPlaylist, String> {
        let root = if let Some(t) = &self.tree {
            t.group()?
        } else if let Some(g) = &self.nested {
            g.clone()
        } else {
            if self.mode == 1 && self.conditions.is_empty() {
                return Err("Add a condition to a Match any group".into());
            }
            let conditions = self
                .conditions
                .iter()
                .map(|c| {
                    if c.field == 1 && !self.playlists.iter().any(|(id, _)| id == &c.value) {
                        return Err("Choose an indexed playlist".into());
                    }
                    c.condition().map(Node::Condition)
                })
                .collect::<Result<Vec<_>, _>>()?;
            Group {
                mode: if self.mode == 1 { Mode::Any } else { Mode::All },
                items: conditions,
            }
        };
        let rules = SmartPlaylist {
            version: 1,
            name: self.name.clone(),
            root,
            sort: *SORTS.get(self.sort).ok_or("Choose a sort")?,
            limit: if self.limit.trim().is_empty() {
                None
            } else {
                Some(
                    self.limit
                        .trim()
                        .parse()
                        .map_err(|_| "Limit must be a whole number")?,
                )
            },
        }
        .normalized()
        .map_err(|e| e.to_string())?;
        // The tree editor checks the store's size limit too (the flat path never has).
        if self.tree.is_some() {
            let bytes = serde_json::to_string(&rules).map_or(usize::MAX, |json| json.len());
            if bytes > MAX_JSON_BYTES {
                return Err(format!(
                    "These rules are too large to save ({bytes} bytes, at most \
                     {MAX_JSON_BYTES}). Shorten a value or remove conditions or groups."
                ));
            }
        }
        Ok(rules)
    }
    pub fn edit(&mut self, field: &str, index: usize, value: String) {
        match field {
            "name" => self.name = value,
            "sort" => self.sort = value.parse().unwrap_or(usize::MAX),
            "limit" => self.limit = value,
            _ if self.nested.is_some() || self.tree.is_some() => {}
            "mode" => self.mode = usize::from(value == "1"),
            "add" if self.conditions.len() < 50 => self.conditions.push(ConditionForm::default()),
            "remove" if index < self.conditions.len() => {
                self.conditions.remove(index);
            }
            "field" => {
                if let Some(c) = self.conditions.get_mut(index) {
                    c.set_field(value.parse().unwrap_or(0), &self.playlists);
                }
            }
            "operator" => {
                if let Some(c) = self.conditions.get_mut(index) {
                    c.op = value.parse().unwrap_or(0);
                }
            }
            "value" => {
                if let Some(c) = self.conditions.get_mut(index) {
                    c.value = value;
                }
            }
            "playlist" => {
                if let (Some(c), Some(p)) = (
                    self.conditions.get_mut(index),
                    value
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| self.playlists.get(i)),
                ) {
                    c.value = p.0.clone();
                }
            }
            _ => {}
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fields_operators_values_validation_and_nested_preservation() {
        let mut e = Editor::new(
            &SmartPlaylist::default(),
            vec![("PLtest".into(), "A playlist".into())],
        );
        e.edit("add", 0, String::new());
        for field in 0..FIELDS.len() {
            e.edit("field", 0, field.to_string());
            let form = &e.conditions[0];
            assert!(!form.operators().is_empty());
            assert_eq!(form.field, field);
            for op in 0..form.operators().len() {
                let mut c = form.clone();
                c.op = op;
                assert!(c.condition().is_ok(), "{c:?}");
            }
            assert!(e.rules().is_ok());
        }
        e.edit("field", 0, "6".into());
        e.edit("value", 0, "3:60".into());
        assert!(e.rules().is_err());
        e.edit("value", 0, "1440:00".into());
        assert!(e.rules().is_ok());
        e.edit("value", 0, "1440:01".into());
        assert!(e.rules().is_err());
        e.edit("remove", 0, String::new());
        e.edit("mode", 0, "1".into());
        assert!(e.rules().is_err());
        e.edit("mode", 0, "0".into());
        assert!(e.rules().is_ok());
        let rules = SmartPlaylist {
            root: Group {
                mode: Mode::Any,
                items: vec![Node::Group(Group {
                    mode: Mode::All,
                    items: vec![Node::Condition(Condition::Liked { value: true })],
                })],
            },
            ..Default::default()
        };
        let mut e = Editor::new(&rules, vec![]);
        e.edit("add", 0, String::new());
        e.edit("mode", 0, "0".into());
        e.edit("name", 0, "Renamed".into());
        e.edit("sort", 0, "0".into());
        e.edit("limit", 0, "20".into());
        let edited = e.rules().unwrap();
        assert_eq!(edited.root, rules.root);
        assert_eq!(edited.name, "Renamed");
        assert_eq!(edited.sort, Sort::Random);
        assert_eq!(edited.limit, Some(20));
        let encoded = Editor::new(&edited, vec![]).rules().unwrap();
        assert_eq!(encoded, edited);
    }
}
