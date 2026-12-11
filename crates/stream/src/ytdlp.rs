//! Slow fallback (about 5 s): bundled yt-dlp with the bundled Node as its JS runtime.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use ytm_core::bridge::ErrorKind;
use ytm_core::models::{ResolvedStream, StreamSourceKind};
use ytm_core::session::CookieJar;

use crate::resolver::{FallbackSource, SourceError};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone)]
pub struct YtDlp {
    pub exe: PathBuf,
    pub node: PathBuf,
    pub timeout: Duration,
    /// Per-call temp dir lives under the user's %TEMP% (inside the user profile, whose ACL is user/SYSTEM/Administrators); no custom DACL.
    /// temp_root override is for tests.
    pub temp_root: Option<PathBuf>,
    workers: Arc<tokio::sync::watch::Sender<(usize, Option<String>)>>,
    session: Arc<dyn Fn() -> Option<CookieJar> + Send + Sync>,
}

impl YtDlp {
    pub fn new(
        exe: PathBuf,
        node: PathBuf,
        session: Arc<dyn Fn() -> Option<CookieJar> + Send + Sync>,
    ) -> Self {
        Self {
            exe,
            node,
            timeout: Duration::from_secs(30),
            temp_root: None,
            session,
            workers: Arc::new(tokio::sync::watch::channel((0, None)).0),
        }
    }
    /// Wait for detached workers to reap their children and finish checked cleanup.
    /// Call after stopping producers; cleanup failures remain visible to every waiter.
    pub async fn wait_idle(&self, timeout: Duration) -> Result<(), String> {
        let mut state = self.workers.subscribe();
        let idle = tokio::time::timeout(timeout, state.wait_for(|(active, _)| *active == 0))
            .await
            .map_err(|_| "timed out waiting for yt-dlp cleanup".to_owned())?
            .map_err(|_| "yt-dlp cleanup tracker closed".to_owned())?;
        match &idle.1 {
            Some(error) => Err(error.clone()),
            None => Ok(()),
        }
    }
}

/// Remove abandoned fallback directories without inspecting their cookie contents.
pub fn sweep_stale_cookie_dirs(root: &std::path::Path) -> std::io::Result<usize> {
    let now = std::time::SystemTime::now();
    let mut removed = 0;
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with("ytm-ytdlp-")
        {
            continue;
        }
        let metadata = std::fs::symlink_metadata(entry.path())?;
        if !metadata.is_dir() || metadata.is_symlink() {
            continue;
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & 0x400 != 0 {
                continue; // Never follow a junction/reparse point during cleanup.
            }
        }
        if now.duration_since(metadata.modified()?).unwrap_or_default() > Duration::from_secs(120) {
            match std::fs::remove_dir_all(entry.path()) {
                Ok(()) => removed += 1,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => {
                    tracing::warn!(dir = ?entry.file_name(), "could not remove stale yt-dlp directory")
                }
            }
        }
    }
    tracing::info!(removed, "swept stale yt-dlp directories");
    Ok(removed)
}

fn err(kind: ErrorKind, message: impl Into<String>) -> SourceError {
    SourceError {
        kind,
        message: message.into(),
    }
}

impl FallbackSource for YtDlp {
    async fn resolve(&self, video_id: &str) -> Result<ResolvedStream, SourceError> {
        let jar = (self.session)().ok_or_else(|| err(ErrorKind::AuthExpired, "not signed in"))?;
        let source = self.clone();
        let video_id = video_id.to_owned();
        with_cookie_dir(
            self.workers.clone(),
            self.temp_root.clone(),
            move |dir| async move { source.run(&video_id, &jar, &dir).await },
        )
        .await
    }
}

struct WorkerGuard {
    workers: Arc<tokio::sync::watch::Sender<(usize, Option<String>)>>,
    error: Option<String>,
}

impl WorkerGuard {
    /// The checked cleanup result, reported when the guard drops.
    fn record(&mut self, error: Option<String>) {
        self.error = error;
    }
}

impl Drop for WorkerGuard {
    fn drop(&mut self) {
        self.workers.send_modify(|(active, error)| {
            *active -= 1;
            if error.is_none() {
                *error = self.error.take();
            }
        });
    }
}

