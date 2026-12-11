//! On-demand stereo peaks for the app's Windows audio session.

#[cfg(windows)]
use std::time::{Duration, Instant};
#[cfg(windows)]
use windows::{
    Win32::{
        Foundation::S_OK,
        Media::Audio::{
            AudioSessionStateActive, DEVICE_STATE_ACTIVE, Endpoints::IAudioMeterInformation,
            IAudioSessionControl, IAudioSessionControl2, IAudioSessionManager2,
            IMMDeviceEnumerator, MMDeviceEnumerator, eRender,
        },
        System::Com::{CLSCTX_ALL, CoCreateInstance},
    },
    core::Interface,
};

/// Keep on the GPUI thread, which owns the COM apartment. Dropping it releases the session.
#[derive(Default)]
pub(super) struct OutputMeter {
    #[cfg(windows)]
    session: Option<Session>,
    #[cfg(windows)]
    last_discovery: Option<Instant>,
}

impl OutputMeter {
    /// Call while Studio is visible and playback is active. The meter starts no background work.
    /// `Some([left, right])` contains linear sample peaks in 0..=1. `None` means unavailable.
    pub(super) fn sample(&mut self) -> Option<[f32; 2]> {
        #[cfg(windows)]
        {
            if let Some(peaks) = self.session.as_ref().and_then(Session::sample) {
                return Some(peaks);
            }
            self.session = None;
            let now = Instant::now();
            if self
                .last_discovery
                .is_some_and(|last| now - last < Duration::from_secs(1))
            {
                return None;
            }
            self.last_discovery = Some(now);
            self.session = Session::find();
            self.session.as_ref()?.sample()
        }
        #[cfg(not(windows))]
        None
    }
}

/// Display the stereo peaks on a -60 to 0 dBFS scale.
pub(super) fn segments(peak: f32) -> usize {
    ((20. * peak.log10() + 60.) / 60. * 28.)
        .ceil()
        .clamp(0., 28.) as usize
}

#[cfg(windows)]
struct Session {
    control: IAudioSessionControl,
    meter: IAudioMeterInformation,
}

#[cfg(windows)]
impl Session {
    fn find() -> Option<Self> {
        // SAFETY: GPUI initializes COM on this thread. All interfaces stay in that apartment.
        unsafe {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let devices = enumerator
                .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
                .ok()?;
            let mut found = None;
            for device in (0..devices.GetCount().ok()?).filter_map(|i| devices.Item(i).ok()) {
                let Ok(sessions) = device
                    .Activate::<IAudioSessionManager2>(CLSCTX_ALL, None)
                    .and_then(|manager| manager.GetSessionEnumerator())
                else {
                    continue;
                };
                let Ok(count) = sessions.GetCount() else {
                    continue;
                };
                for control in (0..count).filter_map(|i| sessions.GetSession(i).ok()) {
                    let Ok(session) = control.cast::<IAudioSessionControl2>() else {
                        continue;
                    };
                    let mut pid = 0;
                    // The generated wrapper also accepts sessions shared across processes.
                    let status = (session.vtable().GetProcessId)(session.as_raw(), &mut pid);
                    if status != S_OK
                        || pid != std::process::id()
                        || control.GetState().ok() != Some(AudioSessionStateActive)
                    {
                        continue;
                    }
                    if found.is_some() {
                        return None;
                    }
                    found = Some(Self {
                        meter: control.cast().ok()?,
                        control,
                    });
                }
            }
            found
        }
    }

    fn sample(&self) -> Option<[f32; 2]> {
        // SAFETY: these interfaces stay on their COM thread. WASAPI validates the buffer length.
        unsafe {
            if self.control.GetState().ok()? != AudioSessionStateActive
                || self.meter.GetMeteringChannelCount().ok()? != 2
            {
                return None;
            }
            let mut peaks = [f32::NAN; 2];
            self.meter.GetChannelsPeakValues(&mut peaks).ok()?;
            stereo_peaks(peaks)
        }
    }
}

#[cfg(any(windows, test))]
fn stereo_peaks(peaks: [f32; 2]) -> Option<[f32; 2]> {
    peaks
        .iter()
        .all(|peak| (0.0..=1.0).contains(peak))
        .then_some(peaks)
}

#[cfg(test)]
mod tests {
    use super::{segments, stereo_peaks};

    #[test]
    fn meter_covers_silence_through_full_scale() {
        assert_eq!(
            [0., 0.0001, 0.001, 0.01, 0.1, 1.].map(segments),
            [0, 0, 0, 10, 19, 28]
        );
    }

    #[test]
    fn preserves_independent_channels_and_measured_silence() {
        assert_eq!(stereo_peaks([0.25, 0.75]), Some([0.25, 0.75]));
        assert_eq!(stereo_peaks([1.0, 0.0]), Some([1.0, 0.0]));
        assert_eq!(stereo_peaks([0.0, 0.0]), Some([0.0, 0.0]));
    }

    #[test]
    fn invalid_channel_makes_the_reading_unavailable() {
        assert_eq!(stereo_peaks([f32::NAN, 0.75]), None);
        assert_eq!(stereo_peaks([0.25, f32::INFINITY]), None);
        assert_eq!(stereo_peaks([-0.01, 0.75]), None);
        assert_eq!(stereo_peaks([0.25, 1.01]), None);
    }
}
