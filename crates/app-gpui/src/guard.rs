use gpui_kit::PresentOutcome;
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Feeds every player window's present outcomes to one guard (P117C-R1-002): a mini
/// failure inside the startup interval keeps the marker as a main failure does.
#[derive(Clone)]
pub struct Presents {
    pub guard: Arc<Mutex<StartupGuard>>,
    /// Wakes the clear timer on the first Presented of any player window.
    pub first: async_channel::Sender<()>,
}
impl Presents {
    pub fn observe(&self, outcome: &PresentOutcome) {
        self.guard.lock().unwrap().observe(outcome, Instant::now());
        if *outcome == PresentOutcome::Presented {
            let _ = self.first.try_send(());
        }
    }
}

/// Settles the marker from GPUI's quit hook, which runs in `App::shutdown` both after the
/// message loop ends and on `WM_ENDSESSION` before the platform's `process::exit(0)`
/// (P117C-R1-003). A crash, hang or unwind never runs it.
pub fn settle_on_quit(guard: Arc<Mutex<StartupGuard>>, cx: &mut gpui_kit::App) {
    cx.on_app_quit(move |_| {
        match guard.lock().unwrap().settle_on_exit() {
            Ok(Clear::Cleared) => tracing::info!("GPU startup marker settled on orderly exit"),
            Ok(outcome) => tracing::warn!(?outcome, "GPU startup marker retained on exit"),
            Err(error) => tracing::error!(%error, "could not settle GPU startup marker"),
        }
        async {}
    })
    .detach();
}

