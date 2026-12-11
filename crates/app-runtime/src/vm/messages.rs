//! User-facing text for errors and notices, and the one banner to show (spec §8).

use ytm_core::bridge::{BridgeError, BridgeStatus, ErrorKind};
use ytm_core::browse_service::BrowseError;
use ytm_player::Notice;

use ytm_integrations::{
    DiscordStatus, LastfmProblem, LastfmState, LastfmStatus, LocalApiProblem, LocalApiStatus,
};

pub fn discord_text(s: DiscordStatus) -> String {
    match s {
        DiscordStatus::Off => "",
        DiscordStatus::NotConfigured => "Add your Discord application ID to config.toml to use this. Quit the app before editing it.",
        DiscordStatus::WaitingForDiscord => "Waiting for Discord to start.",
        DiscordStatus::Connected => "Showing your music on Discord.",
    }.into()
}

pub fn widget_server_text(s: LocalApiStatus) -> String {
    match s {
        LocalApiStatus::Off => "",
        LocalApiStatus::Listening => "Listening on http://127.0.0.1:9863.",
        LocalApiStatus::Failed(LocalApiProblem::InUse) => {
            "Port 9863 is in use — is Pear Desktop or YTMDesktop running?"
        }
        LocalApiStatus::Failed(LocalApiProblem::Unavailable) => {
            "The stream widget server couldn't start."
        }
    }
    .into()
}

pub fn control_pipe_text(s: LocalApiStatus) -> String {
    match s {
        LocalApiStatus::Off => "",
        LocalApiStatus::Listening => "Listening for volume control.",
        LocalApiStatus::Failed(LocalApiProblem::InUse) => {
            "Another program is using the volume control pipe name."
        }
        LocalApiStatus::Failed(LocalApiProblem::Unavailable) => {
            "The volume control pipe couldn't start."
        }
    }
    .into()
}

pub fn lastfm_text(s: &LastfmStatus) -> String {
    let mut sentences = Vec::new();
    let state = match s.state {
        LastfmState::Off => String::new(),
        LastfmState::NotConfigured => "Add your Last.fm API key and secret to config.toml to use this. Quit the app before editing it.".into(),
        LastfmState::SignedOut => "Not connected to Last.fm.".into(),
        LastfmState::Authorizing => "Approve access in your browser to finish connecting.".into(),
        LastfmState::Connected => format!("Connected as {}.", s.user.as_deref().unwrap_or_default()),
    };
    if !state.is_empty() {
        sentences.push(state);
    }
    if let Some(problem) = s.problem {
        sentences.push(
            match problem {
                LastfmProblem::Offline => "Last.fm can't be reached; scrobbles will be sent later.",
                LastfmProblem::CheckCredentials => {
                    "Last.fm rejected the API key or secret. Check config.toml."
                }
                LastfmProblem::SessionExpired => "Your Last.fm connection expired. Connect again.",
                LastfmProblem::AuthFailed => "Last.fm didn't confirm the connection. Try again.",
                LastfmProblem::AuthTimedOut => "Connecting timed out. Try again.",
                LastfmProblem::DisconnectFailed => r"Last.fm couldn't forget your connection; delete lastfm.bin in %APPDATA%\ytm-revamped.",
            }
            .into(),
        );
    }
    if s.pending > 0 {
        sentences.push(format!(
            "{} scrobble{} waiting to be sent.",
            s.pending,
            if s.pending == 1 { "" } else { "s" }
        ));
    }
    sentences.join(" ")
}

pub fn lastfm_action(s: &LastfmStatus) -> &'static str {
    match s.state {
        LastfmState::SignedOut => "connect",
        LastfmState::Authorizing => "cancel",
        LastfmState::Connected => "disconnect",
        _ => "",
    }
}

pub fn error_text(e: &BrowseError) -> String {
    match e {
        BrowseError::CursorExpired => "This list changed. Reloading it.".into(),
        BrowseError::SignedOut => "You're signed out. Sign in to see this.".into(),
        BrowseError::Decode(_) => "YouTube Music sent something this version can't read.".into(),
        BrowseError::Bridge(b) => bridge_text(b),
    }
}

