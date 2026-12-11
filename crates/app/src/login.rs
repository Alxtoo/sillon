//! Sign-in window: WebView2 with a throwaway profile; captures YouTube cookies once
//! the user lands on music.youtube.com, then deletes the profile.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Result;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::window::WindowBuilder;
use wry::{WebContext, WebViewBuilder};
use ytm_core::session::{Cookie, CookieJar};

/// The link behind YouTube Music's own "Sign in" button.
const SIGN_IN_URL: &str = "https://accounts.google.com/ServiceLogin?ltmpl=music&service=youtube&passive=true&continue=https%3A%2F%2Fwww.youtube.com%2Fsignin%3Faction_handle_signin%3Dtrue%26next%3Dhttps%253A%252F%252Fmusic.youtube.com%252F";
const GIVE_UP_AFTER: Duration = Duration::from_secs(15 * 60);
const POLL_EVERY: Duration = Duration::from_millis(750);

pub enum LoginOutcome {
    SignedIn(CookieJar),
    Cancelled,
}

pub fn run(profile_root: &Path) -> Result<LoginOutcome> {
    std::fs::create_dir_all(profile_root)?;
    let now = ytm_core::now_unix();
    let profile = profile_root.join(profile_name(std::process::id(), now));
    sweep_stale_profiles(profile_root, &profile, now);
    std::fs::create_dir_all(&profile)?;
    let outcome = run_window(&profile);
    remove_profile(&profile);
    outcome
}

fn profile_name(pid: u32, now: i64) -> String {
    format!("login-{pid}-{now}")
}

fn run_window(profile: &Path) -> Result<LoginOutcome> {
    let mut event_loop = EventLoopBuilder::new().build();
    let window = WindowBuilder::new()
        .with_title("Sign in to YouTube Music")
        .with_inner_size(tao::dpi::LogicalSize::new(480.0, 720.0))
        .build(&event_loop)?;
    let mut context = WebContext::new(Some(profile.to_path_buf()));
    let webview = WebViewBuilder::new_with_web_context(&mut context)
        .with_url(SIGN_IN_URL)
        .build(&window)?;

    let deadline = Instant::now() + GIVE_UP_AFTER;
    let mut next_poll = Instant::now() + POLL_EVERY;
    let mut outcome = Ok(LoginOutcome::Cancelled);
    let mut capture_errors = 0;
    event_loop.run_return(|event, _, control_flow| {
        if Instant::now() >= deadline {
            *control_flow = ControlFlow::Exit;
            return;
        }
        // Keep the scheduled poll even when unrelated window events arrive.
        *control_flow = ControlFlow::WaitUntil(next_poll.min(deadline));
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *control_flow = ControlFlow::Exit,
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => {
                match capture_decision(signed_in_jar(&webview), &mut capture_errors) {
                    Ok(Some(jar)) => {
                        outcome = Ok(LoginOutcome::SignedIn(jar));
                        *control_flow = ControlFlow::Exit;
                    }
                    Err(error) => {
                        outcome = Err(error);
                        *control_flow = ControlFlow::Exit;
                    }
                    Ok(None) => {
                        next_poll = Instant::now() + POLL_EVERY;
                        *control_flow = ControlFlow::WaitUntil(next_poll.min(deadline));
                    }
                }
            }
            _ => {}
        }
    });
    drop(webview);
    drop(window);
    outcome
}

#[derive(Debug)]
enum CaptureError {
    UrlRead,
    UrlParse,
    Cookies,
}

fn capture_decision(
    capture: std::result::Result<Option<CookieJar>, CaptureError>,
    consecutive_errors: &mut u8,
) -> Result<Option<CookieJar>> {
    match capture {
        Ok(jar) => {
            *consecutive_errors = 0;
            Ok(jar)
        }
        Err(kind) => {
            tracing::warn!(?kind, "sign-in cookie capture failed");
            *consecutive_errors = consecutive_errors.saturating_add(1);
            if *consecutive_errors >= 3 {
                anyhow::bail!("could not capture sign-in cookies after three consecutive failures");
            }
            Ok(None)
        }
    }
}

fn signed_in_jar(webview: &wry::WebView) -> std::result::Result<Option<CookieJar>, CaptureError> {
    let current_url = webview.url().map_err(|_| CaptureError::UrlRead)?;
    let current = url::Url::parse(&current_url).map_err(|_| CaptureError::UrlParse)?;
    if current.host_str() != Some("music.youtube.com") {
        return Ok(None);
    }
    let cookies = webview
        .cookies_for_url("https://music.youtube.com/")
        .map_err(|_| CaptureError::Cookies)?;
    let jar = CookieJar::new(cookies.iter().map(convert_cookie).collect());
    Ok(jar.is_signed_in(ytm_core::now_unix()).then_some(jar))
}

pub fn convert_cookie(c: &cookie::Cookie<'_>) -> Cookie {
    let domain = match c.domain() {
        Some(d) => d.trim_start_matches('.').to_ascii_lowercase(),
        None => "music.youtube.com".to_owned(),
    };
    Cookie {
        name: c.name().to_owned(),
        value: c.value().to_owned(),
        domain,
        // cookie 0.18 strips the dot, so every supplied domain gets subdomain scope.
        include_subdomains: c.domain().is_some(),
        path: c.path().unwrap_or("/").to_owned(),
        expires: c.expires_datetime().map(|t| t.unix_timestamp()),
        secure: c.secure().unwrap_or(false),
        http_only: c.http_only().unwrap_or(false),
    }
}

