use std::{
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use gpui::FrameRequestSource;
use gpui_util::ResultExt;
use windows::core::Interface as _;
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE, HWND, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Graphics::{
        Direct3D11::{ID3D11Device, ID3D11Device4},
        Dwm::{DWM_TIMING_INFO, DwmFlush, DwmGetCompositionTimingInfo},
    },
    System::{
        Performance::QueryPerformanceFrequency,
        Threading::{
            CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
        },
    },
};

static QPC_TICKS_PER_SECOND: LazyLock<u64> = LazyLock::new(|| {
    let mut frequency = 0;
    // On systems that run Windows XP or later, the function will always succeed and
    // will thus never return zero.
    unsafe { QueryPerformanceFrequency(&mut frequency).unwrap() };
    frequency as u64
});

const VSYNC_INTERVAL_THRESHOLD: Duration = Duration::from_millis(1);
const DEFAULT_VSYNC_INTERVAL: Duration = Duration::from_micros(16_666); // ~60Hz

pub(crate) struct VSyncProvider {
    interval: Duration,
    f: Box<dyn Fn() -> bool>,
}

impl VSyncProvider {
    pub(crate) fn new() -> Self {
        let interval = get_dwm_interval()
            .context("Failed to get DWM interval")
            .log_err()
            .unwrap_or(DEFAULT_VSYNC_INTERVAL);
        let f = Box::new(|| unsafe { DwmFlush().is_ok() });
        Self { interval, f }
    }

    pub(crate) fn wait_for_vsync(&self) -> FrameRequestSource {
        let vsync_start = Instant::now();
        let wait_succeeded = (self.f)();
        let elapsed = vsync_start.elapsed();
        // DwmFlush and DCompositionWaitForCompositorClock returns very early
        // instead of waiting until vblank when the monitor goes to sleep or is
        // unplugged (nothing to present due to desktop occlusion). We use 1ms as
        // a threshold for the duration of the wait functions and fallback to
        // Sleep() if it returns before that. This could happen during normal
        // operation for the first call after the vsync thread becomes non-idle,
        // but it shouldn't happen often.
        if !wait_succeeded || elapsed < VSYNC_INTERVAL_THRESHOLD {
            log::trace!("VSyncProvider::wait_for_vsync() took less time than expected");
            std::thread::sleep(self.interval);
            FrameRequestSource::LocalSchedule
        } else {
            FrameRequestSource::NativeCallback
        }
    }
}

/// Wakes the `VSyncProvider` worker, which parks while no window wants a frame.
/// An auto-reset event, so a wake that arrives while the worker is running is
/// kept for its next wait.
pub(crate) struct VSyncWake(HANDLE);

// SAFETY: an event handle may be signaled and waited on from any thread.
unsafe impl Send for VSyncWake {}
unsafe impl Sync for VSyncWake {}

impl VSyncWake {
    pub(crate) fn new() -> Result<Self> {
        Ok(Self(unsafe { CreateEventW(None, false, false, None) }?))
    }

    pub(crate) fn wake(&self) {
        unsafe { SetEvent(self.0) }.log_err();
    }

    /// Blocks until woken, until `stop` is set or until `device_removed` (a
    /// D3D device-removed event) is signaled. Returns whether it actually
    /// parked, that is, nothing was already pending. Without a device-removed
    /// event the worker could not notice device loss while parked, so it does
    /// not park.
    pub(crate) fn wait(&self, device_removed: Option<HANDLE>, stop: &VSyncStop) -> bool {
        let Some(device_removed) = device_removed else {
            return false;
        };
        let handles = [self.0, stop.0, device_removed];
        if unsafe { WaitForMultipleObjects(&handles, false, 0) } != WAIT_TIMEOUT {
            return false;
        }
        unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
        true
    }

    /// Consumes a pending wake without blocking.
    #[cfg(test)]
    pub(crate) fn take_pending(&self) -> bool {
        (unsafe { WaitForMultipleObjects(&[self.0], false, 0) }) != WAIT_TIMEOUT
    }
}

impl Drop for VSyncWake {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) }.log_err();
    }
}

/// Stops one `VSyncProvider` worker. A manual-reset event per worker, so the
/// stop stays latched: a successor sharing the `VSyncWake` cannot consume it.
pub(crate) struct VSyncStop(HANDLE);

// SAFETY: an event handle may be signaled and waited on from any thread.
unsafe impl Send for VSyncStop {}
unsafe impl Sync for VSyncStop {}

impl VSyncStop {
    pub(crate) fn new() -> Result<Self> {
        Ok(Self(unsafe { CreateEventW(None, true, false, None) }?))
    }

