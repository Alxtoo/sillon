//! The GUI's sign-in subprocess and its private, bounded output pipe.

use std::ffi::OsStr;
use std::process::Stdio;

use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::watch;
use ytm_core::session::CookieJar;

const MAX_OUTPUT: u64 = 1024 * 1024;
const FAILED: &str = "The sign-in window failed.";

#[derive(Clone)]
pub struct LoginCancel(watch::Sender<bool>);

impl LoginCancel {
    pub fn channel() -> (Self, watch::Receiver<bool>) {
        let (sender, receiver) = watch::channel(false);
        (Self(sender), receiver)
    }

    pub fn cancel(&self) {
        self.0.send_replace(true);
    }
}

fn parse_output(code: Option<i32>, output: &[u8]) -> Result<Option<CookieJar>, String> {
    match code {
        Some(0) => serde_json::from_slice(output)
            .map(Some)
            .map_err(|_| FAILED.into()),
        Some(1) => Ok(None),
        _ => Err(FAILED.into()),
    }
}

pub(crate) async fn run_process(
    program: &OsStr,
    args: &[&OsStr],
    mut cancel: watch::Receiver<bool>,
) -> Result<Option<CookieJar>, String> {
    if *cancel.borrow() {
        return Ok(None);
    }
    let mut command = Command::new(program);
    command
        .args(args)
        .stdout(Stdio::piped())
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // Keep synthetic console children hidden too; the GUI child has no console.
    #[cfg(windows)]
    command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    let mut child = command.spawn().map_err(|_| FAILED.to_owned())?;
    let stdout = child.stdout.take().expect("piped sign-in stdout");
    let result = tokio::select! {
        biased;
        _ = cancel.wait_for(|requested| *requested) => Ok(None),
        result = async {
            let mut output = Vec::new();
            stdout.take(MAX_OUTPUT + 1).read_to_end(&mut output).await.map_err(|_| FAILED.to_owned())?;
            if output.len() as u64 > MAX_OUTPUT {
                return Err(FAILED.to_owned());
            }
            let status = child.wait().await.map_err(|_| FAILED.to_owned())?;
            parse_output(status.code(), &output)
        } => result,
    };
    // kill() also waits, so shutdown never leaves the sign-in process running.
    if child.id().is_some() {
        child.kill().await.map_err(|_| FAILED.to_owned())?;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::time::Duration;
    use ytm_core::session::CookieJar;

    #[test]
    fn child_output_maps_exit_codes_and_hides_invalid_output() {
        assert_eq!(
            parse_output(Some(0), b"[]\n"),
            Ok(Some(CookieJar::default()))
        );
        assert_eq!(parse_output(Some(1), b"ignored"), Ok(None));
        for (code, bytes) in [
            (Some(2), b"private child error".as_slice()),
            (Some(0), b"private malformed output"),
            (Some(0), b"[] trailing text"),
            (Some(0), b""),
            (None, b"[]"),
            (Some(17), b"[]"),
        ] {
            assert_eq!(
                parse_output(code, bytes),
                Err("The sign-in window failed.".into())
            );
        }
    }

    async fn fake_child(script: &str) -> Result<Option<CookieJar>, String> {
        let (_cancel, request) = LoginCancel::channel();
        tokio::time::timeout(
            Duration::from_secs(15),
            run_process(
                OsStr::new("powershell.exe"),
                &[
                    OsStr::new("-NoProfile"),
                    OsStr::new("-NonInteractive"),
                    OsStr::new("-Command"),
                    OsStr::new(script),
                ],
                request,
            ),
        )
        .await
        .expect("fake child timed out")
    }

    #[tokio::test]
    async fn process_seam_reads_synthetic_cookie_jar_and_exit_codes() {
        // Only synthetic values: build the value inside the child, not in argv.
        let jar = fake_child(r#"$value = 'synthetic-' + (6 * 7); $jar = @(@{name='SAPISID';value=$value;domain='youtube.com';include_subdomains=$true;path='/';expires=$null;secure=$true;http_only=$true}); [Console]::Out.WriteLine((ConvertTo-Json -InputObject $jar -Compress)); exit 0"#).await.unwrap().unwrap();
        assert_eq!(jar.cookies().len(), 1);
        assert!(jar.is_signed_in(1));
        assert_eq!(fake_child("exit 1").await, Ok(None));
        assert_eq!(
            fake_child("exit 2").await,
            Err("The sign-in window failed.".into())
        );
        assert_eq!(
            fake_child("[Console]::Out.WriteLine('malformed'); exit 0").await,
            Err("The sign-in window failed.".into())
        );
    }

    #[tokio::test]
    async fn oversized_output_fails_without_waiting_for_child_exit() {
        assert_eq!(fake_child("[Console]::Out.Write(('x' * (1024 * 1024 + 1))); [Console]::Out.Flush(); Start-Sleep -Seconds 60").await, Err("The sign-in window failed.".into()));
    }

    #[tokio::test]
    async fn exactly_one_mib_of_valid_output_is_accepted() {
        assert_eq!(
            fake_child("[Console]::Out.Write('[]' + (' ' * (1024 * 1024 - 2))); exit 0").await,
            Ok(Some(CookieJar::default()))
        );
    }

    #[tokio::test]
    async fn spawn_errors_do_not_expose_program_or_arguments() {
        let (_cancel, request) = LoginCancel::channel();
        assert_eq!(
            run_process(
                OsStr::new("nonexistent-synthetic-child"),
                &[OsStr::new("private")],
                request
            )
            .await,
            Err("The sign-in window failed.".into())
        );
    }

    #[tokio::test]
    async fn cancellation_before_spawn_is_remembered() {
        let (cancel, request) = LoginCancel::channel();
        cancel.cancel();
        assert_eq!(
            run_process(OsStr::new("nonexistent-synthetic-child"), &[], request).await,
            Ok(None)
        );
    }

    #[tokio::test]
    async fn cancellation_kills_and_reaps_the_running_child() {
        cancellation_probe(false, false).await;
        cancellation_probe(true, false).await;
    }

    #[tokio::test]
    async fn dropping_process_future_kills_the_child() {
        cancellation_probe(false, true).await;
    }

    async fn cancellation_probe(close_stdout: bool, abort: bool) {
        let dir = tempfile::tempdir().unwrap();
        let ready = dir.path().join("ready");
        let close = if close_stdout {
            "[Console]::Out.Close();"
        } else {
            ""
        };
        let script = format!(
            "{close} [IO.File]::WriteAllText('{}', [string]$PID); Start-Sleep -Seconds 60",
            ready.display().to_string().replace('\'', "''")
        );
        let (cancel, request) = LoginCancel::channel();
        let task = tokio::spawn(async move {
            run_process(
                OsStr::new("powershell.exe"),
                &[
                    OsStr::new("-NoProfile"),
                    OsStr::new("-NonInteractive"),
                    OsStr::new("-Command"),
                    OsStr::new(&script),
                ],
                request,
            )
            .await
        });
        tokio::time::timeout(Duration::from_secs(15), async {
            while !ready.exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("child did not start");
        let pid = std::fs::read_to_string(ready).unwrap();
        if abort {
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
        } else {
            cancel.clone().cancel();
            cancel.cancel();
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(5), task)
                    .await
                    .unwrap()
                    .unwrap(),
                Ok(None)
            );
        }
        assert_eq!(fake_child(&format!("if (Get-Process -Id {pid} -ErrorAction SilentlyContinue) {{ exit 2 }} else {{ exit 1 }}")).await, Ok(None));
    }
}
