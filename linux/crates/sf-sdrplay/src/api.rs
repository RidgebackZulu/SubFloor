//! Loading the SDRplay API library at run time, so SubFloor runs (on its demo band) where it is
//! not installed, and needs no rebuild once it is.

use crate::ffi::{self, Err};
use std::ffi::CStr;

/// Where SDRplay's installer puts the library, and the usual system places.
const CANDIDATES: [&str; 5] = [
    "libsdrplay_api.so.3",
    "/usr/local/lib/libsdrplay_api.so.3",
    "/usr/local/lib/libsdrplay_api.so",
    "/usr/lib/libsdrplay_api.so.3",
    "/opt/sdrplay_api/libsdrplay_api.so.3",
];

pub struct Api {
    _lib: libloading::Library,
    pub path: String,
    pub open: ffi::OpenFn,
    pub close: ffi::CloseFn,
    pub api_version: ffi::ApiVersionFn,
    pub lock: ffi::LockFn,
    pub unlock: ffi::LockFn,
    pub get_devices: ffi::GetDevicesFn,
    pub select_device: ffi::SelectDeviceFn,
    pub release_device: ffi::SelectDeviceFn,
    pub get_error_string: ffi::GetErrorStringFn,
    pub get_device_params: ffi::GetDeviceParamsFn,
    pub init: ffi::InitFn,
    pub uninit: ffi::UninitFn,
    pub update: ffi::UpdateFn,
}

// The function pointers are plain C functions; the API is safe to call from any thread.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

impl Api {
    pub fn load() -> Result<Self, String> {
        let mut last = String::new();
        // SUBFLOOR_SDRPLAY_LIB names the library explicitly (the tests point it at a mock).
        let chosen = std::env::var("SUBFLOOR_SDRPLAY_LIB").ok().filter(|p| !p.is_empty());
        let candidates: Vec<String> = match chosen {
            Some(p) => vec![p],
            None => CANDIDATES.iter().map(|s| s.to_string()).collect(),
        };
        for path in candidates.iter().map(|s| s.as_str()) {
            // SAFETY: loading a C library runs its initialisers; the SDRplay API's are benign.
            match unsafe { libloading::Library::new(path) } {
                Ok(lib) => return Self::from(lib, path).map_err(|e| format!("{path}: {e}")),
                Err(e) => last = e.to_string(),
            }
        }
        Err(format!("the SDRplay API is not installed ({last})"))
    }

    fn from(lib: libloading::Library, path: &str) -> Result<Self, libloading::Error> {
        // SAFETY: each symbol is looked up with the signature the 3.x header declares.
        unsafe {
            Ok(Self {
                open: *lib.get(b"sdrplay_api_Open\0")?,
                close: *lib.get(b"sdrplay_api_Close\0")?,
                api_version: *lib.get(b"sdrplay_api_ApiVersion\0")?,
                lock: *lib.get(b"sdrplay_api_LockDeviceApi\0")?,
                unlock: *lib.get(b"sdrplay_api_UnlockDeviceApi\0")?,
                get_devices: *lib.get(b"sdrplay_api_GetDevices\0")?,
                select_device: *lib.get(b"sdrplay_api_SelectDevice\0")?,
                release_device: *lib.get(b"sdrplay_api_ReleaseDevice\0")?,
                get_error_string: *lib.get(b"sdrplay_api_GetErrorString\0")?,
                get_device_params: *lib.get(b"sdrplay_api_GetDeviceParams\0")?,
                init: *lib.get(b"sdrplay_api_Init\0")?,
                uninit: *lib.get(b"sdrplay_api_Uninit\0")?,
                update: *lib.get(b"sdrplay_api_Update\0")?,
                path: path.to_string(),
                _lib: lib,
            })
        }
    }

    /// The API's words for an error code.
    pub fn describe(&self, err: Err) -> String {
        // SAFETY: GetErrorString returns a static C string (or null).
        let p = unsafe { (self.get_error_string)(err) };
        if p.is_null() {
            return format!("error {err}");
        }
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }

    /// Turns an error code into a Result with `what` for context.
    pub fn check(&self, err: Err, what: &str) -> Result<(), String> {
        if err == ffi::SUCCESS { Ok(()) } else { Err(format!("{what}: {}", self.describe(err))) }
    }
}
