//! The subset of mpv/client.h we use, loaded from libmpv-2.dll at runtime.
//! Verified against shinchiro 20261009 git-36abaa32d0, client API 2.5.

use std::ffi::{c_char, c_int, c_void};
use std::path::Path;

pub type Handle = *mut c_void;

#[repr(C)]
pub struct Event {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct EventProperty {
    pub name: *const c_char,
    pub format: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct EventStartFile {
    pub playlist_entry_id: i64,
}

#[repr(C)]
pub struct EventLogMessage {
    pub prefix: *const c_char,
    pub level: *const c_char,
    pub text: *const c_char,
    pub log_level: c_int,
}

#[repr(C)]
pub struct EventEndFile {
    pub reason: c_int,
    pub error: c_int,
    pub playlist_entry_id: i64,
    pub playlist_insert_id: i64,
    pub playlist_insert_num_entries: c_int,
}

pub mod event_id {
    use std::ffi::c_int;
    pub const NONE: c_int = 0;
    pub const SHUTDOWN: c_int = 1;
    pub const LOG_MESSAGE: c_int = 2;
    pub const AUDIO_RECONFIG: c_int = 18;
    pub const START_FILE: c_int = 6;
    pub const END_FILE: c_int = 7;
    pub const FILE_LOADED: c_int = 8;
    pub const SEEK: c_int = 20;
    pub const PLAYBACK_RESTART: c_int = 21;
    pub const PROPERTY_CHANGE: c_int = 22;
}

pub mod format {
    use std::ffi::c_int;
    pub const FLAG: c_int = 3;
    pub const DOUBLE: c_int = 5;
}

pub struct Api {
    pub create: unsafe extern "C" fn() -> Handle,
    pub initialize: unsafe extern "C" fn(Handle) -> c_int,
    pub terminate_destroy: unsafe extern "C" fn(Handle),
    pub set_option_string: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    pub set_property_string: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    pub get_property: unsafe extern "C" fn(Handle, *const c_char, c_int, *mut c_void) -> c_int,
    pub get_property_string: unsafe extern "C" fn(Handle, *const c_char) -> *mut c_char,
    pub free: unsafe extern "C" fn(*mut c_void),
    pub command: unsafe extern "C" fn(Handle, *mut *const c_char) -> c_int,
    pub observe_property: unsafe extern "C" fn(Handle, u64, *const c_char, c_int) -> c_int,
    pub wait_event: unsafe extern "C" fn(Handle, f64) -> *mut Event,
    pub request_log_messages: unsafe extern "C" fn(Handle, *const c_char) -> c_int,
    pub error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    _lib: libloading::Library,
}

impl Api {
    pub fn load(path: &Path) -> Result<Self, libloading::Error> {
        // SAFETY: symbol types match mpv/client.h (client API 2.x).
        unsafe {
            let lib = libloading::Library::new(path)?;
            Ok(Self {
                create: *lib.get(b"mpv_create\0")?,
                initialize: *lib.get(b"mpv_initialize\0")?,
                terminate_destroy: *lib.get(b"mpv_terminate_destroy\0")?,
                set_option_string: *lib.get(b"mpv_set_option_string\0")?,
                set_property_string: *lib.get(b"mpv_set_property_string\0")?,
                get_property: *lib.get(b"mpv_get_property\0")?,
                get_property_string: *lib.get(b"mpv_get_property_string\0")?,
                free: *lib.get(b"mpv_free\0")?,
                command: *lib.get(b"mpv_command\0")?,
                observe_property: *lib.get(b"mpv_observe_property\0")?,
                wait_event: *lib.get(b"mpv_wait_event\0")?,
                request_log_messages: *lib.get(b"mpv_request_log_messages\0")?,
                error_string: *lib.get(b"mpv_error_string\0")?,
                _lib: lib,
            })
        }
    }
}