fn bridge_text(e: &BridgeError) -> String {
    match e.kind() {
        ErrorKind::Network => "You're offline.".into(),
        ErrorKind::Timeout => "YouTube Music took too long to answer.".into(),
        ErrorKind::BridgeDown => "The connection to YouTube is restarting.".into(),
        ErrorKind::AuthExpired => "You're signed out. Sign in to see this.".into(),
        ErrorKind::Unplayable => "This isn't available.".into(),
        ErrorKind::Upstream => "YouTube Music returned an error. Try again later.".into(),
        ErrorKind::CursorExpired => "This list changed. Reloading it.".into(),
        ErrorKind::BadRequest | ErrorKind::Internal | ErrorKind::Other => {
            "Something went wrong.".into()
        }
    }
}

pub fn is_offline(e: &BrowseError) -> bool {
    matches!(e, BrowseError::Bridge(b) if b.kind() == ErrorKind::Network)
}

pub fn is_signed_out(e: &BrowseError) -> bool {
    matches!(e, BrowseError::SignedOut)
}

pub fn notice_text(n: &Notice) -> String {
    match n {
        Notice::NothingToRestore => "Nothing to resume from last time.".into(),
        Notice::RestoreFailed { .. } => "Couldn't restore last session's queue.".into(),
        Notice::Skipped { title, .. } => format!("Skipped \"{title}\": it can't be played."),
        Notice::PausedAfterFailures => "Paused: three tracks in a row couldn't be played.".into(),
        Notice::SignedOut => "You're signed out. Sign in to keep playing.".into(),
        Notice::RadioUnavailable => "Radio isn't available right now.".into(),
        Notice::Error { context, .. } => format!("Playback problem ({context})."),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BridgeHealth {
    #[default]
    Starting,
    Ready,
    Restarting,
    Failed,
}

impl From<&BridgeStatus> for BridgeHealth {
    fn from(s: &BridgeStatus) -> Self {
        match s {
            BridgeStatus::Starting => Self::Starting,
            BridgeStatus::Ready => Self::Ready,
            BridgeStatus::Restarting { .. } => Self::Restarting,
            BridgeStatus::Failed(_) => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BannerAction {
    SignIn,
    Retry,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BannerView {
    pub text: String,
    pub action: Option<BannerAction>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Health {
    /// A saved session exists.
    pub signed_in: bool,
    /// The bridge reported the session expired while signed in.
    pub session_expired: bool,
    /// The last network call failed with a network error.
    pub offline: bool,
    pub bridge: BridgeHealth,
    /// The player could not start (for example, libmpv is missing).
    pub player_error: Option<String>,
}

impl Health {
    /// The single most important banner, if any.
    pub fn banner(&self) -> Option<BannerView> {
        let view = |text: &str, action| {
            Some(BannerView {
                text: text.into(),
                action,
            })
        };
        if self.bridge == BridgeHealth::Failed {
            return view("The connection to YouTube stopped. Restart the app.", None);
        }
        if let Some(error) = &self.player_error {
            return Some(BannerView {
                text: format!("Playback is unavailable: {error}"),
                action: None,
            });
        }
        if !self.signed_in {
            return view("You're signed out.", Some(BannerAction::SignIn));
        }
        if self.session_expired {
            return view(
                "Your session expired. Sign in again.",
                Some(BannerAction::SignIn),
            );
        }
        if self.offline {
            return view(
                "You're offline. Showing saved pages.",
                Some(BannerAction::Retry),
            );
        }
        if self.bridge == BridgeHealth::Restarting {
            return view("Reconnecting to YouTube…", None);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ytm_core::bridge::{BridgeError, ErrorKind};
    use ytm_core::browse_service::BrowseError;

    #[test]
    fn integration_copy_and_actions_cover_every_state_problem_and_pending_count() {
        use ytm_integrations::{
            DiscordStatus as D, LastfmProblem as P, LastfmState as S, LastfmStatus,
        };
        for (state, text) in [
            (D::Off, ""),
            (
                D::NotConfigured,
                "Add your Discord application ID to config.toml to use this. Quit the app before editing it.",
            ),
            (D::WaitingForDiscord, "Waiting for Discord to start."),
            (D::Connected, "Showing your music on Discord."),
        ] {
            assert_eq!(discord_text(state), text);
        }
        for (state, widget, pipe) in [
            (LocalApiStatus::Off, "", ""),
            (
                LocalApiStatus::Listening,
                "Listening on http://127.0.0.1:9863.",
                "Listening for volume control.",
            ),
            (
                LocalApiStatus::Failed(LocalApiProblem::InUse),
                "Port 9863 is in use — is Pear Desktop or YTMDesktop running?",
                "Another program is using the volume control pipe name.",
            ),
            (
                LocalApiStatus::Failed(LocalApiProblem::Unavailable),
                "The stream widget server couldn't start.",
                "The volume control pipe couldn't start.",
            ),
        ] {
            assert_eq!(widget_server_text(state), widget);
            assert_eq!(control_pipe_text(state), pipe);
        }
        for (state, text, action) in [
            (S::Off, "", ""),
            (
                S::NotConfigured,
                "Add your Last.fm API key and secret to config.toml to use this. Quit the app before editing it.",
                "",
            ),
            (S::SignedOut, "Not connected to Last.fm.", "connect"),
            (
                S::Authorizing,
                "Approve access in your browser to finish connecting.",
                "cancel",
            ),
            (S::Connected, "Connected as synthetic-user.", "disconnect"),
        ] {
            let status = LastfmStatus {
                state,
                user: Some("synthetic-user".into()),
                ..Default::default()
            };
            assert_eq!(lastfm_text(&status), text);
            assert_eq!(lastfm_action(&status), action);
        }
        for (problem, text) in [
            (
                P::Offline,
                "Last.fm can't be reached; scrobbles will be sent later.",
            ),
            (
                P::CheckCredentials,
                "Last.fm rejected the API key or secret. Check config.toml.",
            ),
            (
                P::SessionExpired,
                "Your Last.fm connection expired. Connect again.",
            ),
            (
                P::AuthFailed,
                "Last.fm didn't confirm the connection. Try again.",
            ),
            (P::AuthTimedOut, "Connecting timed out. Try again."),
            (
                P::DisconnectFailed,
                r"Last.fm couldn't forget your connection; delete lastfm.bin in %APPDATA%\ytm-revamped.",
            ),
        ] {
            for pending in [0, 1, 2] {
                let status = LastfmStatus {
                    state: S::SignedOut,
                    problem: Some(problem),
                    pending,
                    ..Default::default()
                };
                let suffix = match pending {
                    0 => "",
                    1 => " 1 scrobble waiting to be sent.",
                    _ => " 2 scrobbles waiting to be sent.",
                };
                assert_eq!(
                    lastfm_text(&status),
                    format!("Not connected to Last.fm. {text}{suffix}")
                );
            }
        }
        for pending in [1, 2] {
            let status = LastfmStatus {
                state: S::Connected,
                user: Some("synthetic-user".into()),
                pending,
                ..Default::default()
            };
            assert_eq!(
                lastfm_text(&status),
                format!(
                    "Connected as synthetic-user. {pending} scrobble{} waiting to be sent.",
                    if pending == 1 { "" } else { "s" }
                )
            );
        }
    }

    fn remote(kind: ErrorKind) -> BrowseError {
        BrowseError::Bridge(BridgeError::Remote {
            kind,
            message: "SAPISID=fake-secret".into(),
            retryable: true,
        })
    }

    #[test]
    fn error_texts_are_plain_and_never_quote_messages() {
        for e in [
            remote(ErrorKind::Network),
            remote(ErrorKind::Upstream),
            remote(ErrorKind::Other),
            BrowseError::CursorExpired,
            BrowseError::SignedOut,
            BrowseError::Decode("SAPISID=fake".into()),
            BrowseError::Bridge(BridgeError::Timeout),
            BrowseError::Bridge(BridgeError::Down),
        ] {
            let text = error_text(&e);
            assert!(
                !text.is_empty() && !text.contains("SAPISID") && !text.contains("fake"),
                "{text}"
            );
        }
        assert!(is_offline(&remote(ErrorKind::Network)));
        assert!(!is_offline(&remote(ErrorKind::Upstream)));
        assert!(is_signed_out(&BrowseError::SignedOut));
    }

    #[test]
    fn banner_priority() {
        let mut h = Health {
            bridge: BridgeHealth::Ready,
            signed_in: true,
            ..Health::default()
        };
        assert_eq!(h.banner(), None);
        h.offline = true;
        assert_eq!(h.banner().unwrap().action, Some(BannerAction::Retry));
        h.session_expired = true;
        assert_eq!(h.banner().unwrap().action, Some(BannerAction::SignIn));
        h.signed_in = false;
        assert!(h.banner().unwrap().text.contains("signed out"));
        h.player_error = Some("libmpv-2.dll is missing".into());
        assert!(h.banner().unwrap().text.contains("libmpv-2.dll"));
        h.bridge = BridgeHealth::Failed;
        assert_eq!(h.banner().unwrap().action, None);
        let restarting = Health {
            bridge: BridgeHealth::Restarting,
            signed_in: true,
            ..Health::default()
        };
        assert!(restarting.banner().unwrap().text.contains("Reconnecting"));
        assert_eq!(
            Health {
                signed_in: true,
                ..Health::default()
            }
            .banner(),
            None,
            "starting is quiet"
        );
    }

    #[test]
    fn every_notice_has_gui_text() {
        use ytm_player::Notice;
        for n in [
            Notice::NothingToRestore,
            Notice::RestoreFailed { reason: "x".into() },
            Notice::Skipped {
                video_id: "synthetic".into(),
                title: "T".into(),
                reason: "gone".into(),
            },
            Notice::PausedAfterFailures,
            Notice::SignedOut,
            Notice::RadioUnavailable,
            Notice::Error {
                context: "load",
                message: "m".into(),
            },
        ] {
            let text = notice_text(&n);
            assert!(
                !text.is_empty() && !text.contains("ytm-revamped login"),
                "{text}"
            );
        }
    }

    #[test]
    fn bridge_statuses_map_without_exposing_failure_details() {
        for (status, expected) in [
            (BridgeStatus::Starting, BridgeHealth::Starting),
            (BridgeStatus::Ready, BridgeHealth::Ready),
            (
                BridgeStatus::Restarting { attempt: 3 },
                BridgeHealth::Restarting,
            ),
            (
                BridgeStatus::Failed("private diagnostic".into()),
                BridgeHealth::Failed,
            ),
        ] {
            assert_eq!(BridgeHealth::from(&status), expected);
        }
    }

    #[test]
    fn all_remote_kinds_and_notice_diagnostics_are_safe() {
        for kind in [
            ErrorKind::Network,
            ErrorKind::Timeout,
            ErrorKind::BridgeDown,
            ErrorKind::AuthExpired,
            ErrorKind::Unplayable,
            ErrorKind::Upstream,
            ErrorKind::CursorExpired,
            ErrorKind::BadRequest,
            ErrorKind::Internal,
            ErrorKind::Other,
        ] {
            let error = remote(kind);
            let text = error_text(&error);
            assert!(!text.is_empty() && !text.contains("SAPISID") && !text.contains("fake"));
            assert_eq!(is_offline(&error), kind == ErrorKind::Network);
        }
        assert!(is_signed_out(&BrowseError::from(BridgeError::Remote {
            kind: ErrorKind::AuthExpired,
            message: "private diagnostic".into(),
            retryable: false,
        })));
        let protocol = BrowseError::Bridge(BridgeError::Protocol("private diagnostic".into()));
        assert_eq!(error_text(&protocol), "Something went wrong.");
        assert!(!is_signed_out(&protocol));
        for notice in [
            Notice::RestoreFailed {
                reason: "private diagnostic".into(),
            },
            Notice::Skipped {
                video_id: "synthetic".into(),
                title: "T".into(),
                reason: "private diagnostic".into(),
            },
            Notice::Error {
                context: "load",
                message: "private diagnostic".into(),
            },
        ] {
            assert!(!notice_text(&notice).contains("private diagnostic"));
        }
    }
}
