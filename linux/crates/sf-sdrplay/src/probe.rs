//! A plain-text report of what the SDRplay API sees, for `subfloor-native --probe-rsp`.

use crate::api::Api;
use crate::ffi;
use crate::model::Model;
use std::time::Duration;

pub fn probe() -> String {
    let mut out = String::new();
    let api = match Api::load() {
        Ok(a) => a,
        Err(e) => return format!("SDRplay API: not loaded: {e}\nInstall it: scripts/linux/install.sh --with-sdrplay\n"),
    };
    out.push_str(&format!("SDRplay API: {}\n", api.path));
    // Open can hang when the service is stuck: give it five seconds on its own thread.
    let (tx, rx) = std::sync::mpsc::channel();
    let api = std::sync::Arc::new(api);
    let a = api.clone();
    std::thread::spawn(move || {
        let err = unsafe { (a.open)() };
        let _ = tx.send(err);
    });
    let err = match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(e) => e,
        Err(_) => {
            out.push_str("Service: did not answer within 5 s (stuck?). Try: sudo systemctl restart sdrplay\n");
            return out;
        }
    };
    if err != ffi::SUCCESS {
        out.push_str(&format!("Service: not reachable ({}). Try: sudo systemctl enable --now sdrplay\n", api.describe(err)));
        return out;
    }
    let mut version = 0.0f32;
    unsafe { (api.api_version)(&mut version) };
    out.push_str(&format!(
        "API version: {version:.2}{}\n",
        if (version - ffi::API_VERSION).abs() > 0.001 { " (SubFloor needs 3.15)" } else { "" }
    ));
    unsafe { (api.lock)() };
    let mut devices = [ffi::DeviceT::default(); ffi::MAX_DEVICES];
    let mut count = 0u32;
    let listed = unsafe { (api.get_devices)(devices.as_mut_ptr(), &mut count, ffi::MAX_DEVICES as u32) };
    unsafe { (api.unlock)() };
    if listed != ffi::SUCCESS {
        out.push_str(&format!("Devices: could not list them ({})\n", api.describe(listed)));
    } else if count == 0 {
        out.push_str("Devices: none found (is the RSP plugged in?)\n");
    } else {
        for d in &devices[..count as usize] {
            let model = Model::from_hw(d.hw_ver).map(|m| m.name().to_string()).unwrap_or(format!("unknown (hwVer {})", d.hw_ver));
            out.push_str(&format!("Device: {model}, serial {}\n", d.serial()));
        }
    }
    unsafe { (api.close)() };
    out
}
