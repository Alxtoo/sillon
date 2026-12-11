//! Integration configuration and status, independent of the UI.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IntegrationConfig {
    pub media_controls: bool,
    pub discord: DiscordConfig,
    pub lastfm: LastfmConfig,
    /// Read-only Amuse / Pear Desktop compatible HTTP server on 127.0.0.1:9863.
    pub widget_server: bool,
    /// Toolbelt volume control named pipe.
    pub control_pipe: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DiscordConfig {
    pub enabled: bool,
    pub app_id: Option<String>,
    pub when_paused: PausedPresence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PausedPresence {
    #[default]
    Clear,
    ShowPaused,
}

#[derive(Clone, PartialEq, Eq, Default)]
pub struct LastfmConfig {
    pub enabled: bool,
    pub credentials: Option<LastfmCredentials>,
}

impl fmt::Debug for LastfmConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LastfmConfig")
            .field("enabled", &self.enabled)
            .field("credentials", &self.credentials)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct LastfmCredentials {
    pub api_key: String,
    pub api_secret: String,
}

impl fmt::Debug for LastfmCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LastfmCredentials")
            .field("api_key", &self.api_key)
            .field("api_secret", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IntegrationStatus {
    pub discord: DiscordStatus,
    pub lastfm: LastfmStatus,
    pub widget_server: LocalApiStatus,
    pub control_pipe: LocalApiStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LocalApiStatus {
    #[default]
    Off,
    Listening,
    Failed(LocalApiProblem),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalApiProblem {
    /// The TCP port or pipe name is held by another program.
    InUse,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DiscordStatus {
    #[default]
    Off,
    NotConfigured,
    WaitingForDiscord,
    Connected,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LastfmStatus {
    pub state: LastfmState,
    pub user: Option<String>,
    pub pending: u32,
    pub problem: Option<LastfmProblem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LastfmState {
    #[default]
    Off,
    NotConfigured,
    SignedOut,
    Authorizing,
    Connected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LastfmProblem {
    Offline,
    CheckCredentials,
    SessionExpired,
    AuthFailed,
    AuthTimedOut,
    DisconnectFailed,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_config_debug_redacts_api_secret() {
        let config = IntegrationConfig {
            lastfm: LastfmConfig {
                enabled: true,
                credentials: Some(LastfmCredentials {
                    api_key: "fake-api-key".into(),
                    api_secret: "fake-api-secret".into(),
                }),
            },
            ..Default::default()
        };
        let debug = format!("{config:?}");
        assert!(debug.contains("<redacted>"));
        assert!(!debug.contains("fake-api-secret"));
    }
}
