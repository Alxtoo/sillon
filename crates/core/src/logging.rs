//! File logging through `tracing`, with every line passed through [`crate::redact::redact`].

use std::io::{self, Write};
use std::path::Path;

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::MakeWriter;

/// Wraps a writer so each formatted event is redacted before it is written.
/// tracing-subscriber's fmt layer writes one whole event per `write` call.
pub struct RedactingWriter<W: Write>(W);

impl<W: Write> Write for RedactingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let text = String::from_utf8_lossy(buf);
        self.0.write_all(crate::redact::redact(&text).as_bytes())?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[derive(Clone)]
pub struct RedactingMakeWriter<M>(pub M);

impl<'a, M: MakeWriter<'a>> MakeWriter<'a> for RedactingMakeWriter<M> {
    type Writer = RedactingWriter<M::Writer>;

    fn make_writer(&'a self) -> Self::Writer {
        RedactingWriter(self.0.make_writer())
    }
}

/// Installs the global subscriber (daily files, 7 kept) and a panic hook.
/// Keep the returned guard alive for the life of the process so buffered lines are flushed.
pub fn init(log_dir: &Path) -> io::Result<WorkerGuard> {
    std::fs::create_dir_all(log_dir)?;
    let appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("ytm-revamped")
        .filename_suffix("log")
        .max_log_files(7)
        .build(log_dir)
        .map_err(io::Error::other)?;
    let (writer, guard) = tracing_appender::non_blocking(appender);
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_env("YTM_LOG").unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_ansi(false)
        .with_writer(RedactingMakeWriter(writer))
        .init();
    install_panic_hook();
    Ok(guard)
}

fn format_panic(info: impl std::fmt::Display, backtrace: impl std::fmt::Display) -> String {
    crate::redact::redact(&format!("panic: {info}\n{backtrace}")).into_owned()
}

fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        let message = format_panic(info, backtrace);
        tracing::error!("{message}");
        // Never invoke the default hook: it prints the unredacted payload.
        let _ = writeln!(io::stderr().lock(), "{message}");
    }));
}
#[cfg(test)]
mod tests {
    use super::RedactingMakeWriter;
    use std::io::Write;
    use std::sync::{Arc, Mutex};
    use tracing_subscriber::fmt::MakeWriter;

    #[test]
    fn panic_format_redacts_payload_and_preserves_location() {
        let out = super::format_panic(
            "panicked at fake-source.rs:12:3:\nSAPISID=fake-panic-cookie",
            "fake backtrace",
        );
        assert!(!out.contains("fake-panic-cookie"), "{out}");
        assert!(out.contains("SAPISID=[redacted]"), "{out}");
        assert!(out.contains("fake-source.rs:12:3"), "{out}");
        assert!(out.contains("fake backtrace"), "{out}");
    }

    #[derive(Clone, Default)]
    struct Buf(Arc<Mutex<Vec<u8>>>);
    impl Write for Buf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl<'a> MakeWriter<'a> for Buf {
        type Writer = Buf;
        fn make_writer(&'a self) -> Buf {
            self.clone()
        }
    }

    #[test]
    fn log_events_are_redacted() {
        let buf = Buf::default();
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(RedactingMakeWriter(buf.clone()))
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(cookie = "SAPISID=fake-cookie-secret", "sending request");
            tracing::info!(
                account_id = "UCsyntheticAccount0000000",
                DATASYNC_ID = "fake-datasync",
                "synthetic identity redaction probe"
            );
        });
        let out = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        assert!(out.contains("sending request"), "{out}");
        assert!(!out.contains("fake-cookie-secret"), "{out}");
        assert!(!out.contains("UCsyntheticAccount0000000"), "{out}");
        assert!(!out.contains("fake-datasync"), "{out}");
    }
}
