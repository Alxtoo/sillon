//! Startup marks and memory figures, logged at each launch (spec §6) for Plan 6's measurements.

use std::time::Instant;

pub struct Startup {
    began: Instant,
}

impl Default for Startup {
    fn default() -> Self {
        Self::new()
    }
}

impl Startup {
    /// Create this first thing in `main`.
    pub fn new() -> Self {
        Self {
            began: Instant::now(),
        }
    }

    pub fn mark(&self, what: &'static str) {
        tracing::info!(target: "startup", what, ms = self.began.elapsed().as_millis() as u64, "startup mark");
    }
}

/// `(working set, private bytes)` of this process in MiB.
pub fn memory_mb() -> Option<(f64, f64)> {
    use windows::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    // SAFETY: the pseudo-handle is always valid; the struct is sized for the call.
    unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
            size,
        )
        .ok()?;
    }
    let mb = |bytes: usize| bytes as f64 / (1024.0 * 1024.0);
    Some((mb(counters.WorkingSetSize), mb(counters.PrivateUsage)))
}

pub fn log_memory(label: &'static str) {
    if let Some((working, private)) = memory_mb() {
        tracing::info!(target: "startup", label, working_set_mb = working, private_mb = private, "memory");
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn memory_figures_are_plausible() {
        let (working, private) = super::memory_mb().unwrap();
        assert!(working > 1.0 && working < 100_000.0, "{working}");
        assert!(private > 1.0, "{private}");
    }
}
