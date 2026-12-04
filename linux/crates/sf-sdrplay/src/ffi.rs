//! The C interface of the SDRplay API 3.15 (`sdrplay_api.h`), declared by hand: only what SubFloor
//! uses, with field layouts that `tests::layout_matches_the_installed_header` checks against the
//! real header when it is installed.

#![allow(dead_code)]

use std::ffi::{c_char, c_void};

pub type Handle = *mut c_void;
/// `sdrplay_api_ErrT`.
pub type Err = i32;
pub const SUCCESS: Err = 0;
pub const FAIL: Err = 1;
pub const SERVICE_NOT_RESPONDING: Err = 14;

pub const API_VERSION: f32 = 3.15;
pub const MAX_DEVICES: usize = 16;

// Hardware versions (`hwVer`).
pub const RSP1_ID: u8 = 1;
pub const RSP1A_ID: u8 = 255;
pub const RSP2_ID: u8 = 2;
pub const RSPDUO_ID: u8 = 3;
pub const RSPDX_ID: u8 = 4;
pub const RSP1B_ID: u8 = 6;
pub const RSPDXR2_ID: u8 = 7;

// `sdrplay_api_TunerSelectT`.
pub const TUNER_A: i32 = 1;
// `sdrplay_api_RspDuoModeT`.
pub const RSPDUO_SINGLE_TUNER: i32 = 1;
// `sdrplay_api_If_kHzT`.
pub const IF_ZERO: i32 = 0;
// `sdrplay_api_LoModeT`.
pub const LO_AUTO: i32 = 1;
// `sdrplay_api_AgcControlT`.
pub const AGC_DISABLE: i32 = 0;
pub const AGC_100HZ: i32 = 1;
pub const AGC_50HZ: i32 = 2;
pub const AGC_5HZ: i32 = 3;

// `sdrplay_api_ReasonForUpdateT`.
pub const UPDATE_DEV_FS: u32 = 0x0000_0001;
pub const UPDATE_DEV_PPM: u32 = 0x0000_0002;
pub const UPDATE_RSP1A_BIAS_T: u32 = 0x0000_0010;
pub const UPDATE_RSP1A_RF_NOTCH: u32 = 0x0000_0020;
pub const UPDATE_RSP1A_DAB_NOTCH: u32 = 0x0000_0040;
pub const UPDATE_RSP2_BIAS_T: u32 = 0x0000_0080;
pub const UPDATE_RSP2_AM_PORT: u32 = 0x0000_0100;
pub const UPDATE_RSP2_ANTENNA: u32 = 0x0000_0200;
pub const UPDATE_RSP2_RF_NOTCH: u32 = 0x0000_0400;
pub const UPDATE_TUNER_GR: u32 = 0x0000_8000;
pub const UPDATE_TUNER_FRF: u32 = 0x0002_0000;
pub const UPDATE_TUNER_BW: u32 = 0x0004_0000;
pub const UPDATE_CTRL_DC_IQ: u32 = 0x0040_0000;
pub const UPDATE_CTRL_DECIMATION: u32 = 0x0080_0000;
pub const UPDATE_CTRL_AGC: u32 = 0x0100_0000;
pub const UPDATE_CTRL_OVERLOAD_ACK: u32 = 0x0400_0000;
pub const UPDATE_RSPDUO_BIAS_T: u32 = 0x0800_0000;
pub const UPDATE_RSPDUO_AM_PORT: u32 = 0x1000_0000;
pub const UPDATE_RSPDUO_RF_NOTCH: u32 = 0x4000_0000;
pub const UPDATE_RSPDUO_DAB_NOTCH: u32 = 0x8000_0000;
// `sdrplay_api_ReasonForUpdateExtension1T`.
pub const UPDATE_EXT_RSPDX_HDR: u32 = 0x0000_0001;
pub const UPDATE_EXT_RSPDX_BIAS_T: u32 = 0x0000_0002;
pub const UPDATE_EXT_RSPDX_ANTENNA: u32 = 0x0000_0004;
pub const UPDATE_EXT_RSPDX_RF_NOTCH: u32 = 0x0000_0008;
pub const UPDATE_EXT_RSPDX_DAB_NOTCH: u32 = 0x0000_0010;