    pub(crate) fn stop(&self) {
        unsafe { SetEvent(self.0) }.log_err();
    }

    pub(crate) fn is_stopped(&self) -> bool {
        unsafe { WaitForSingleObject(self.0, 0) == WAIT_OBJECT_0 }
    }
}

impl Drop for VSyncStop {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) }.log_err();
    }
}

/// Every device-removed event registered, so a test can signal the live one.
#[cfg(test)]
pub(crate) static REGISTERED_DEVICE_REMOVED_EVENTS: std::sync::Mutex<Vec<usize>> =
    std::sync::Mutex::new(Vec::new());

/// An event the D3D runtime signals when the device is removed, so a parked
/// worker still notices device loss without polling.
pub(crate) struct DeviceRemovedEvent {
    device: ID3D11Device4,
    cookie: u32,
    event: HANDLE,
}

impl DeviceRemovedEvent {
    pub(crate) fn register(device: &ID3D11Device) -> Option<Self> {
        let device = device.cast::<ID3D11Device4>().log_err()?;
        let event = unsafe { CreateEventW(None, false, false, None) }.log_err()?;
        match unsafe { device.RegisterDeviceRemovedEvent(event) } {
            Ok(cookie) => {
                #[cfg(test)]
                REGISTERED_DEVICE_REMOVED_EVENTS
                    .lock()
                    .unwrap()
                    .push(event.0 as usize);
                Some(Self {
                    device,
                    cookie,
                    event,
                })
            }
            Err(error) => {
                log::error!("registering the device-removed event: {error}");
                unsafe { CloseHandle(event) }.log_err();
                None
            }
        }
    }

    pub(crate) fn handle(&self) -> HANDLE {
        self.event
    }
}

impl Drop for DeviceRemovedEvent {
    fn drop(&mut self) {
        unsafe {
            self.device.UnregisterDeviceRemoved(self.cookie);
            CloseHandle(self.event).log_err();
        }
    }
}

/// Whether a window wants a frame on the next vsync. GPUI's frame waker,
/// `schedule_frame` and every present set it; the vsync worker consumes it
/// when it invalidates the window. A window that neither presented nor asked
/// for a frame during its last frame gets no further vsync invalidations.
pub(crate) struct FrameDemand {
    requested: AtomicBool,
    wake: Arc<VSyncWake>,
}

impl FrameDemand {
    pub(crate) fn new(wake: Arc<VSyncWake>) -> Self {
        Self {
            // A new window needs its first frame.
            requested: AtomicBool::new(true),
            wake,
        }
    }

    pub(crate) fn request(&self) {
        // A set flag was signaled when it was set, and the worker reads the
        // flags only after waking, so only the first request needs to wake it.
        if !self.requested.swap(true, Ordering::AcqRel) {
            self.wake.wake();
        }
    }

    pub(crate) fn take(&self) -> bool {
        self.requested.swap(false, Ordering::AcqRel)
    }
}

fn get_dwm_interval() -> Result<Duration> {
    let mut timing_info = DWM_TIMING_INFO {
        cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut timing_info) }?;
    let interval = retrieve_duration(timing_info.qpcRefreshPeriod, *QPC_TICKS_PER_SECOND);
    // Check for interval values that are impossibly low. A 29 microsecond
    // interval was seen (from a qpcRefreshPeriod of 60).
    if interval < VSYNC_INTERVAL_THRESHOLD {
        Ok(retrieve_duration(
            timing_info.rateRefresh.uiDenominator as u64,
            timing_info.rateRefresh.uiNumerator as u64,
        ))
    } else {
        Ok(interval)
    }
}

#[inline]
fn retrieve_duration(counts: u64, ticks_per_second: u64) -> Duration {
    let ticks_per_microsecond = ticks_per_second / 1_000_000;
    Duration::from_micros(counts / ticks_per_microsecond)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn successful_compositor_wait_reports_native_callback() {
        let provider = VSyncProvider {
            interval: Duration::ZERO,
            f: Box::new(|| {
                std::thread::sleep(VSYNC_INTERVAL_THRESHOLD * 2);
                true
            }),
        };

        assert_eq!(
            provider.wait_for_vsync(),
            FrameRequestSource::NativeCallback
        );
    }

    #[test]
    fn failed_compositor_wait_reports_local_schedule_even_after_threshold() {
        let provider = VSyncProvider {
            interval: Duration::ZERO,
            f: Box::new(|| {
                std::thread::sleep(VSYNC_INTERVAL_THRESHOLD * 2);
                false
            }),
        };

        assert_eq!(provider.wait_for_vsync(), FrameRequestSource::LocalSchedule);
    }
}