async fn with_cookie_dir<T, F, Fut>(
    workers: Arc<tokio::sync::watch::Sender<(usize, Option<String>)>>,
    temp_root: Option<PathBuf>,
    run: F,
) -> Result<T, SourceError>
where
    T: Send + 'static,
    F: FnOnce(PathBuf) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<T, SourceError>> + Send,
{
    workers.send_modify(|(active, _)| *active += 1);
    let mut guard = WorkerGuard {
        workers,
        error: Some("yt-dlp worker failed before checked cleanup".into()),
    };
    // Detaching the caller must not interrupt child reaping or checked cookie cleanup.
    tokio::spawn(async move {
        let mut builder = tempfile::Builder::new();
        builder.prefix("ytm-ytdlp-");
        let dir = match temp_root {
            Some(root) => builder.tempdir_in(root),
            None => builder.tempdir(),
        }
        .map_err(|e| err(ErrorKind::Internal, e.to_string()))?;
        let result = run(dir.path().to_owned()).await;
        let cleaned = cleanup(dir).await;
        guard.record(cleaned.as_ref().err().map(|e| e.message.clone()));
        cleaned?;
        result
    })
    .await
    .map_err(|_| err(ErrorKind::Internal, "yt-dlp worker failed"))?
}

async fn cleanup(dir: tempfile::TempDir) -> Result<(), SourceError> {
    cleanup_with(dir, tokio::fs::remove_dir_all).await
}

async fn cleanup_with<F, Fut>(dir: tempfile::TempDir, mut remove: F) -> Result<(), SourceError>
where
    F: FnMut(PathBuf) -> Fut,
    Fut: std::future::Future<Output = std::io::Result<()>>,
{
    let path = dir.path();
    for attempt in 0..3 {
        match remove(path.to_path_buf()).await {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) if attempt < 2 => tokio::time::sleep(Duration::from_millis(50)).await,
            Err(_) => {
                tracing::warn!(dir = %path.display(), "could not remove yt-dlp cookie directory");
                return Err(err(
                    ErrorKind::Internal,
                    "could not remove yt-dlp cookie directory",
                ));
            }
        }
    }
    unreachable!()
}

