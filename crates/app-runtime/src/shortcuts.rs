//! Typed shortcut catalogue, canonical bindings and conflict-safe settings edits.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Action {
    PlayPause,
    Next,
    Previous,
    SeekForward,
    SeekBack,
    VolumeUp,
    VolumeDown,
    Mute,
    Like,
    Shuffle,
    Repeat,
    Home,
    Search,
    Library,
    Stats,
    Dj,
    Settings,
    Back,
    Forward,
    Filter,
    Mini,
    Queue,
    NowPlaying,
}

pub const ALL: [Action; 23] = [
    Action::PlayPause,
    Action::Next,
    Action::Previous,
    Action::SeekForward,
    Action::SeekBack,
    Action::VolumeUp,
    Action::VolumeDown,
    Action::Mute,
    Action::Like,
    Action::Shuffle,
    Action::Repeat,
    Action::Home,
    Action::Search,
    Action::Library,
    Action::Stats,
    Action::Dj,
    Action::Settings,
    Action::Back,
    Action::Forward,
    Action::Filter,
    Action::Mini,
    Action::Queue,
    Action::NowPlaying,
];

impl Action {
    pub fn id(self) -> &'static str {
        self.info().0
    }
    pub fn label(self) -> &'static str {
        self.info().1
    }
    pub fn default_binding(self) -> &'static str {
        self.info().2
    }
    fn info(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::PlayPause => ("play_pause", "Play/pause", "Space"),
            Self::Next => ("next", "Next", "Ctrl+Right"),
            Self::Previous => ("previous", "Previous", "Ctrl+Left"),
            Self::SeekForward => ("seek_forward", "Seek forward 10 s", "Shift+Right"),
            Self::SeekBack => ("seek_back", "Seek back 10 s", "Shift+Left"),
            Self::VolumeUp => ("volume_up", "Volume up 5 %", "Ctrl+Up"),
            Self::VolumeDown => ("volume_down", "Volume down 5 %", "Ctrl+Down"),
            Self::Mute => ("mute", "Mute toggle", "Ctrl+M"),
            Self::Like => ("like", "Like/unlike current track", "Ctrl+D"),
            Self::Shuffle => ("shuffle", "Shuffle toggle", "Ctrl+S"),
            Self::Repeat => ("repeat", "Repeat cycle", "Ctrl+R"),
            Self::Home => ("home", "Go to Home", "Ctrl+1"),
            Self::Search => ("search", "Go to Search", "Ctrl+L"),
            Self::Library => ("library", "Go to Library", "Ctrl+2"),
            Self::Stats => ("stats", "Go to Stats", "Ctrl+3"),
            Self::Dj => ("dj", "Go to DJ", "Ctrl+4"),
            Self::Settings => ("settings", "Go to Settings", "Ctrl+5"),
            Self::Back => ("back", "Back", "Alt+Left"),
            Self::Forward => ("forward", "Forward", "Alt+Right"),
            Self::Filter => ("filter", "Filter in page", "Ctrl+F"),
            Self::Mini => ("mini", "Toggle mini player", "Ctrl+Shift+M"),
            Self::Queue => ("queue", "Show queue", "Ctrl+Q"),
            Self::NowPlaying => ("now_playing", "Open Now Playing", ""),
        }
    }
    pub fn parse(id: &str) -> Option<Self> {
        ALL.into_iter().find(|a| a.id() == id)
    }
    pub fn group(self) -> &'static str {
        if self <= Self::Repeat {
            "Playback"
        } else if self <= Self::Filter {
            "Navigation"
        } else {
            "Window"
        }
    }
    pub fn global(self) -> bool {
        matches!(
            self,
            Self::PlayPause
                | Self::Next
                | Self::Previous
                | Self::VolumeUp
                | Self::VolumeDown
                | Self::Mute
                | Self::Like
                | Self::Mini
        )
    }
    pub fn mini(self) -> bool {
        self <= Self::Repeat || self == Self::Mini
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Binding {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: String,
}
impl Binding {
    pub fn parse(text: &str) -> Result<Self, &'static str> {
        let mut b = Self {
            ctrl: false,
            alt: false,
            shift: false,
            key: String::new(),
        };
        for part in text.split('+') {
            let part = part.trim().to_ascii_uppercase();
            let flag = match part.as_str() {
                "CTRL" | "CONTROL" => Some(&mut b.ctrl),
                "ALT" => Some(&mut b.alt),
                "SHIFT" => Some(&mut b.shift),
                "WIN" | "WINDOWS" | "META" | "SUPER" => {
                    return Err("Windows key combinations are reserved");
                }
                _ => None,
            };
            if let Some(flag) = flag {
                if *flag {
                    return Err("Repeated modifier");
                }
                *flag = true;
                continue;
            }
            if !b.key.is_empty() {
                return Err("Use exactly one key");
            }
            b.key = match part.as_str() {
                "SPACE" => "Space".into(),
                "LEFT" | "LEFTARROW" => "Left".into(),
                "RIGHT" | "RIGHTARROW" => "Right".into(),
                "UP" | "UPARROW" => "Up".into(),
                "DOWN" | "DOWNARROW" => "Down".into(),
                "ESC" | "ESCAPE" => "Esc".into(),
                "ENTER" | "RETURN" => "Enter".into(),
                "TAB" => "Tab".into(),
                "DEL" | "DELETE" => "Delete".into(),
                "HOME" => "Home".into(),
                "END" => "End".into(),
                "PAGEUP" => "PageUp".into(),
                "PAGEDOWN" => "PageDown".into(),
                "INSERT" => "Insert".into(),
                "BACKSPACE" => "Backspace".into(),
                _ if part.len() == 1 && part.as_bytes()[0].is_ascii_alphanumeric() => part,
                _ if part
                    .strip_prefix('F')
                    .and_then(|s| s.parse::<u8>().ok())
                    .is_some_and(|n| (1..=12).contains(&n)) =>
                {
                    format!("F{}", part[1..].parse::<u8>().unwrap())
                }
                _ => return Err("Unsupported key"),
            };
        }
        if b.key.is_empty() {
            return Err("Use exactly one key");
        }
        if matches!(b.key.as_str(), "Esc" | "Enter" | "Tab")
            || (b.alt && matches!(b.key.as_str(), "F4" | "Space"))
            || (b.ctrl && b.alt && b.key == "Delete")
            || (!b.ctrl && !b.alt && !b.shift && b.key == "F10")
        {
            return Err("Reserved for the system or keyboard navigation");
        }
        if !b.ctrl
            && !b.alt
            && b.key != "Space"
            && !(b.key.starts_with('F') && b.key.len() > 1)
            && !(b.shift && matches!(b.key.as_str(), "Left" | "Right" | "Up" | "Down"))
        {
            return Err("Include Control or Alt");
        }
        Ok(b)
    }
    pub fn canonical(&self) -> String {
        format!(
            "{}{}{}{}",
            if self.ctrl { "Ctrl+" } else { "" },
            if self.alt { "Alt+" } else { "" },
            if self.shift { "Shift+" } else { "" },
            self.key
        )
    }
    pub fn global_valid(&self) -> bool {
        u8::from(self.ctrl) + u8::from(self.alt) + u8::from(self.shift) >= 2
    }
    pub fn valid_for(&self, action: Action) -> bool {
        self.ctrl
            || self.alt
            || !self.shift
            || !matches!(self.key.as_str(), "Left" | "Right" | "Up" | "Down")
            || matches!(action, Action::SeekBack | Action::SeekForward)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    #[serde(deserialize_with = "bindings_from_values")]
    pub bindings: BTreeMap<String, String>,
    #[serde(deserialize_with = "crate::settings::deserialize_or_default")]
    pub global_enabled: bool,
    #[serde(deserialize_with = "crate::settings::deserialize_or_default")]
    pub global_actions: BTreeSet<String>,
}
fn bindings_from_values<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<String, String>, D::Error> {
    let v = toml::Value::deserialize(d)?;
    Ok(v.as_table()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.into())))
        .collect())
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            bindings: ALL
                .into_iter()
                .map(|a| (a.id().into(), a.default_binding().into()))
                .collect(),
            global_enabled: false,
            global_actions: BTreeSet::new(),
        }
    }
}
impl Settings {
    pub fn binding(&self, a: Action) -> &str {
        self.bindings
            .get(a.id())
            .map(String::as_str)
            .unwrap_or(a.default_binding())
    }
    pub fn sanitize(&mut self) {
        let input = std::mem::take(&mut self.bindings);
        let mut used = BTreeSet::new();
        // Explicit valid bindings win over fallback defaults; never resurrect an explicit clear.
        for a in ALL {
            if let Some(s) = input.get(a.id()) {
                if s.is_empty() {
                    self.bindings.insert(a.id().into(), String::new());
                } else if let Ok(b) = Binding::parse(s)
                    && b.valid_for(a)
                    && used.insert(b.canonical())
                {
                    self.bindings.insert(a.id().into(), b.canonical());
                }
            }
        }
        for a in ALL {
            self.bindings.entry(a.id().into()).or_insert_with(|| {
                let s = a.default_binding();
                if used.insert(s.into()) {
                    s.into()
                } else {
                    String::new()
                }
            });
        }
        self.global_actions
            .retain(|id| Action::parse(id).is_some_and(Action::global));
    }
    pub fn conflict(&self, action: Action, binding: &str) -> Option<Action> {
        ALL.into_iter()
            .find(|a| *a != action && !binding.is_empty() && self.binding(*a) == binding)
    }
    pub fn assign(&mut self, action: Action, text: &str, replace: bool) -> Result<(), String> {
        let binding = if text.is_empty() {
            String::new()
        } else {
            let b = Binding::parse(text)?;
            if !b.valid_for(action) {
                return Err("Shift+arrows are reserved for seek actions".into());
            }
            b.canonical()
        };
        if let Some(other) = self.conflict(action, &binding) {
            if !replace {
                return Err(format!("Already used by {}", other.label()));
            }
            self.bindings.insert(other.id().into(), String::new());
        }
        self.bindings.insert(action.id().into(), binding);
        Ok(())
    }
    pub fn resolve(&self, b: &Binding, mini: bool) -> Option<Action> {
        ALL.into_iter()
            .find(|a| (!mini || a.mini()) && self.binding(*a) == b.canonical())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    Assign(Action, String, bool),
    Clear(Action),
    Reset(Action),
    ResetAll,
    GlobalEnabled(bool),
    Global(Action, bool),
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parser_roundtrip_aliases_and_rules() {
        for a in ALL {
            if !a.default_binding().is_empty() {
                let b = Binding::parse(a.default_binding()).unwrap();
                assert_eq!(b.canonical(), a.default_binding());
                assert_eq!(
                    Binding::parse(&b.canonical().to_ascii_lowercase()).unwrap(),
                    b
                );
            }
        }
        assert_eq!(
            Binding::parse("shift+control+m").unwrap().canonical(),
            "Ctrl+Shift+M"
        );
        for s in [
            "Alt+F4",
            "Alt+Tab",
            "Alt+Space",
            "Alt+Esc",
            "Ctrl+Esc",
            "Ctrl+Alt+Del",
            "Ctrl+Shift+Esc",
            "Win+P",
            "Meta+P",
            "F10",
            "Tab",
            "Shift+Tab",
            "Enter",
            "Esc",
            "Left",
            "Right",
            "Up",
            "Down",
            "a",
            "F",
            "1",
            "Ctrl+",
            "Ctrl+Ctrl+A",
            "Ctrl+A+B",
            "MediaPlay",
        ] {
            assert!(Binding::parse(s).is_err(), "{s}");
        }
        for s in [
            "Space",
            "F1",
            "F12",
            "Shift+Left",
            "Ctrl+A",
            "Alt+1",
            "Ctrl+Alt+DeleteX",
        ] {
            assert_eq!(Binding::parse(s).is_ok(), s != "Ctrl+Alt+DeleteX", "{s}");
        }
        assert!(
            !Binding::parse("Shift+Left")
                .unwrap()
                .valid_for(Action::Next)
        );
        assert!(!Binding::parse("Ctrl+P").unwrap().global_valid());
        assert!(Binding::parse("Ctrl+Alt+P").unwrap().global_valid());
    }
    #[test]
    fn replace_cancel_and_load() {
        let mut s = Settings::default();
        let original = s.clone();
        assert!(
            s.assign(Action::Next, "Space", false)
                .unwrap_err()
                .contains("Play/pause")
        );
        assert_eq!(s, original);
        s.assign(Action::Next, "Space", true).unwrap();
        assert_eq!(s.binding(Action::PlayPause), "");
        s.assign(Action::Next, "", false).unwrap();
        s.sanitize();
        assert_eq!(s.binding(Action::Next), "");
        let mut s: Settings = toml::from_str(
            "[bindings]\nnext = 42\nprevious = 'bogus'\nunknown = 'Ctrl+P'\nplay_pause = ''",
        )
        .unwrap();
        s.sanitize();
        assert_eq!(s.binding(Action::Next), "Ctrl+Right");
        assert_eq!(s.binding(Action::Previous), "Ctrl+Left");
        assert_eq!(s.binding(Action::PlayPause), "");
        assert_eq!(s.bindings.len(), ALL.len());
        let mut seen = BTreeSet::new();
        for b in s.bindings.values().filter(|s| !s.is_empty()) {
            assert!(seen.insert(b));
        }
    }
    #[test]
    fn unbound_survives_atomic_settings_reload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut s = crate::settings::Settings::default();
        s.shortcuts.assign(Action::PlayPause, "", false).unwrap();
        s.save(&path).unwrap();
        assert_eq!(
            crate::settings::Settings::load(&path).shortcuts,
            s.shortcuts
        );
    }
}
