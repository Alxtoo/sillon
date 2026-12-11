use std::ffi::{CStr, CString, c_int, c_void};
use std::path::Path;

use crate::events::RawEvent;
use crate::ffi::{self, Api, Handle, event_id};

#[derive(Debug, thiserror::Error)]
pub enum MpvError {
    #[error(
        "Could not load libmpv-2.dll ({0}). Re-extract the package. If vulkan-1.dll is missing, update your graphics driver or install the Vulkan Runtime (LunarG/Khronos)."
    )]
    Load(String),
    #[error("mpv: {0}")]
    Api(String),
    #[error("argument contains a NUL byte")]
    Nul,
}

pub struct Mpv {
    api: Api,
    handle: Handle,
}

// SAFETY: the libmpv client API is thread-safe (mpv/client.h, "Thread safety").
unsafe impl Send for Mpv {}
unsafe impl Sync for Mpv {}

fn cstr(s: &str) -> Result<CString, MpvError> {
    CString::new(s).map_err(|_| MpvError::Nul)
}

impl Mpv {
    pub fn new(dll: &Path, options: &[(&str, &str)]) -> Result<Self, MpvError> {
        let api = Api::load(dll).map_err(|e| MpvError::Load(e.to_string()))?;
        // SAFETY: plain constructor.
        let handle = unsafe { (api.create)() };
        if handle.is_null() {
            return Err(MpvError::Api("mpv_create returned null".into()));
        }
        let mpv = Self { api, handle };
        for (k, v) in options {
            let (k, v) = (cstr(k)?, cstr(v)?);
            // SAFETY: valid handle and NUL-terminated strings.
            mpv.check(unsafe { (mpv.api.set_option_string)(handle, k.as_ptr(), v.as_ptr()) })?;
        }
        // SAFETY: valid handle.
        mpv.check(unsafe { (mpv.api.initialize)(handle) })?;
        let level = cstr("warn")?;
        // SAFETY: valid handle and a live NUL-terminated level.
        mpv.check(unsafe { (mpv.api.request_log_messages)(handle, level.as_ptr()) })?;
        Ok(mpv)
    }

    fn error_text(&self, code: c_int) -> String {
        // SAFETY: mpv_error_string returns a static string.
        unsafe { CStr::from_ptr((self.api.error_string)(code)) }
            .to_string_lossy()
            .into_owned()
    }

    fn check(&self, code: c_int) -> Result<(), MpvError> {
        if code >= 0 {
            Ok(())
        } else {
            Err(MpvError::Api(self.error_text(code)))
        }
    }

    pub fn command(&self, args: &[&str]) -> Result<(), MpvError> {
        let owned = args
            .iter()
            .map(|a| cstr(a))
            .collect::<Result<Vec<_>, _>>()?;
        let mut ptrs: Vec<*const std::ffi::c_char> = owned
            .iter()
            .map(|c| c.as_ptr())
            .chain(std::iter::once(std::ptr::null()))
            .collect();
        // SAFETY: NULL-terminated array of valid C strings that outlive the call.
        self.check(unsafe { (self.api.command)(self.handle, ptrs.as_mut_ptr()) })
    }

    pub fn set_property(&self, name: &str, value: &str) -> Result<(), MpvError> {
        let (n, v) = (cstr(name)?, cstr(value)?);
        // SAFETY: as above.
        self.check(unsafe { (self.api.set_property_string)(self.handle, n.as_ptr(), v.as_ptr()) })
    }

    pub fn get_f64(&self, name: &str) -> Result<f64, MpvError> {
        let n = cstr(name)?;
        let mut value = 0f64;
        // SAFETY: DOUBLE format writes one f64 into `value`.
        self.check(unsafe {
            (self.api.get_property)(
                self.handle,
                n.as_ptr(),
                ffi::format::DOUBLE,
                &mut value as *mut f64 as *mut c_void,
            )
        })?;
        Ok(value)
    }