/// WebView2 can hold files open briefly after closing; leftovers are swept once stale.
fn remove_profile(path: &Path) {
    for _ in 0..10 {
        match std::fs::remove_dir_all(path) {
            Ok(()) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) => std::thread::sleep(Duration::from_millis(300)),
        }
    }
    tracing::warn!(
        "could not delete the temporary login profile; a later sign-in will retry once it is stale"
    );
}

pub(crate) fn sweep_stale_profiles(root: &Path, current: &Path, now: i64) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == current || !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let name = entry.file_name();
        let Some((pid, timestamp)) = name
            .to_str()
            .and_then(|name| name.strip_prefix("login-"))
            .and_then(|name| name.split_once('-'))
        else {
            continue;
        };
        if pid.is_empty()
            || !pid.bytes().all(|b| b.is_ascii_digit())
            || pid.parse::<u32>().is_err()
            || timestamp.is_empty()
            || !timestamp.bytes().all(|b| b.is_ascii_digit())
        {
            continue;
        }
        if let Ok(timestamp) = timestamp.parse::<i64>()
            && now.saturating_sub(timestamp) > 30 * 60
        {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CaptureError, capture_decision, convert_cookie, profile_name, remove_profile,
        sweep_stale_profiles,
    };

    #[test]
    fn capture_errors_abort_only_after_three_consecutive_failures() {
        let mut failures = 0;
        assert!(capture_decision(Ok(None), &mut failures).unwrap().is_none());
        for expected in 1..=2 {
            assert!(
                capture_decision(Err(CaptureError::Cookies), &mut failures)
                    .unwrap()
                    .is_none()
            );
            assert_eq!(failures, expected);
        }
        let error = capture_decision(Err(CaptureError::UrlRead), &mut failures).unwrap_err();
        assert_eq!(
            error.to_string(),
            "could not capture sign-in cookies after three consecutive failures"
        );
    }

    #[test]
    fn successful_capture_resets_errors_even_when_not_signed_in() {
        let mut failures = 0;
        capture_decision(Err(CaptureError::UrlParse), &mut failures).unwrap();
        assert!(capture_decision(Ok(None), &mut failures).unwrap().is_none());
        assert_eq!(failures, 0);
        capture_decision(Err(CaptureError::Cookies), &mut failures).unwrap();
        let jar = ytm_core::session::CookieJar::default();
        assert!(
            capture_decision(Ok(Some(jar)), &mut failures)
                .unwrap()
                .is_some()
        );
        assert_eq!(failures, 0);
    }

    #[test]
    fn profile_name_contains_process_and_timestamp() {
        assert_eq!(profile_name(123, 1_790_000_000), "login-123-1790000000");
        assert_ne!(profile_name(123, 42), profile_name(124, 42));
        assert_ne!(profile_name(123, 42), profile_name(123, 43));
    }

    #[test]
    fn remove_profile_deletes_contents_and_tolerates_absence() {
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("login-123-42");
        std::fs::create_dir(&profile).unwrap();
        std::fs::write(profile.join("synthetic-data"), b"fake-profile").unwrap();
        remove_profile(&profile);
        assert!(!profile.exists());
        remove_profile(&profile);
    }

    #[test]
    fn converted_cookies_use_youtube_filter_and_sapisid_check() {
        let make = |name, domain| {
            convert_cookie(
                &cookie::Cookie::build((name, "fake-value"))
                    .domain(domain)
                    .build(),
            )
        };
        let jar = ytm_core::session::CookieJar::new(vec![
            make("SAPISID", ".YouTube.COM"),
            make("SID", "google.com"),
        ]);
        assert_eq!(jar.cookies().len(), 1);
        assert!(jar.is_signed_in(1_790_000_000));
        let anonymous = ytm_core::session::CookieJar::new(vec![make("YSC", "youtube.com")]);
        assert!(!anonymous.is_signed_in(1_790_000_000));
    }

    #[test]
    fn domain_cookie_preserves_subdomain_scope() {
        let c = cookie::Cookie::build(("SAPISID", "fake-sapisid"))
            .domain("youtube.com")
            .path("/")
            .secure(true)
            .expires(cookie::time::OffsetDateTime::from_unix_timestamp(1_900_000_000).unwrap())
            .build();
        let out = convert_cookie(&c);
        assert_eq!(out.domain, "youtube.com");
        assert!(out.include_subdomains);
        assert_eq!(out.expires, Some(1_900_000_000));
        assert!(out.secure && !out.http_only);
    }

    #[test]
    fn host_only_cookie_gets_music_host_and_session_expiry() {
        let c = cookie::Cookie::build(("__Host-X", "fake-host"))
            .http_only(true)
            .build();
        let out = convert_cookie(&c);
        assert_eq!(out.domain, "music.youtube.com");
        assert_eq!(out.path, "/");
        assert_eq!(out.expires, None);
        assert!(out.http_only);
        assert!(!out.include_subdomains);
    }

    #[test]
    fn sweep_removes_only_login_profiles() {
        let root = tempfile::tempdir().unwrap();
        let now = ytm_core::now_unix();
        let current = root.path().join(profile_name(123, now - 3600));
        let old = profile_name(124, now - 1801);
        let survivors = [
            profile_name(125, now),
            profile_name(126, now - 1800),
            profile_name(127, now + 60),
            "keep-me".into(),
            "login-invalid-1".into(),
            "login-123".into(),
        ];
        std::fs::create_dir(&current).unwrap();
        std::fs::create_dir(root.path().join(&old)).unwrap();
        for name in &survivors {
            std::fs::create_dir(root.path().join(name)).unwrap();
        }
        sweep_stale_profiles(root.path(), &current, now);
        assert!(!root.path().join(old).exists());
        assert!(current.exists());
        for name in survivors {
            assert!(root.path().join(name).exists());
        }
    }
}