impl YtDlp {
    async fn run(
        &self,
        video_id: &str,
        jar: &CookieJar,
        dir: &std::path::Path,
    ) -> Result<ResolvedStream, SourceError> {
        let cookie_path = dir.join("cookies.txt");
        // yt-dlp may rewrite this file; rotations are discarded with the per-call directory.
        tokio::fs::write(&cookie_path, jar.to_netscape())
            .await
            .map_err(|_| err(ErrorKind::Internal, "could not write cookie file"))?;
        let mut cmd = tokio::process::Command::new(&self.exe);
        cmd.args([
            "--ignore-config",
            "-J",
            "--no-warnings",
            "--no-progress",
            "--no-cache-dir",
            "--no-playlist",
            "-f",
            "bestaudio",
        ])
        .arg("--js-runtimes")
        .arg(format!("node:{}", self.node.display()))
        .arg("--cookies")
        .arg(&cookie_path)
        .arg(format!("https://music.youtube.com/watch?v={video_id}"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        let output = run_child(&mut cmd, self.timeout).await?;
        if !output.status.success() {
            // External diagnostics can contain arbitrary cookie values or signed URLs.
            return Err(err(ErrorKind::Upstream, "yt-dlp failed"));
        }
        parse_ytdlp_json(&String::from_utf8_lossy(&output.stdout))
    }
}

async fn run_child(
    cmd: &mut tokio::process::Command,
    timeout: Duration,
) -> Result<std::process::Output, SourceError> {
    use tokio::io::AsyncReadExt;
    let mut child = cmd
        .spawn()
        .map_err(|_| err(ErrorKind::Internal, "could not run yt-dlp"))?;
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let mut out = Vec::new();
    let mut errors = Vec::new();
    let result = tokio::time::timeout(timeout, async {
        let (status, _, _) = tokio::try_join!(
            child.wait(),
            stdout.read_to_end(&mut out),
            stderr.read_to_end(&mut errors)
        )?;
        Ok::<_, std::io::Error>(status)
    })
    .await;
    match result {
        Ok(Ok(status)) => Ok(std::process::Output {
            status,
            stdout: out,
            stderr: errors,
        }),
        other => {
            let _ = child.kill().await; // An already-exited child still gets awaited.
            let waited = child.wait().await;
            if waited.is_err() {
                return Err(err(ErrorKind::Internal, "could not reap yt-dlp"));
            }
            Err(if other.is_err() {
                err(ErrorKind::Timeout, "yt-dlp timed out")
            } else {
                err(ErrorKind::Internal, "could not read yt-dlp output")
            })
        }
    }
}

#[derive(Deserialize)]
struct YtDlpOut {
    url: String,
    format_id: String,
    ext: Option<String>,
    acodec: Option<String>,
    abr: Option<f64>,
    duration: Option<f64>,
    #[serde(default)]
    http_headers: BTreeMap<String, String>,
}

pub fn parse_ytdlp_json(json: &str) -> Result<ResolvedStream, SourceError> {
    let out: YtDlpOut = serde_json::from_str(json).map_err(|e| {
        err(
            ErrorKind::Upstream,
            format!(
                "unexpected yt-dlp output at line {} column {}",
                e.line(),
                e.column()
            ),
        )
    })?;
    Ok(ResolvedStream {
        itag: out
            .format_id
            .split('-')
            .next()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0),
        mime: format!("audio/{}", out.ext.as_deref().unwrap_or("unknown")),
        codec: out.acodec,
        bitrate: out.abr.map(|k| (k * 1000.0).round() as u64),
        expires_at: expire_from_url(&out.url),
        loudness_db: None,
        duration_s: out.duration,
        headers: out.http_headers,
        source: StreamSourceKind::YtDlp,
        url: out.url,
    })
}

pub fn expire_from_url(url: &str) -> Option<i64> {
    url::Url::parse(url)
        .ok()?
        .query_pairs()
        .find(|(k, _)| k == "expire")?
        .1
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_sweep_removes_only_old_cookie_directories() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("ytm-ytdlp-old");
        let fresh = root.path().join("ytm-ytdlp-fresh");
        let unrelated = root.path().join("unrelated");
        for path in [&old, &fresh, &unrelated] {
            std::fs::create_dir(path).unwrap();
            std::fs::write(path.join("cookies.txt"), "SAPISID=fake-sapisid").unwrap();
        }
        let now = std::time::SystemTime::now();
        for path in [&old, &unrelated] {
            std::fs::OpenOptions::new()
                .write(true)
                .custom_flags(0x02000000)
                .open(path)
                .unwrap()
                .set_times(std::fs::FileTimes::new().set_modified(now - Duration::from_secs(121)))
                .unwrap();
        }
        let file = root.path().join("ytm-ytdlp-file");
        std::fs::write(&file, "unrelated").unwrap();
        assert_eq!(sweep_stale_cookie_dirs(root.path()).unwrap(), 1);
        assert!(!old.exists());
        assert!(fresh.exists() && unrelated.exists() && file.exists());
    }

    #[test]
    fn parses_bestaudio_json() {
        let s = parse_ytdlp_json(include_str!("../tests/fixtures/ytdlp-bestaudio.json")).unwrap();
        assert_eq!(s.itag, 774);
        assert_eq!(s.codec.as_deref(), Some("opus"));
        assert_eq!(s.bitrate, Some(268_500));
        assert_eq!(s.expires_at, Some(1_791_234_999));
        assert_eq!(s.mime, "audio/webm");
        assert_eq!(s.source, ytm_core::models::StreamSourceKind::YtDlp);
        assert!(s.headers.contains_key("User-Agent"));
    }

    #[test]
    fn expire_from_url_reads_query() {
        assert_eq!(expire_from_url("https://h/v?expire=42&x=1"), Some(42));
        assert_eq!(expire_from_url("https://h/v"), None);
    }