    /// A property as mpv's string form (JSON for list and map properties).
    pub fn get_string(&self, name: &str) -> Result<String, MpvError> {
        let name = cstr(name)?;
        // SAFETY: the handle is live for &self; mpv returns a NUL-terminated string we must mpv_free.
        unsafe {
            let ptr = (self.api.get_property_string)(self.handle, name.as_ptr());
            if ptr.is_null() {
                return Err(MpvError::Api("property unavailable".into()));
            }
            let value = CStr::from_ptr(ptr).to_string_lossy().into_owned();
            (self.api.free)(ptr.cast());
            Ok(value)
        }
    }

    pub fn observe(&self, name: &str, format: c_int) -> Result<(), MpvError> {
        let n = cstr(name)?;
        // SAFETY: valid handle and string.
        self.check(unsafe { (self.api.observe_property)(self.handle, 0, n.as_ptr(), format) })
    }

    /// Blocks up to `timeout` seconds (negative = forever). Must only be called from one thread.
    pub fn wait_event(&self, timeout: f64) -> Option<RawEvent> {
        // SAFETY: mpv returns a pointer valid until the next wait_event call; we copy what we need.
        let ev = unsafe { &*(self.api.wait_event)(self.handle, timeout) };
        Some(match ev.event_id {
            event_id::NONE => return None,
            event_id::SHUTDOWN => RawEvent::Shutdown,
            event_id::AUDIO_RECONFIG => RawEvent::AudioReconfig,
            event_id::LOG_MESSAGE => {
                // SAFETY: LOG_MESSAGE carries mpv_event_log_message; copied before next wait.
                let log = unsafe { &*(ev.data as *const ffi::EventLogMessage) };
                let prefix = unsafe { CStr::from_ptr(log.prefix) }.to_string_lossy();
                let text = unsafe { CStr::from_ptr(log.text) }.to_string_lossy();
                // Raw native logs may contain URLs; only outcome kinds cross this boundary.
                if log.log_level <= 20
                    && (prefix.contains("lavfi") || prefix == "af" || prefix.starts_with("af/"))
                {
                    RawEvent::AudioFilterError
                } else if text.to_ascii_lowercase().contains("underrun") {
                    RawEvent::AudioUnderrun
                } else {
                    RawEvent::Other
                }
            }
            event_id::START_FILE => {
                // SAFETY: START_FILE carries mpv_event_start_file.
                let sf = unsafe { &*(ev.data as *const ffi::EventStartFile) };
                RawEvent::StartFile {
                    entry_id: sf.playlist_entry_id,
                }
            }
            event_id::FILE_LOADED => RawEvent::FileLoaded,
            event_id::SEEK => RawEvent::Seek,
            event_id::PLAYBACK_RESTART => RawEvent::PlaybackRestart,
            event_id::END_FILE => {
                // SAFETY: END_FILE carries mpv_event_end_file.
                let ef = unsafe { &*(ev.data as *const ffi::EventEndFile) };
                let error = (ef.error < 0).then(|| self.error_text(ef.error));
                RawEvent::EndFile {
                    reason: ef.reason,
                    error,
                    entry_id: ef.playlist_entry_id,
                }
            }
            event_id::PROPERTY_CHANGE => {
                // SAFETY: PROPERTY_CHANGE carries mpv_event_property.
                let p = unsafe { &*(ev.data as *const ffi::EventProperty) };
                let name = unsafe { CStr::from_ptr(p.name) }
                    .to_string_lossy()
                    .into_owned();
                match p.format {
                    ffi::format::DOUBLE if !p.data.is_null() => RawEvent::PropertyDouble {
                        name,
                        value: unsafe { *(p.data as *const f64) },
                    },
                    ffi::format::FLAG if !p.data.is_null() => RawEvent::PropertyFlag {
                        name,
                        value: unsafe { *(p.data as *const c_int) } != 0,
                    },
                    _ => RawEvent::Other,
                }
            }
            _ => RawEvent::Other,
        })
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        // SAFETY: last owner; no other thread can be inside wait_event (see Player).
        unsafe { (self.api.terminate_destroy)(self.handle) }
    }
}
