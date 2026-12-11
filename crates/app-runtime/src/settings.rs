//! User settings in config.toml. Configured provider secrets are preserved and redacted in Debug.

use std::collections::HashSet;
use std::fmt;
use std::io::{self, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

pub const MAX_PINNED: usize = 50;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// mpv `audio-device` name; `None` is the system default.
    pub audio_device: Option<String>,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub mini_player: crate::mini_player::Settings,
    /// Player volume, 0–100.
    pub volume: f64,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub shortcuts: crate::shortcuts::Settings,
    /// Loudness normalization (spec §5.1), on by default.
    pub normalization: bool,
    #[serde(default, deserialize_with = "deserialize_or_default")]
    pub audio_studio: ytm_player::StudioSettings,
    #[serde(default)]
    pub listening_history: bool,
    #[serde(default, deserialize_with = "deserialize_or_default")]
    pub dj: ytm_core::dj::Knobs,
    #[serde(default, deserialize_with = "deserialize_or_default")]
    pub dj_prompts: crate::ai::Settings,
    /// Smart DJ source IDs are local and scoped to a hashed account.
    #[serde(default, deserialize_with = "deserialize_or_default")]
    pub dj_sources: std::collections::BTreeMap<String, String>,
    #[serde(default, deserialize_with = "deserialize_or_default")]
    pub shuffle_mode: ytm_player::ShuffleMode,
    /// Playlists pinned to the sidebar, in order.
    pub pinned: Vec<Pinned>,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub appearance: AppearanceSettings,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub integrations: IntegrationSettings,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub extensions: ytm_extensions::manifest::Preferences,
    /// Check GitHub for a new release 15 s after start and then daily (crate::updates).
    /// Written only when off, so f7e0f81 rollback files round-trip; a rollback turns it back on.
    #[serde(
        deserialize_with = "deserialize_or_true",
        skip_serializing_if = "Clone::clone"
    )]
    pub check_updates: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IntegrationSettings {
    #[serde(deserialize_with = "deserialize_or_true")]
    pub media_controls: bool,
    #[serde(deserialize_with = "deserialize_or_true")]
    pub tray: bool,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub close_to_tray: bool,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub discord: DiscordSettings,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub lastfm: LastfmSettings,
    /// Amuse / Pear Desktop compatible stream widget server (docs/local-apis.md).
    /// Written only when on, so f7e0f81 rollback files round-trip; a rollback turns it off.
    #[serde(
        deserialize_with = "deserialize_or_default",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub widget_server: bool,
    /// Toolbelt volume control pipe (docs/local-apis.md). Written only when on, as above.
    #[serde(
        deserialize_with = "deserialize_or_default",
        skip_serializing_if = "std::ops::Not::not"
    )]
    pub control_pipe: bool,
}

impl Default for IntegrationSettings {
    fn default() -> Self {
        Self {
            media_controls: true,
            tray: true,
            close_to_tray: false,
            discord: DiscordSettings::default(),
            lastfm: LastfmSettings::default(),
            widget_server: false,
            control_pipe: false,
        }
    }
}