// `sdrplay_api_EventT`.
pub const EVENT_GAIN_CHANGE: i32 = 0;
pub const EVENT_POWER_OVERLOAD: i32 = 1;
pub const EVENT_DEVICE_REMOVED: i32 = 2;
pub const EVENT_DEVICE_FAILURE: i32 = 4;
pub const OVERLOAD_DETECTED: i32 = 0;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct GainValues {
    pub curr: f32,
    pub max: f32,
    pub min: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Gain {
    pub gr_db: i32,
    pub lna_state: u8,
    pub sync_update: u8,
    pub min_gr: i32,
    pub gain_vals: GainValues,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct RfFreq {
    pub rf_hz: f64,
    pub sync_update: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DcOffsetTuner {
    pub dc_cal: u8,
    pub speed_up: u8,
    pub track_time: i32,
    pub refresh_rate_time: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct TunerParams {
    pub bw_type: i32,
    pub if_type: i32,
    pub lo_mode: i32,
    pub gain: Gain,
    pub rf_freq: RfFreq,
    pub dc_offset_tuner: DcOffsetTuner,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DcOffset {
    pub dc_enable: u8,
    pub iq_enable: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Decimation {
    pub enable: u8,
    pub decimation_factor: u8,
    pub wide_band_signal: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Agc {
    pub enable: i32,
    pub set_point_dbfs: i32,
    pub attack_ms: u16,
    pub decay_ms: u16,
    pub decay_delay_ms: u16,
    pub decay_threshold_db: u16,
    pub sync_update: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct ControlParams {
    pub dc_offset: DcOffset,
    pub decimation: Decimation,
    pub agc: Agc,
    pub adsb_mode: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Rsp1aParams {
    pub rf_notch_enable: u8,
    pub rf_dab_notch_enable: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Rsp1aTunerParams {
    pub bias_t_enable: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Rsp2Params {
    pub ext_ref_output_en: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Rsp2TunerParams {
    pub bias_t_enable: u8,
    pub am_port_sel: i32,
    pub antenna_sel: i32,
    pub rf_notch_enable: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct RspDuoParams {
    pub ext_ref_output_en: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct RspDuoResetSlaveFlags {
    pub reset_gain_update: u8,
    pub reset_rf_update: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct RspDuoTunerParams {
    pub bias_t_enable: u8,
    pub tuner1_am_port_sel: i32,
    pub tuner1_am_notch_enable: u8,
    pub rf_notch_enable: u8,
    pub rf_dab_notch_enable: u8,
    pub reset_slave_flags: RspDuoResetSlaveFlags,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct RspDxParams {
    pub hdr_enable: u8,
    pub bias_t_enable: u8,
    pub antenna_sel: i32,
    pub rf_notch_enable: u8,
    pub rf_dab_notch_enable: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct RspDxTunerParams {
    pub hdr_bw: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct FsFreq {
    pub fs_hz: f64,
    pub sync_update: u8,
    pub re_cal: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct SyncUpdate {
    pub sample_num: u32,
    pub period: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct ResetFlags {
    pub reset_gain_update: u8,
    pub reset_rf_update: u8,
    pub reset_fs_update: u8,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct DevParams {
    pub ppm: f64,
    pub fs_freq: FsFreq,
    pub sync_update: SyncUpdate,
    pub reset_flags: ResetFlags,
    pub mode: i32,
    pub samples_per_pkt: u32,
    pub rsp1a_params: Rsp1aParams,
    pub rsp2_params: Rsp2Params,
    pub rsp_duo_params: RspDuoParams,
    pub rsp_dx_params: RspDxParams,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct RxChannelParams {
    pub tuner_params: TunerParams,
    pub ctrl_params: ControlParams,
    pub rsp1a_tuner_params: Rsp1aTunerParams,
    pub rsp2_tuner_params: Rsp2TunerParams,
    pub rsp_duo_tuner_params: RspDuoTunerParams,
    pub rsp_dx_tuner_params: RspDxTunerParams,
}

#[repr(C)]
#[derive(Debug)]
pub struct DeviceParams {
    pub dev_params: *mut DevParams,
    pub rx_channel_a: *mut RxChannelParams,
    pub rx_channel_b: *mut RxChannelParams,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct DeviceT {
    pub ser_no: [c_char; 64],
    pub hw_ver: u8,
    pub tuner: i32,
    pub rsp_duo_mode: i32,
    pub valid: u8,
    pub rsp_duo_sample_freq: f64,
    pub dev: Handle,
}

impl Default for DeviceT {
    fn default() -> Self {
        Self { ser_no: [0; 64], hw_ver: 0, tuner: 0, rsp_duo_mode: 0, valid: 0, rsp_duo_sample_freq: 0.0, dev: std::ptr::null_mut() }
    }
}

impl DeviceT {
    pub fn serial(&self) -> String {
        let bytes: Vec<u8> = self.ser_no.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct GainCbParam {
    pub gr_db: u32,
    pub lna_gr_db: u32,
    pub curr_gain: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union EventParams {
    pub gain: GainCbParam,
    pub power_overload_change_type: i32,
    pub rsp_duo_mode_change_type: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct StreamCbParams {
    pub first_sample_num: u32,
    pub gr_changed: i32,
    pub rf_changed: i32,
    pub fs_changed: i32,
    pub num_samples: u32,
}

pub type StreamCallback =
    unsafe extern "C" fn(xi: *mut i16, xq: *mut i16, params: *mut StreamCbParams, num_samples: u32, reset: u32, ctx: *mut c_void);
pub type EventCallback = unsafe extern "C" fn(event: i32, tuner: i32, params: *mut EventParams, ctx: *mut c_void);

#[repr(C)]
pub struct CallbackFns {
    pub stream_a: Option<StreamCallback>,
    pub stream_b: Option<StreamCallback>,
    pub event: Option<EventCallback>,
}

// The API's functions.
pub type OpenFn = unsafe extern "C" fn() -> Err;
pub type CloseFn = unsafe extern "C" fn() -> Err;
pub type ApiVersionFn = unsafe extern "C" fn(*mut f32) -> Err;
pub type LockFn = unsafe extern "C" fn() -> Err;
pub type GetDevicesFn = unsafe extern "C" fn(*mut DeviceT, *mut u32, u32) -> Err;
pub type SelectDeviceFn = unsafe extern "C" fn(*mut DeviceT) -> Err;
pub type GetErrorStringFn = unsafe extern "C" fn(Err) -> *const c_char;
pub type GetDeviceParamsFn = unsafe extern "C" fn(Handle, *mut *mut DeviceParams) -> Err;
pub type InitFn = unsafe extern "C" fn(Handle, *mut CallbackFns, *mut c_void) -> Err;
pub type UninitFn = unsafe extern "C" fn(Handle) -> Err;
pub type UpdateFn = unsafe extern "C" fn(Handle, i32, u32, u32) -> Err;

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    /// Compiles a small C program against the installed header and compares every offset and
    /// size SubFloor depends on. Skipped where the API is not installed.
    #[test]
    fn layout_matches_the_installed_header() {
        let header = "/usr/local/include/sdrplay_api.h";
        if !std::path::Path::new(header).exists() {
            eprintln!("skipped: {header} not installed");
            return;
        }
        let checks: Vec<(&str, usize)> = vec![
            ("sizeof(sdrplay_api_TunerParamsT)", size_of::<TunerParams>()),
            ("offsetof(sdrplay_api_TunerParamsT, gain)", offset_of!(TunerParams, gain)),
            ("offsetof(sdrplay_api_TunerParamsT, rfFreq)", offset_of!(TunerParams, rf_freq)),
            ("offsetof(sdrplay_api_TunerParamsT, dcOffsetTuner)", offset_of!(TunerParams, dc_offset_tuner)),
            ("offsetof(sdrplay_api_GainT, LNAstate)", offset_of!(Gain, lna_state)),
            ("offsetof(sdrplay_api_GainT, gainVals)", offset_of!(Gain, gain_vals)),
            ("sizeof(sdrplay_api_ControlParamsT)", size_of::<ControlParams>()),
            ("offsetof(sdrplay_api_ControlParamsT, decimation)", offset_of!(ControlParams, decimation)),
            ("offsetof(sdrplay_api_ControlParamsT, agc)", offset_of!(ControlParams, agc)),
            ("offsetof(sdrplay_api_ControlParamsT, adsbMode)", offset_of!(ControlParams, adsb_mode)),
            ("offsetof(sdrplay_api_AgcT, setPoint_dBfs)", offset_of!(Agc, set_point_dbfs)),
            ("sizeof(sdrplay_api_RxChannelParamsT)", size_of::<RxChannelParams>()),
            ("offsetof(sdrplay_api_RxChannelParamsT, ctrlParams)", offset_of!(RxChannelParams, ctrl_params)),
            ("offsetof(sdrplay_api_RxChannelParamsT, rsp1aTunerParams)", offset_of!(RxChannelParams, rsp1a_tuner_params)),
            ("offsetof(sdrplay_api_RxChannelParamsT, rsp2TunerParams)", offset_of!(RxChannelParams, rsp2_tuner_params)),
            ("offsetof(sdrplay_api_RxChannelParamsT, rspDuoTunerParams)", offset_of!(RxChannelParams, rsp_duo_tuner_params)),
            ("offsetof(sdrplay_api_RxChannelParamsT, rspDxTunerParams)", offset_of!(RxChannelParams, rsp_dx_tuner_params)),
            ("offsetof(sdrplay_api_Rsp2TunerParamsT, antennaSel)", offset_of!(Rsp2TunerParams, antenna_sel)),
            ("offsetof(sdrplay_api_RspDuoTunerParamsT, rfDabNotchEnable)", offset_of!(RspDuoTunerParams, rf_dab_notch_enable)),
            ("sizeof(sdrplay_api_DevParamsT)", size_of::<DevParams>()),
            ("offsetof(sdrplay_api_DevParamsT, fsFreq)", offset_of!(DevParams, fs_freq)),
            ("offsetof(sdrplay_api_DevParamsT, mode)", offset_of!(DevParams, mode)),
            ("offsetof(sdrplay_api_DevParamsT, rsp1aParams)", offset_of!(DevParams, rsp1a_params)),
            ("offsetof(sdrplay_api_DevParamsT, rspDuoParams)", offset_of!(DevParams, rsp_duo_params)),
            ("offsetof(sdrplay_api_DevParamsT, rspDxParams)", offset_of!(DevParams, rsp_dx_params)),
            ("offsetof(sdrplay_api_RspDxParamsT, antennaSel)", offset_of!(RspDxParams, antenna_sel)),
            ("offsetof(sdrplay_api_RspDxParamsT, rfDabNotchEnable)", offset_of!(RspDxParams, rf_dab_notch_enable)),
            ("sizeof(sdrplay_api_DeviceT)", size_of::<DeviceT>()),
            ("offsetof(sdrplay_api_DeviceT, hwVer)", offset_of!(DeviceT, hw_ver)),
            ("offsetof(sdrplay_api_DeviceT, rspDuoSampleFreq)", offset_of!(DeviceT, rsp_duo_sample_freq)),
            ("offsetof(sdrplay_api_DeviceT, dev)", offset_of!(DeviceT, dev)),
            ("sizeof(sdrplay_api_DeviceParamsT)", size_of::<DeviceParams>()),
            ("sizeof(sdrplay_api_EventParamsT)", size_of::<EventParams>()),
            ("offsetof(sdrplay_api_GainCbParamT, currGain)", offset_of!(GainCbParam, curr_gain)),
            ("sizeof(sdrplay_api_StreamCbParamsT)", size_of::<StreamCbParams>()),
            ("offsetof(sdrplay_api_StreamCbParamsT, rfChanged)", offset_of!(StreamCbParams, rf_changed)),
            ("sizeof(sdrplay_api_CallbackFnsT)", size_of::<CallbackFns>()),
        ];
        let dir = std::env::temp_dir().join(format!("sf-sdrplay-layout-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = String::from("#include <stdio.h>\n#include <stddef.h>\n#include <sdrplay_api.h>\nint main(void) {\n");
        for (expr, _) in &checks {
            c.push_str(&format!("    printf(\"%zu\\n\", (size_t)({expr}));\n"));
        }
        c.push_str("    return 0;\n}\n");
        std::fs::write(dir.join("layout.c"), c).unwrap();
        let exe = dir.join("layout");
        let status = std::process::Command::new("cc").arg(dir.join("layout.c")).arg("-I/usr/local/include").arg("-o").arg(&exe).status();
        let Ok(status) = status else {
            eprintln!("skipped: no C compiler");
            return;
        };
        assert!(status.success(), "could not compile the layout check");
        let out = std::process::Command::new(&exe).output().unwrap();
        let values: Vec<usize> = String::from_utf8(out.stdout).unwrap().lines().map(|l| l.parse().unwrap()).collect();
        let _ = std::fs::remove_dir_all(&dir);
        for ((expr, rust), c) in checks.iter().zip(values) {
            assert_eq!(*rust, c, "{expr}: Rust has {rust}, the header {c}");
        }
    }
}