    #[tokio::test]
    async fn temp_cookie_dir_is_removed_even_when_ytdlp_fails() {
        let root = tempfile::tempdir().unwrap();
        let jar = ytm_core::session::CookieJar::new(vec![ytm_core::session::Cookie {
            name: "SAPISID".into(),
            value: "fake-sapisid".into(),
            domain: ".youtube.com".into(),
            path: "/".into(),
            expires: None,
            secure: true,
            http_only: false,
            include_subdomains: true,
        }]);
        let mut y = YtDlp::new(
            "does-not-exist.exe".into(),
            "node".into(),
            Arc::new(move || Some(jar.clone())),
        );
        y.temp_root = Some(root.path().to_path_buf());
        assert!(FallbackSource::resolve(&y, "4D7u5KF7SP8").await.is_err());
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn no_session_is_auth_expired() {
        let y = YtDlp::new("yt-dlp.exe".into(), "node".into(), Arc::new(|| None));
        let e = FallbackSource::resolve(&y, "4D7u5KF7SP8")
            .await
            .unwrap_err();
        assert_eq!(e.kind, ytm_core::bridge::ErrorKind::AuthExpired);
    }
    #[test]
    fn malformed_json_does_not_echo_input() {
        let e =
            parse_ytdlp_json(r#"{"url":"fake-private-url","format_id":{"fake-private-key":0}}"#)
                .unwrap_err();
        assert!(!e.message.contains("fake-private"));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn timeout_reaps_child_before_checked_cleanup() {
        let root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir_in(root.path()).unwrap();
        let script = dir.path().join("child.ps1");
        // Holding the file open prevents Windows directory removal until the child exits.
        std::fs::write(&script, "$f = [IO.File]::Open(($PSScriptRoot + '/held.txt'), 'Create', 'ReadWrite', 'None'); [Console]::Out.Write('ready'); Start-Sleep -Seconds 30").unwrap();
        let mut cmd = tokio::process::Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-File"])
            .arg(&script)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .creation_flags(CREATE_NO_WINDOW);
        let e = run_child(&mut cmd, Duration::from_secs(2))
            .await
            .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Timeout);
        assert!(
            dir.path().join("held.txt").exists(),
            "child must have started before timeout"
        );
        cleanup(dir).await.unwrap();
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn child_drains_both_pipes_and_preserves_exit_status() {
        let mut cmd = tokio::process::Command::new("powershell.exe");
        cmd.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[Console]::Out.Write('fake-output'); [Console]::Error.Write('fake-error'); exit 7",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .creation_flags(CREATE_NO_WINDOW);
        let output = run_child(&mut cmd, Duration::from_secs(10)).await.unwrap();
        assert_eq!(output.status.code(), Some(7));
        assert_eq!(output.stdout, b"fake-output");
        assert_eq!(output.stderr, b"fake-error");
    }
    #[cfg(windows)]
    #[tokio::test]
    async fn cleanup_failure_is_reported_and_can_be_retried() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir_in(root.path()).unwrap();
        let path = dir.path().to_owned();
        let lock = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(path.join("fake-locked-file"))
            .unwrap();
        let e = cleanup(dir).await.unwrap_err();
        assert_eq!(e.kind, ErrorKind::Internal);
        assert!(path.exists());
        drop(lock);
        std::fs::remove_dir_all(path).unwrap();
    }
    #[cfg(windows)]
    #[tokio::test]
    async fn cancelling_cleanup_during_retry_keeps_drop_cleanup() {
        use std::future::Future;
        use std::task::{Context, Poll, Waker};
        let root = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir_in(root.path()).unwrap();
        let path = dir.path().to_owned();
        std::fs::write(path.join("cookies.txt"), "fake-cookie").unwrap();
        let mut attempts = 0;
        let mut cleanup = Box::pin(cleanup_with(dir, |_| {
            attempts += 1;
            std::future::ready(Err(std::io::Error::from(
                std::io::ErrorKind::PermissionDenied,
            )))
        }));
        // The ready error puts the first poll exactly in the retry sleep.
        assert!(matches!(
            cleanup
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop())),
            Poll::Pending
        ));
        assert!(path.exists());
        drop(cleanup);
        assert_eq!(attempts, 1);
        assert!(
            !path.exists(),
            "cancellation must retain TempDir's final removal"
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn wait_idle_reaps_cancelled_callers_file_holding_child() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = tempfile::tempdir().unwrap();
        let cookies = root.path().join("cookie-dirs");
        std::fs::create_dir(&cookies).unwrap();
        let script = root.path().join("hold-cookie.ps1");
        let ready = root.path().join("ready");
        std::fs::write(
            &script,
            r#"param($CookieFile, $ReadyFile)
$f = [IO.File]::Open($CookieFile, 'Open', 'ReadWrite', 'None')
[IO.File]::WriteAllText($ReadyFile, [string]$PID)
Start-Sleep -Seconds 30
"#,
        )
        .unwrap();
        let (path_tx, path_rx) = tokio::sync::oneshot::channel();
        let child_ready = ready.clone();
        let source = YtDlp::new(PathBuf::new(), PathBuf::new(), Arc::new(|| None));
        let waiter = source.clone();
        let caller = tokio::spawn(with_cookie_dir(
            source.workers.clone(),
            Some(cookies.clone()),
            move |dir| async move {
                let file = dir.join("cookies.txt");
                std::fs::write(&file, "SAPISID=fake-sapisid").unwrap();
                path_tx.send(file.clone()).unwrap();
                let mut cmd = tokio::process::Command::new("powershell.exe");
                cmd.args(["-NoProfile", "-NonInteractive", "-File"])
                    .arg(script)
                    .arg(file)
                    .arg(child_ready)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .kill_on_drop(true)
                    .creation_flags(CREATE_NO_WINDOW);
                run_child(&mut cmd, Duration::from_secs(4)).await
            },
        ));
        let file = path_rx.await.unwrap();
        tokio::time::timeout(Duration::from_secs(3), async {
            while !ready.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let pid = std::fs::read_to_string(&ready)
            .unwrap()
            .parse::<u32>()
            .unwrap();
        assert!(
            std::fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&file)
                .is_err()
        );
        caller.abort();
        assert!(caller.await.unwrap_err().is_cancelled());
        tokio::time::sleep(Duration::from_millis(100)).await;
        // Cancellation must leave the bounded worker running, not kill-and-drop its locked directory.
        let still_locked = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&file)
            .is_err();
        let still_exists = file.exists();
        assert!(
            waiter
                .wait_idle(Duration::from_millis(10))
                .await
                .unwrap_err()
                .contains("timed out")
        );
        waiter.wait_idle(Duration::from_secs(8)).await.unwrap();
        assert_eq!(std::fs::read_dir(&cookies).unwrap().count(), 0);
        let status = tokio::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(format!("if (Get-Process -Id {pid} -ErrorAction SilentlyContinue) {{ exit 1 }} else {{ exit 0 }}"))
            .creation_flags(CREATE_NO_WINDOW).status().await.unwrap();
        assert!(status.success(), "fake child must have exited");
        assert!(
            still_exists && still_locked,
            "caller cancellation must not abandon the child"
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn wait_idle_preserves_checked_cleanup_failure() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = tempfile::tempdir().unwrap();
        let (lock_tx, lock_rx) = tokio::sync::oneshot::channel();
        let source = YtDlp::new(PathBuf::new(), PathBuf::new(), Arc::new(|| None));
        let waiter = source.clone();
        let caller = tokio::spawn(with_cookie_dir(
            source.workers.clone(),
            Some(root.path().to_owned()),
            |dir| async move {
                let file = dir.join("cookies.txt");
                std::fs::write(&file, "SAPISID=fake-sapisid").unwrap();
                let lock = std::fs::OpenOptions::new()
                    .read(true)
                    .share_mode(0)
                    .open(file)
                    .unwrap();
                lock_tx.send((dir, lock)).unwrap();
                Ok(())
            },
        ));
        let (dir, lock) = lock_rx.await.unwrap();
        caller.abort();
        assert!(caller.await.unwrap_err().is_cancelled());
        let error = waiter.wait_idle(Duration::from_secs(2)).await.unwrap_err();
        assert_eq!(error, "could not remove yt-dlp cookie directory");
        assert!(dir.exists());
        assert_eq!(
            waiter.wait_idle(Duration::from_secs(2)).await.unwrap_err(),
            error
        );
        assert_eq!(
            source.wait_idle(Duration::from_secs(2)).await.unwrap_err(),
            error
        );
        drop(lock);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