impl IntegrationSettings {
    pub fn to_config(&self) -> ytm_integrations::IntegrationConfig {
        use ytm_integrations::{
            DiscordConfig, IntegrationConfig, LastfmConfig, LastfmCredentials, PausedPresence,
        };
        IntegrationConfig {
            media_controls: self.media_controls,
            discord: DiscordConfig {
                enabled: self.discord.enabled,
                app_id: self
                    .discord
                    .configured()
                    .then(|| self.discord.app_id.clone()),
                when_paused: match self.discord.when_paused {
                    WhenPaused::Clear => PausedPresence::Clear,
                    WhenPaused::Paused => PausedPresence::ShowPaused,
                },
            },
            lastfm: LastfmConfig {
                enabled: self.lastfm.enabled,
                credentials: self.lastfm.configured().then(|| LastfmCredentials {
                    api_key: self.lastfm.api_key.clone(),
                    api_secret: self.lastfm.api_secret.clone(),
                }),
            },
            widget_server: self.widget_server,
            control_pipe: self.control_pipe,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiscordSettings {
    #[serde(deserialize_with = "deserialize_or_default")]
    pub enabled: bool,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub app_id: String,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub when_paused: WhenPaused,
}

impl DiscordSettings {
    pub fn configured(&self) -> bool {
        (17..=20).contains(&self.app_id.len()) && self.app_id.bytes().all(|b| b.is_ascii_digit())
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WhenPaused {
    #[default]
    Clear,
    Paused,
}

#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LastfmSettings {
    #[serde(deserialize_with = "deserialize_or_default")]
    pub enabled: bool,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub api_key: String,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub api_secret: String,
}

impl LastfmSettings {
    pub fn configured(&self) -> bool {
        [&self.api_key, &self.api_secret]
            .into_iter()
            .all(|value| value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit()))
    }
}

impl fmt::Debug for LastfmSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LastfmSettings")
            .field("enabled", &self.enabled)
            .field(
                "api_key",
                &format_args!("<{} chars>", self.api_key.chars().count()),
            )
            .field("api_secret", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppearanceSettings {
    #[serde(deserialize_with = "deserialize_or_default")]
    pub theme: String,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub accent: String,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub accent_source: AccentSource,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub density: Density,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub radius: Radius,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub text_scale: u16,
    #[serde(deserialize_with = "deserialize_or_default")]
    pub motion: Motion,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Motion {
    #[default]
    System,
    Reduced,
    Full,
}

impl Motion {
    pub fn from_id(id: &str) -> Self {
        match id {
            "reduced" => Self::Reduced,
            "full" => Self::Full,
            _ => Self::System,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Reduced => "reduced",
            Self::Full => "full",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    #[default]
    Comfortable,
    Compact,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccentSource {
    #[default]
    Fixed,
    Artwork,
}

impl AccentSource {
    pub fn from_id(id: &str) -> Self {
        if id == "artwork" {
            Self::Artwork
        } else {
            Self::Fixed
        }
    }
}

impl Density {
    pub fn from_id(id: &str) -> Self {
        if id == "compact" {
            Self::Compact
        } else {
            Self::Comfortable
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Radius {
    Subtle,
    #[default]
    Default,
    Round,
}
impl Radius {
    pub fn from_id(id: &str) -> Self {
        match id {
            "subtle" => Self::Subtle,
            "round" => Self::Round,
            _ => Self::Default,
        }
    }
    pub fn step(self) -> i32 {
        match self {
            Self::Subtle => 0,
            Self::Default => 1,
            Self::Round => 2,
        }
    }
}

// Consume even non-string TOML values locally: malformed settings must never
// quarantine unrelated audio preferences or pins.
pub(crate) fn deserialize_or_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned + Default,
{
    Ok(toml::Value::deserialize(deserializer)?
        .try_into()
        .unwrap_or_default())
}

pub(crate) fn deserialize_or_true<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(toml::Value::deserialize(deserializer)?
        .try_into()
        .unwrap_or(true))
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            theme: "midnight".into(),
            accent: "steel".into(),
            accent_source: AccentSource::Fixed,
            density: Density::Comfortable,
            radius: Radius::Default,
            text_scale: 100,
            motion: Motion::System,
        }
    }
}

impl AppearanceSettings {
    pub fn sanitize(&mut self) {
        // Nearby means within five points of the supported range; ties round down.
        self.text_scale = if (85..=125).contains(&self.text_scale) {
            [90u16, 100, 110, 120]
                .into_iter()
                .min_by_key(|v| v.abs_diff(self.text_scale))
                .unwrap()
        } else {
            100
        };

        if crate::appearance::theme_palette(&self.theme).is_none() {
            self.theme = Self::default().theme;
        }
        if crate::appearance::accent_rgb(&self.accent).is_none() {
            self.accent = Self::default().accent;
        } else if self.accent.starts_with('#') {
            self.accent.make_ascii_lowercase();
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pinned {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            audio_device: None,
            mini_player: Default::default(),
            volume: 100.0,
            shortcuts: Default::default(),
            normalization: true,
            audio_studio: Default::default(),
            listening_history: false,
            shuffle_mode: ytm_player::ShuffleMode::default(),
            dj: Default::default(),
            dj_prompts: Default::default(),
            dj_sources: Default::default(),
            pinned: Vec::new(),
            appearance: AppearanceSettings::default(),
            integrations: IntegrationSettings::default(),
            extensions: Default::default(),
            check_updates: true,
        }
    }
}

/// Playlist pages are addressed with or without YouTube's `VL` browse prefix.
pub fn canonical_playlist_id(id: &str) -> &str {
    id.strip_prefix("VL").unwrap_or(id)
}

impl Settings {
    /// A missing file gives defaults. An invalid file is moved aside (`config.toml.bad-<unix>`).
    pub fn load(path: &Path) -> Self {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Self::default(),
            Err(e) => {
                tracing::warn!(kind = ?e.kind(), "could not read settings; using defaults");
                return Self::default();
            }
        };
        match std::str::from_utf8(&bytes)
            .ok()
            .and_then(|text| toml::from_str::<Settings>(text).ok())
        {
            Some(settings) => settings.sanitized(),
            None => {
                let aside = path.with_extension(format!("toml.bad-{}", ytm_core::now_unix()));
                if let Err(e) = std::fs::rename(path, &aside) {
                    tracing::warn!(kind = ?e.kind(), "could not move invalid settings aside");
                }
                tracing::warn!("settings file was invalid; using defaults");
                Self::default()
            }
        }
    }

    /// Atomic write: a crash leaves either the old or the new file.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        std::fs::create_dir_all(parent)?;
        let text = toml::to_string_pretty(&self.clone().sanitized()).map_err(io::Error::other)?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
        tmp.write_all(text.as_bytes())?;
        tmp.as_file().sync_all()?;
        tmp.persist(path).map_err(|e| e.error)?;
        Ok(())
    }

    pub fn sanitized(mut self) -> Self {
        self.mini_player.sanitize();
        self.audio_studio.sanitize();
        self.shortcuts.sanitize();
        self.dj.normalize();
        self.dj_prompts.api_key = self.dj_prompts.api_key.trim().to_owned();
        self.dj_sources.retain(|account, id| {
            ytm_core::history::library::valid_account(account) && !id.is_empty()
        });
        self.appearance.sanitize();
        self.integrations.discord.app_id = self.integrations.discord.app_id.trim().to_owned();
        self.integrations.lastfm.api_key = self.integrations.lastfm.api_key.trim().to_owned();
        self.integrations.lastfm.api_secret = self.integrations.lastfm.api_secret.trim().to_owned();
        self.volume = if self.volume.is_finite() {
            self.volume.clamp(0.0, 100.0)
        } else {
            100.0
        };
        self.audio_device = self
            .audio_device
            .filter(|d| !d.trim().is_empty() && !d.contains('\0'));
        let mut seen = HashSet::new();
        self.pinned.retain(|p| {
            !p.id.trim().is_empty() && seen.insert(canonical_playlist_id(&p.id).to_owned())
        });
        self.pinned.truncate(MAX_PINNED);
        for pin in &mut self.pinned {
            pin.thumbnail = pin
                .thumbnail
                .take()
                .filter(|url| crate::images::sized_url(url, 1, 1).is_some());
        }
        self
    }

    pub fn is_pinned(&self, id: &str) -> bool {
        let id = canonical_playlist_id(id);
        self.pinned
            .iter()
            .any(|p| canonical_playlist_id(&p.id) == id)
    }

    /// Pins or unpins; returns whether the playlist is pinned afterwards.
    pub fn toggle_pin(&mut self, id: &str, title: &str, thumbnail: Option<String>) -> bool {
        if self.is_pinned(id) {
            let id = canonical_playlist_id(id).to_owned();
            self.pinned.retain(|p| canonical_playlist_id(&p.id) != id);
            false
        } else {
            if self.pinned.len() < MAX_PINNED {
                self.pinned.push(Pinned {
                    id: id.to_owned(),
                    title: title.to_owned(),
                    thumbnail,
                });
            }
            self.is_pinned(id)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_thumbnail_config_compatibility_and_validation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        for thumbnail in [
            None,
            Some("https://i.ytimg.com/vi/synthetic/art.jpg"),
            Some(""),
            Some("http://i.ytimg.com/art.jpg"),
            Some("https://invalid.example/art.jpg"),
        ] {
            let mut config = "[[pinned]]\nid = 'PLsynthetic'\ntitle = 'Synthetic'\n".to_owned();
            if let Some(url) = thumbnail {
                config.push_str(&format!("thumbnail = '{url}'\n"));
            }
            std::fs::write(&path, config).unwrap();
            let settings = Settings::load(&path);
            assert_eq!(settings.pinned.len(), 1);
            assert_eq!(settings.pinned[0].id, "PLsynthetic");
            assert_eq!(settings.pinned[0].title, "Synthetic");
            settings.save(&path).unwrap();
            let saved = std::fs::read_to_string(&path).unwrap();
            let valid = thumbnail.filter(|url| crate::images::sized_url(url, 1, 1).is_some());
            assert_eq!(saved.contains("thumbnail ="), valid.is_some());
            if let Some(url) = valid {
                assert!(saved.contains(url));
            }
            assert_eq!(Settings::load(&path), settings);
        }
    }

    #[test]
    fn integrations_default_and_round_trip() {
        let d = IntegrationSettings::default();
        assert!(d.media_controls && d.tray && !d.close_to_tray);
        assert!(!d.discord.enabled && !d.lastfm.enabled);
        assert!(!d.widget_server && !d.control_pipe);
        assert_eq!(d.discord.when_paused, WhenPaused::Clear);
        assert!(d.discord.app_id.is_empty());
        assert!(d.lastfm.api_key.is_empty() && d.lastfm.api_secret.is_empty());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let mut s = Settings::default();
        s.integrations.media_controls = false;
        s.integrations.tray = false;
        s.integrations.close_to_tray = true;
        s.integrations.widget_server = true;
        s.integrations.control_pipe = true;
        s.integrations.discord = DiscordSettings {
            enabled: true,
            app_id: "123456789012345678".into(),
            when_paused: WhenPaused::Paused,
        };
        s.integrations.lastfm = LastfmSettings {
            enabled: true,
            api_key: "fake-api-key".into(),
            api_secret: "fake-api-secret".into(),
        };
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path), s);
    }

    #[test]
    fn integration_default_true_flags_preserve_valid_siblings() {
        for field in ["media_controls", "tray"] {
            let sibling = if field == "tray" {
                "media_controls"
            } else {
                "tray"
            };
            for (value, expected) in [
                (None, true),
                (Some("\"yes\""), true),
                (Some("7"), true),
                (Some("[]"), true),
                (Some("{}"), true),
                (Some("true"), true),
                (Some("false"), false),
            ] {
                let dir = tempfile::tempdir().unwrap();
                let path = dir.path().join("config.toml");
                let assignment = value
                    .map(|v| format!("{field} = {v}\n"))
                    .unwrap_or_default();
                let text = format!(
                    "volume = 40.0\n[integrations]\n{assignment}{sibling} = false\nclose_to_tray = true\n[integrations.discord]\nenabled = true\n"
                );
                std::fs::write(&path, &text).unwrap();
                let s = Settings::load(&path);
                let flags = &s.integrations;
                let (actual, other) = if field == "tray" {
                    (flags.tray, flags.media_controls)
                } else {
                    (flags.media_controls, flags.tray)
                };
                assert_eq!(actual, expected, "{field}: {value:?}");
                assert!(!other && flags.close_to_tray && flags.discord.enabled);
                // A section written before the local API switches existed keeps them off.
                assert!(!flags.widget_server && !flags.control_pipe);
                assert_eq!(s.volume, 40.0);
                assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
                assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
            }
        }
    }

    #[test]
    fn malformed_integration_values_fall_back_individually_and_keep_the_file() {
        let valid = r#"
volume = 40.0
[integrations]
close_to_tray = true
widget_server = true
control_pipe = true
[integrations.discord]
enabled = true
app_id = "123456789012345678"
when_paused = "paused"
[integrations.lastfm]
enabled = true
api_key = "fake-api-key"
api_secret = "fake-api-secret"
"#;
        for (section, field) in [
            ("", "close_to_tray"),
            ("", "widget_server"),
            ("", "control_pipe"),
            ("discord", "enabled"),
            ("discord", "app_id"),
            ("discord", "when_paused"),
            ("lastfm", "enabled"),
            ("lastfm", "api_key"),
            ("lastfm", "api_secret"),
        ] {
            let mut input: toml::Value = toml::from_str(valid).unwrap();
            let mut expected = Settings {
                volume: 40.0,
                integrations: IntegrationSettings {
                    close_to_tray: true,
                    widget_server: true,
                    control_pipe: true,
                    discord: DiscordSettings {
                        enabled: true,
                        app_id: "123456789012345678".into(),
                        when_paused: WhenPaused::Paused,
                    },
                    lastfm: LastfmSettings {
                        enabled: true,
                        api_key: "fake-api-key".into(),
                        api_secret: "fake-api-secret".into(),
                    },
                    ..Default::default()
                },
                ..Default::default()
            };
            let target = if section.is_empty() {
                &mut input["integrations"]
            } else {
                &mut input["integrations"][section]
            };
            target[field] = toml::Value::Integer(7);
            match (section, field) {
                ("", "close_to_tray") => expected.integrations.close_to_tray = false,
                ("", "widget_server") => expected.integrations.widget_server = false,
                ("", "control_pipe") => expected.integrations.control_pipe = false,
                ("discord", "enabled") => expected.integrations.discord.enabled = false,
                ("discord", "app_id") => expected.integrations.discord.app_id.clear(),
                ("discord", "when_paused") => {
                    expected.integrations.discord.when_paused = WhenPaused::Clear
                }
                ("lastfm", "enabled") => expected.integrations.lastfm.enabled = false,
                ("lastfm", "api_key") => expected.integrations.lastfm.api_key.clear(),
                ("lastfm", "api_secret") => expected.integrations.lastfm.api_secret.clear(),
                _ => unreachable!(),
            }
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.toml");
            let text = toml::to_string(&input).unwrap();
            std::fs::write(&path, &text).unwrap();
            assert_eq!(Settings::load(&path), expected, "{section}.{field}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn malformed_integration_sections_and_unknown_enum_keep_siblings() {
        for text in [
            "integrations = 7\nvolume = 40.0",
            "volume = 40.0\n[integrations]\ndiscord = []\nlastfm = false",
            "volume = 40.0\n[integrations.discord]\nwhen_paused = 'unknown'",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.toml");
            std::fs::write(&path, text).unwrap();
            let s = Settings::load(&path);
            assert_eq!(s.integrations, IntegrationSettings::default());
            assert_eq!(s.volume, 40.0);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn old_config_without_integrations_gets_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "volume = 55.0\nnormalization = false\n").unwrap();
        let s = Settings::load(&path);
        assert_eq!(s.integrations, IntegrationSettings::default());
        assert_eq!(s.shuffle_mode, ytm_player::ShuffleMode::Balanced);
        assert_eq!(s.volume, 55.0);
        assert!(!s.normalization);
    }

    #[test]
    fn configured_checks_shapes() {
        for (app_id, expected) in [
            ("", false),
            ("1234567890123456", false),
            ("12345678901234567", true),
            ("12345678901234567890", true),
            ("123456789012345678901", false),
            ("12345678901234567x", false),
            ("1234567890123456é", false),
        ] {
            let d = DiscordSettings {
                app_id: app_id.into(),
                ..Default::default()
            };
            assert_eq!(d.configured(), expected, "{app_id}");
        }
        // Synthetic hex strings only; these are not application credentials.
        let valid = "0123456789ABCDEF0123456789abcdef";
        for (value, expected) in [
            ("", false),
            (valid, true),
            (&valid[..31], false),
            ("0123456789abcdef0123456789abcdef0", false),
            ("g123456789abcdef0123456789abcdef", false),
            ("é23456789abcdef0123456789abcdef", false),
        ] {
            for change_key in [false, true] {
                let l = LastfmSettings {
                    enabled: false,
                    api_key: if change_key { value } else { valid }.into(),
                    api_secret: if change_key { valid } else { value }.into(),
                };
                assert_eq!(l.configured(), expected);
            }
        }
    }

    #[test]
    fn lastfm_secret_never_appears_in_debug() {
        let mut s = Settings::default();
        s.integrations.lastfm.api_key = "fake-api-key".into();
        s.integrations.lastfm.api_secret = "fake-api-secret".into();
        for text in [
            format!("{s:?}"),
            format!("{s:#?}"),
            format!("{:?}", s.integrations.lastfm),
        ] {
            assert!(!text.contains("fake-api-secret"));
            assert!(!text.contains("fake-api-key"));
            assert!(text.contains("<redacted>"));
            assert!(text.contains("<12 chars>"));
        }
    }

    #[test]
    fn sanitize_trims_integration_ids() {
        let mut s = Settings::default();
        s.integrations.discord.app_id = " 123456789012345678 \n".into();
        s.integrations.lastfm.api_key = " fake-api-key ".into();
        s.integrations.lastfm.api_secret = "\t fake-api-secret \n".into();
        let s = s.sanitized();
        assert_eq!(s.integrations.discord.app_id, "123456789012345678");
        assert_eq!(s.integrations.lastfm.api_key, "fake-api-key");
        assert_eq!(s.integrations.lastfm.api_secret, "fake-api-secret");
    }

    #[test]
    fn listening_history_is_opt_in_and_round_trips() {
        assert!(
            !toml::from_str::<Settings>("volume = 37")
                .unwrap()
                .listening_history
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let s = Settings {
            listening_history: true,
            ..Default::default()
        };
        s.save(&path).unwrap();
        assert!(Settings::load(&path).listening_history);
    }

    #[test]
    fn check_updates_defaults_on_and_round_trips() {
        assert!(Settings::default().check_updates);
        assert!(
            toml::from_str::<Settings>("volume = 37")
                .unwrap()
                .check_updates
        );
        assert!(
            toml::from_str::<Settings>("check_updates = \"no\"")
                .unwrap()
                .check_updates
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let s = Settings {
            check_updates: false,
            ..Default::default()
        };
        s.save(&path).unwrap();
        assert!(!Settings::load(&path).check_updates);
    }

    #[test]
    fn missing_file_gives_defaults_and_round_trip_preserves_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        assert_eq!(Settings::load(&path), Settings::default());
        let mut s = Settings {
            shuffle_mode: ytm_player::ShuffleMode::Random,
            audio_device: Some("wasapi/{fake}".into()),
            volume: 42.0,
            normalization: false,
            audio_studio: ytm_player::StudioSettings {
                enabled: true,
                preamp: -3.,
                bands: [1.5; 10],
                selected_preset: ytm_player::studio::CUSTOM.into(),
                ..Default::default()
            },
            ..Settings::default()
        };
        s.shortcuts
            .assign(crate::shortcuts::Action::Next, "", false)
            .unwrap();
        s.toggle_pin("VLPLfake", "Fake list", None);
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path), s);
    }

    #[test]
    fn shuffle_mode_missing_unknown_or_malformed_preserves_other_settings() {
        for value in [
            "",
            "shuffle_mode = 'future'",
            "shuffle_mode = 7",
            "shuffle_mode = ['random']",
        ] {
            let settings: Settings =
                toml::from_str(&format!("volume = 37\nnormalization = false\n{value}")).unwrap();
            assert_eq!(settings.shuffle_mode, ytm_player::ShuffleMode::Balanced);
            assert_eq!(settings.volume, 37.);
            assert!(!settings.normalization);
        }
        for mode in [
            ytm_player::ShuffleMode::Random,
            ytm_player::ShuffleMode::Balanced,
            ytm_player::ShuffleMode::Discovery,
        ] {
            let settings = Settings {
                shuffle_mode: mode,
                ..Default::default()
            };
            let encoded = toml::to_string(&settings).unwrap();
            assert_eq!(toml::from_str::<Settings>(&encoded).unwrap(), settings);
        }
    }

    #[test]
    fn invalid_file_is_moved_aside_and_defaults_are_used() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "volume = [not valid").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        assert!(!path.exists());
        let aside: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("config.toml.bad-")
            })
            .collect();
        assert_eq!(aside.len(), 1);
    }

    #[test]
    fn invalid_utf8_is_moved_aside_and_preserved_after_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let invalid = [0xff, 0xfe, 0x00];
        std::fs::write(&path, invalid).unwrap();

        let settings = Settings::load(&path);
        assert_eq!(settings, Settings::default());
        assert!(!path.exists());
        let aside: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(Result::unwrap)
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("config.toml.bad-")
            })
            .collect();
        assert_eq!(aside.len(), 1);
        assert_eq!(std::fs::read(aside[0].path()).unwrap(), invalid);

        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path), settings);
        assert_eq!(std::fs::read(aside[0].path()).unwrap(), invalid);
    }

    #[test]
    fn sanitize_clamps_and_dedupes() {
        let mut s = Settings {
            volume: f64::NAN,
            audio_device: Some("  ".into()),
            ..Settings::default()
        };
        for i in 0..60 {
            s.pinned.push(Pinned {
                id: format!("PL{i}"),
                title: "t".into(),
                thumbnail: None,
            });
        }
        s.pinned.push(Pinned {
            id: "PL1".into(),
            title: "dup".into(),
            thumbnail: None,
        });
        s.pinned.push(Pinned {
            id: " ".into(),
            title: "blank".into(),
            thumbnail: None,
        });
        let s = s.sanitized();
        assert_eq!(s.volume, 100.0);
        assert_eq!(s.audio_device, None);
        assert_eq!(s.pinned.len(), MAX_PINNED);
        assert_eq!(
            Settings {
                volume: 150.0,
                ..Settings::default()
            }
            .sanitized()
            .volume,
            100.0
        );
        assert_eq!(
            Settings {
                volume: -3.0,
                ..Settings::default()
            }
            .sanitized()
            .volume,
            0.0
        );
    }

    #[test]
    fn pins_treat_vl_and_bare_ids_as_one_playlist() {
        let mut s = Settings::default();
        assert!(s.toggle_pin("VLPLx", "X", None));
        assert!(s.is_pinned("PLx"));
        assert!(!s.toggle_pin("PLx", "X", None));
        assert!(!s.is_pinned("VLPLx"));
    }

    #[test]
    fn saving_replaces_existing_file_with_sanitized_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/config.toml");
        Settings::default().save(&path).unwrap();
        let settings = Settings {
            volume: f64::INFINITY,
            audio_device: Some("invalid\0device".into()),
            normalization: false,
            pinned: vec![
                Pinned {
                    id: "VLPLx".into(),
                    title: "First".into(),
                    thumbnail: None,
                },
                Pinned {
                    id: "PLx".into(),
                    title: "Duplicate".into(),
                    thumbnail: None,
                },
                Pinned {
                    id: " ".into(),
                    title: "Blank".into(),
                    thumbnail: None,
                },
            ],
            ..Settings::default()
        };
        settings.save(&path).unwrap();
        let loaded = Settings::load(&path);
        assert_eq!(loaded.volume, 100.0);
        assert_eq!(loaded.audio_device, None);
        assert!(!loaded.normalization);
        assert_eq!(
            loaded.pinned,
            vec![Pinned {
                id: "VLPLx".into(),
                title: "First".into(),
                thumbnail: None,
            }]
        );
    }

    #[test]
    fn pin_limit_still_allows_unpinning() {
        let mut settings = Settings::default();
        for i in 0..MAX_PINNED {
            assert!(settings.toggle_pin(&format!("PL{i}"), "Fake", None));
        }
        assert!(!settings.toggle_pin("PLextra", "Extra", None));
        assert!(!settings.toggle_pin("VLPL0", "Fake", None));
        assert!(settings.toggle_pin("PLextra", "Extra", None));
        assert_eq!(settings.pinned.len(), MAX_PINNED);
    }
}