pub struct StartupGuard {
    marker: PathBuf,
    first_present: Option<Instant>,
    failed: bool,
    cleared: bool,
}
impl StartupGuard {
    // The caller must already hold the shared profile instance lock until services stop.
    pub fn create(data: &Path) -> anyhow::Result<Self> {
        let marker = data.join("gpu_starting");
        anyhow::ensure!(
            !marker.try_exists()?,
            "Previous launch failed during GPU startup. Inspect the profile logs and remove {} manually to retry. For the archived fallback, see README.txt.",
            marker.display()
        );
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&marker)?;
        writeln!(file, "pid={}", std::process::id())?;
        file.sync_all()?;
        Ok(Self {
            marker,
            first_present: None,
            failed: false,
            cleared: false,
        })
    }
    pub fn observe(&mut self, outcome: &PresentOutcome, now: Instant) {
        match outcome {
            PresentOutcome::Presented => {
                self.first_present.get_or_insert(now);
            }
            PresentOutcome::Failed(_) => self.failed = true,
            PresentOutcome::Skipped => {}
        }
    }
    /// "Not yet" is distinct from failure: timers may fire slightly before the
    /// recorded first present plus [`CLEAR_DELAY`], so the caller waits again.
    pub fn clear_if_ready(&mut self, now: Instant) -> anyhow::Result<Clear> {
        if self.failed {
            return Ok(Clear::Failed);
        }
        if self.cleared {
            return Ok(Clear::Cleared);
        }
        let elapsed = self.first_present.map(|time| now.duration_since(time));
        match elapsed {
            Some(elapsed) if elapsed >= CLEAR_DELAY => self.remove(),
            Some(elapsed) => Ok(Clear::NotYet(CLEAR_DELAY - elapsed)),
            None => Ok(Clear::NotYet(CLEAR_DELAY)),
        }
    }
    /// After the UI loop returned normally (user close, tray Quit): a frame was presented and
    /// no present failed, so the renderer worked even if the user left before [`CLEAR_DELAY`].
    /// A crash or a hung renderer never reaches this, and a failed or never-presented start
    /// keeps the marker.
    pub fn settle_on_exit(&mut self) -> anyhow::Result<Clear> {
        if self.failed {
            return Ok(Clear::Failed);
        }
        if self.cleared {
            return Ok(Clear::Cleared);
        }
        match self.first_present {
            Some(_) => self.remove(),
            None => Ok(Clear::NotYet(CLEAR_DELAY)),
        }
    }
    fn remove(&mut self) -> anyhow::Result<Clear> {
        fs::remove_file(&self.marker)?;
        self.cleared = true;
        Ok(Clear::Cleared)
    }
}
pub const CLEAR_DELAY: Duration = Duration::from_secs(2);
#[derive(Debug, PartialEq)]
pub enum Clear {
    Cleared,
    Failed,
    NotYet(Duration),
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn skipped_and_failure_never_clear_even_after_late_present() {
        let dir = tempfile::tempdir().unwrap();
        let mut guard = StartupGuard::create(dir.path()).unwrap();
        let now = Instant::now();
        guard.observe(&PresentOutcome::Skipped, now);
        assert_eq!(
            guard.clear_if_ready(now + Duration::from_secs(3)).unwrap(),
            Clear::NotYet(CLEAR_DELAY)
        );
        guard.observe(&PresentOutcome::Failed("synthetic".into()), now);
        guard.observe(&PresentOutcome::Presented, now);
        assert_eq!(
            guard.clear_if_ready(now + Duration::from_secs(3)).unwrap(),
            Clear::Failed
        );
        drop(guard);
        assert!(StartupGuard::create(dir.path()).is_err());
    }
    #[test]
    fn explicit_present_plus_delay_clears_marker() {
        let dir = tempfile::tempdir().unwrap();
        let mut guard = StartupGuard::create(dir.path()).unwrap();
        let now = Instant::now();
        guard.observe(&PresentOutcome::Presented, now);
        assert_eq!(
            guard.clear_if_ready(now).unwrap(),
            Clear::NotYet(CLEAR_DELAY)
        );
        // A timer that fires just before the deadline must not latch failure
        // (native run 4 in profiles/native-fix3 checked at 1.99984 s).
        let early = now + CLEAR_DELAY - Duration::from_micros(160);
        assert_eq!(
            guard.clear_if_ready(early).unwrap(),
            Clear::NotYet(Duration::from_micros(160))
        );
        assert!(dir.path().join("gpu_starting").exists());
        assert_eq!(
            guard.clear_if_ready(now + CLEAR_DELAY).unwrap(),
            Clear::Cleared
        );
        assert!(!dir.path().join("gpu_starting").exists());
        // The timer and the exit can both settle; the second is a no-op.
        assert_eq!(guard.settle_on_exit().unwrap(), Clear::Cleared);
    }
    #[test]
    fn orderly_exit_before_the_delay_settles_and_the_next_start_runs() {
        let dir = tempfile::tempdir().unwrap();
        let mut guard = StartupGuard::create(dir.path()).unwrap();
        let now = Instant::now();
        guard.observe(&PresentOutcome::Presented, now);
        assert_eq!(
            guard
                .clear_if_ready(now + Duration::from_millis(500))
                .unwrap(),
            Clear::NotYet(CLEAR_DELAY - Duration::from_millis(500))
        );
        assert_eq!(guard.settle_on_exit().unwrap(), Clear::Cleared);
        drop(guard);
        drop(StartupGuard::create(dir.path()).unwrap());
    }
    #[gpui_kit::test]
    fn app_quit_settles_a_working_start_and_keeps_failed_or_unpresented_ones(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        // P117C-R1-003: `WM_ENDSESSION` and the normal loop exit both run GPUI's quit
        // callback, `App::shutdown`, which runs the hook before `process::exit(0)`.
        let starts = [
            vec![PresentOutcome::Presented],
            vec![
                PresentOutcome::Presented,
                PresentOutcome::Failed("synthetic".into()),
            ],
            vec![PresentOutcome::Skipped],
        ]
        .map(|outcomes| {
            let dir = tempfile::tempdir().unwrap();
            let guard = Arc::new(Mutex::new(StartupGuard::create(dir.path()).unwrap()));
            for outcome in &outcomes {
                guard.lock().unwrap().observe(outcome, Instant::now());
            }
            cx.update(|cx| settle_on_quit(guard.clone(), cx));
            dir
        });
        assert!(
            starts
                .iter()
                .all(|d| d.path().join("gpu_starting").exists())
        );
        cx.quit();
        let kept = starts.map(|d| StartupGuard::create(d.path()).is_err());
        assert_eq!(kept, [false, true, true]);
    }
    #[test]
    fn crash_failure_or_no_frame_keeps_the_marker_for_the_next_start() {
        // Crash or hang: the process never settles, so the guard is simply dropped.
        let dir = tempfile::tempdir().unwrap();
        let mut guard = StartupGuard::create(dir.path()).unwrap();
        guard.observe(&PresentOutcome::Presented, Instant::now());
        drop(guard);
        assert!(StartupGuard::create(dir.path()).is_err());
        // Orderly exit after a failed present, or before any frame was presented.
        for presented in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let mut guard = StartupGuard::create(dir.path()).unwrap();
            if presented {
                guard.observe(&PresentOutcome::Presented, Instant::now());
                guard.observe(&PresentOutcome::Failed("synthetic".into()), Instant::now());
            } else {
                guard.observe(&PresentOutcome::Skipped, Instant::now());
            }
            assert_ne!(guard.settle_on_exit().unwrap(), Clear::Cleared);
            drop(guard);
            assert!(StartupGuard::create(dir.path()).is_err());
        }
    }
}