#[cfg(test)]
mod integration_config_tests {
    use super::*;
    #[test]
    fn config_maps_flags_and_only_configured_credentials() {
        let mut settings = IntegrationSettings::default();
        let config = settings.to_config();
        assert!(config.media_controls);
        assert!(!config.widget_server && !config.control_pipe);
        assert!(config.discord.app_id.is_none() && config.lastfm.credentials.is_none());
        settings.media_controls = false;
        settings.widget_server = true;
        settings.control_pipe = true;
        settings.discord.enabled = true;
        settings.discord.when_paused = WhenPaused::Paused;
        settings.discord.app_id = "12345678901234567".into();
        settings.lastfm.enabled = true;
        // Synthetic hexadecimal application credentials, never sent anywhere.
        settings.lastfm.api_key = "a".repeat(32);
        settings.lastfm.api_secret = "b".repeat(32);
        let config = settings.to_config();
        assert!(!config.media_controls);
        assert!(config.widget_server && config.control_pipe);
        assert!(config.discord.enabled && config.lastfm.enabled);
        assert_eq!(
            config.discord.app_id.as_deref(),
            Some(settings.discord.app_id.as_str())
        );
        assert_eq!(
            config.discord.when_paused,
            ytm_integrations::PausedPresence::ShowPaused
        );
        let credentials = config.lastfm.credentials.unwrap();
        assert!(
            credentials.api_key == settings.lastfm.api_key
                && credentials.api_secret == settings.lastfm.api_secret
        );
        settings.discord.app_id = "invalid".into();
        settings.lastfm.api_secret = "invalid".into();
        let config = settings.to_config();
        assert!(config.discord.app_id.is_none() && config.lastfm.credentials.is_none());
    }
}

#[cfg(test)]
mod dj_tests {
    use super::*;
    #[test]
    fn dj_settings_roundtrip_old_defaults_and_invalid_values() {
        let old: Settings = toml::from_str("volume = 80\n").unwrap();
        assert_eq!(old.dj, ytm_core::dj::Knobs::default());
        let mut s = Settings::default();
        s.dj.discovery = 4;
        s.dj.spacing = 8;
        s.dj.skipped = ytm_core::dj::Skipped::Exclude;
        s.dj.prefer_liked = false;
        s.dj.tag_pool = true;
        s.dj.pool_tags = vec!["workout".into()];
        s.dj.preferred_tags = vec!["calm".into()];
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic.toml");
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path).dj, s.dj);
        s.dj.discovery = 200;
        s.dj.spacing = 99;
        let s = s.sanitized();
        assert_eq!(s.dj.discovery, 4);
        assert_eq!(s.dj.spacing, 4);
        let malformed: Settings = toml::from_str("[dj]\ndiscovery = 'invalid'\n").unwrap();
        assert_eq!(malformed.dj, ytm_core::dj::Knobs::default());
    }
}
