//! An RSP, run on a thread of its own. The UI sends it configurations and reads its status; it
//! never waits on the SDRplay API, which can take seconds to answer (or hang when its service is
//! stuck).
//!
//! IQ from the RSP is sent on in 10 ms blocks tagged with the frequency they were received at:
//! after a retune the tag changes on the first sample the API marks as retuned, so the waterfall
//! and the analyzer never mix the old frequency with the new.

use crate::api::Api;
use crate::ffi;
use crate::model::Model;
use sf_dsp::{AtomicF64, C32, IqBlock};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Everything SubFloor sets on an RSP.
#[derive(Clone, Debug, PartialEq)]
pub struct RspConfig {
    /// Stream (true) or keep the device open but idle.
    pub running: bool,
    /// Open this serial number, or the first RSP found.
    pub serial: Option<String>,
    pub center_hz: f64,
    pub sample_rate: f64,
    pub decimation: u32,
    pub if_bandwidth_khz: u32,
    pub lna_state: u32,
    pub gr_db: u32,
    /// 0 off, else the AGC loop in Hz (5, 50 or 100).
    pub agc_hz: u32,
    pub agc_setpoint_dbfs: i32,
    pub bias_t: bool,
    pub fm_notch: bool,
    pub dab_notch: bool,
    pub ppm: f64,
    /// Index into `Model::antennas`.
    pub antenna: usize,
    pub hdr: bool,
    pub dc_correction: bool,
    pub iq_correction: bool,
}

impl Default for RspConfig {
    fn default() -> Self {
        Self {
            running: true,
            serial: None,
            center_hz: 14.1e6,
            sample_rate: 2e6,
            decimation: 1,
            if_bandwidth_khz: 1536,
            lna_state: 3,
            gr_db: 40,
            agc_hz: 0,
            agc_setpoint_dbfs: -30,
            bias_t: false,
            fm_notch: false,
            dab_notch: false,
            ppm: 0.0,
            antenna: 0,
            hdr: false,
            dc_correction: true,
            iq_correction: true,
        }
    }
}

impl RspConfig {
    pub fn output_rate(&self) -> f64 {
        self.sample_rate / self.decimation.max(1) as f64
    }
}

/// Where the RSP is at.
#[derive(Clone, Debug, PartialEq)]
pub enum RspState {
    /// Loading the API and asking its service for the device.
    Connecting,
    Streaming,
    /// Open but not streaming (the radio is switched off).
    Idle,
    /// Not available: why, and what to do about it.
    Unavailable {
        reason: String,
        fix: String,
    },
}

#[derive(Clone, Debug)]
pub struct RspInfo {
    pub model: Model,
    pub serial: String,
    pub api_version: f32,
}

#[derive(Clone, Debug)]
pub struct RspStatus {
    pub state: RspState,
    pub since: Instant,
    pub info: Option<RspInfo>,
    /// The front end's gain, dB, as the API reports it.
    pub gain_db: Option<f64>,
    /// The IF gain reduction in use (it moves when the hardware AGC is on).
    pub gr_db: Option<u32>,
    pub overload: bool,
    pub samples: u64,
    pub dropped: u64,
    /// The stream id on the RSP's IQ blocks.
    pub stream: u32,
}

/// What the stream callback works with (shared with the API's threads).
struct Stream {
    id: u32,
    out: SyncSender<IqBlock>,
    api: Arc<Api>,
    dev: std::sync::atomic::AtomicPtr<c_void>,
    buf: Mutex<Vec<C32>>,
    block: AtomicU64,
    rate: AtomicF64,
    center: AtomicF64,
    pending_center: AtomicF64,
    pending_since: Mutex<Option<Instant>>,
    sample_count: AtomicU64,
    overload: AtomicBool,
    dropped: AtomicU64,
    gain_db: AtomicF64,
    gr_db: AtomicU32,
    removed: AtomicBool,
}

impl Stream {
    fn flush(&self, buf: &mut Vec<C32>) {
        if buf.is_empty() {
            return;
        }
        let rate = self.rate.get();
        let n = buf.len() as u64;
        let start = self.sample_count.fetch_add(n, Ordering::Relaxed);
        let block = IqBlock {
            samples: Arc::new(std::mem::take(buf)),
            center_hz: self.center.get(),
            rate_hz: rate,
            t0: start as f64 / rate,
            overload: self.overload.load(Ordering::Relaxed),
            stream: self.id,
        };
        match self.out.try_send(block) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                self.dropped.fetch_add(n, Ordering::Relaxed);
            }
        }
        buf.reserve(self.block.load(Ordering::Relaxed) as usize);
    }
}

unsafe extern "C" fn stream_callback(
    xi: *mut i16,
    xq: *mut i16,
    params: *mut ffi::StreamCbParams,
    num_samples: u32,
    reset: u32,
    ctx: *mut c_void,
) {
    if ctx.is_null() || xi.is_null() || xq.is_null() {
        return;
    }
    // SAFETY: ctx is the Stream the device thread passed to Init, alive until Uninit returns.
    let s = unsafe { &*(ctx as *const Stream) };
    let n = num_samples as usize;
    // SAFETY: the API hands over n I and n Q samples.
    let (i, q) = unsafe { (std::slice::from_raw_parts(xi, n), std::slice::from_raw_parts(xq, n)) };
    let Ok(mut buf) = s.buf.lock() else { return };
    if reset != 0 {
        buf.clear();
    }
    // A retune takes effect where the API says it does (or, failing that, 150 ms after it was asked).
    let rf_changed = !params.is_null() && unsafe { (*params).rf_changed } != 0;
    let pending = s.pending_center.get();
    if pending != s.center.get() {
        let late = s.pending_since.lock().ok().and_then(|p| *p).is_some_and(|t| t.elapsed() > Duration::from_millis(150));
        if rf_changed || late {
            s.flush(&mut buf);
            s.center.set(pending);
        }
    }
    const SCALE: f32 = 1.0 / 32_768.0;
    let block = s.block.load(Ordering::Relaxed) as usize;
    for k in 0..n {
        buf.push(C32::new(i[k] as f32 * SCALE, q[k] as f32 * SCALE));
        if buf.len() >= block {
            s.flush(&mut buf);
        }
    }
}

unsafe extern "C" fn event_callback(event: i32, _tuner: i32, params: *mut ffi::EventParams, ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    // SAFETY: as for the stream callback.
    let s = unsafe { &*(ctx as *const Stream) };
    match event {
        ffi::EVENT_GAIN_CHANGE if !params.is_null() => {
            // SAFETY: a gain-change event carries gain parameters.
            let g = unsafe { (*params).gain };
            s.gain_db.set(g.curr_gain);
            s.gr_db.store(g.gr_db, Ordering::Relaxed);
        }
        ffi::EVENT_POWER_OVERLOAD if !params.is_null() => {
            let detected = unsafe { (*params).power_overload_change_type } == ffi::OVERLOAD_DETECTED;
            s.overload.store(detected, Ordering::Relaxed);
            // The API waits for this acknowledgement before it reports the next change.
            let dev = s.dev.load(Ordering::Relaxed);
            if !dev.is_null() {
                unsafe { (s.api.update)(dev, ffi::TUNER_A, ffi::UPDATE_CTRL_OVERLOAD_ACK, 0) };
            }
        }
        ffi::EVENT_DEVICE_REMOVED | ffi::EVENT_DEVICE_FAILURE => s.removed.store(true, Ordering::Relaxed),
        _ => {}
    }
}

/// An open RSP (on the device thread only).
struct Device {
    api: Arc<Api>,
    dev: Box<ffi::DeviceT>,
    params: *mut ffi::DeviceParams,
    model: Model,
    stream: Arc<Stream>,
    streaming: bool,
    applied: Option<RspConfig>,
}

impl Device {
    fn open(api: Arc<Api>, cfg: &RspConfig, stream: Arc<Stream>) -> Result<(Self, RspInfo), (String, String)> {
        let restart = "Start (or restart) the SDRplay service: sudo systemctl restart sdrplay".to_string();
        let err = unsafe { (api.open)() };
        if err == ffi::FAIL {
            return Err(("The SDRplay service is not running".into(), "Start it: sudo systemctl enable --now sdrplay".into()));
        }
        if err != ffi::SUCCESS {
            return Err((format!("The SDRplay service did not answer ({})", api.describe(err)), restart));
        }
        let close = |api: &Api| unsafe {
            (api.close)();
        };
        let mut version = 0.0f32;
        unsafe { (api.api_version)(&mut version) };
        if (version - ffi::API_VERSION).abs() > 0.001 {
            close(&api);
            return Err((
                format!("SDRplay API {version:.2} is installed; SubFloor needs 3.15"),
                "Install the SDRplay API 3.15: scripts/linux/install.sh --with-sdrplay".into(),
            ));
        }
        unsafe { (api.lock)() };
        let mut devices = [ffi::DeviceT::default(); ffi::MAX_DEVICES];
        let mut count = 0u32;
        let listed = unsafe { (api.get_devices)(devices.as_mut_ptr(), &mut count, ffi::MAX_DEVICES as u32) };
        let found: Vec<ffi::DeviceT> = devices[..(count as usize).min(ffi::MAX_DEVICES)].to_vec();
        let chosen =
            found.iter().copied().find(|d| cfg.serial.as_ref().is_none_or(|s| *s == d.serial()) && Model::from_hw(d.hw_ver).is_some());
        let Some(mut chosen) = (if listed == ffi::SUCCESS { chosen } else { None }) else {
            unsafe { (api.unlock)() };
            close(&api);
            let reason = match (&cfg.serial, found.is_empty()) {
                (_, true) => "No RSP found".to_string(),
                (Some(s), false) => format!("RSP {s} not found"),
                (None, false) => "No supported RSP found".to_string(),
            };
            return Err((reason, "Plug the RSP in (it is picked up within a few seconds)".into()));
        };
        let model = Model::from_hw(chosen.hw_ver).expect("checked above");
        if model == Model::RspDuo {
            chosen.tuner = ffi::TUNER_A;
            chosen.rsp_duo_mode = ffi::RSPDUO_SINGLE_TUNER;
        }
        let mut dev = Box::new(chosen);
        let selected = unsafe { (api.select_device)(&mut *dev) };
        if selected != ffi::SUCCESS {
            unsafe { (api.unlock)() };
            close(&api);
            return Err((
                format!("The RSP is busy ({})", api.describe(selected)),
                "Close the other program using it, or restart the service: sudo systemctl restart sdrplay".into(),
            ));
        }
        let mut params: *mut ffi::DeviceParams = std::ptr::null_mut();
        let got = unsafe { (api.get_device_params)(dev.dev, &mut params) };
        unsafe { (api.unlock)() };
        if got != ffi::SUCCESS || params.is_null() {
            unsafe {
                (api.lock)();
                (api.release_device)(&mut *dev);
                (api.unlock)();
            }
            close(&api);
            return Err((format!("Could not read the RSP's settings ({})", api.describe(got)), restart));
        }
        stream.dev.store(dev.dev, Ordering::Relaxed);
        let info = RspInfo { model, serial: dev.serial(), api_version: version };
        Ok((Self { api, dev, params, model, stream, streaming: false, applied: None }, info))
    }

    fn dev_params(&mut self) -> &mut ffi::DevParams {
        // SAFETY: the API owns these for as long as the device is selected.
        unsafe { &mut *(*self.params).dev_params }
    }

    fn channel(&mut self) -> &mut ffi::RxChannelParams {
        unsafe { &mut *(*self.params).rx_channel_a }
    }

    /// Writes every setting into the API's parameter structures.
    fn write(&mut self, c: &RspConfig) {
        let model = self.model;
        let d = self.dev_params();
        d.fs_freq.fs_hz = c.sample_rate;
        d.ppm = c.ppm;
        match model {
            Model::Rsp1a | Model::Rsp1b => {
                d.rsp1a_params.rf_notch_enable = c.fm_notch as u8;
                d.rsp1a_params.rf_dab_notch_enable = c.dab_notch as u8;
            }
            Model::RspDx | Model::RspDxR2 => {
                d.rsp_dx_params.hdr_enable = c.hdr as u8;
                d.rsp_dx_params.bias_t_enable = c.bias_t as u8;
                d.rsp_dx_params.antenna_sel = c.antenna.min(2) as i32;
                d.rsp_dx_params.rf_notch_enable = c.fm_notch as u8;
                d.rsp_dx_params.rf_dab_notch_enable = c.dab_notch as u8;
            }
            _ => {}
        }
        let ch = self.channel();
        ch.tuner_params.bw_type = c.if_bandwidth_khz as i32;
        ch.tuner_params.if_type = ffi::IF_ZERO;
        ch.tuner_params.lo_mode = ffi::LO_AUTO;
        ch.tuner_params.rf_freq.rf_hz = c.center_hz.clamp(1e3, 2e9);
        ch.tuner_params.gain.gr_db = c.gr_db.clamp(20, 59) as i32;
        ch.tuner_params.gain.lna_state = c.lna_state.min(27) as u8;
        ch.ctrl_params.decimation.enable = (c.decimation > 1) as u8;
        ch.ctrl_params.decimation.decimation_factor = c.decimation.clamp(1, 32) as u8;
        ch.ctrl_params.decimation.wide_band_signal = 0;
        ch.ctrl_params.agc.enable = match c.agc_hz {
            0 => ffi::AGC_DISABLE,
            5 => ffi::AGC_5HZ,
            50 => ffi::AGC_50HZ,
            _ => ffi::AGC_100HZ,
        };
        ch.ctrl_params.agc.set_point_dbfs = c.agc_setpoint_dbfs.clamp(-72, 0);
        ch.ctrl_params.dc_offset.dc_enable = c.dc_correction as u8;
        ch.ctrl_params.dc_offset.iq_enable = c.iq_correction as u8;
        match model {
            Model::Rsp1a | Model::Rsp1b => ch.rsp1a_tuner_params.bias_t_enable = c.bias_t as u8,
            Model::Rsp2 => {
                ch.rsp2_tuner_params.bias_t_enable = c.bias_t as u8;
                ch.rsp2_tuner_params.rf_notch_enable = c.fm_notch as u8;
                // A and B are the 50 Ω inputs (5, 6); HI-Z is AM port 1.
                ch.rsp2_tuner_params.antenna_sel = if c.antenna == 1 { 6 } else { 5 };
                ch.rsp2_tuner_params.am_port_sel = if c.antenna == 2 { 1 } else { 0 };
            }
            Model::RspDuo => {
                ch.rsp_duo_tuner_params.bias_t_enable = c.bias_t as u8;
                ch.rsp_duo_tuner_params.rf_notch_enable = c.fm_notch as u8;
                ch.rsp_duo_tuner_params.rf_dab_notch_enable = c.dab_notch as u8;
                ch.rsp_duo_tuner_params.tuner1_am_port_sel = if c.antenna == 1 { 1 } else { 0 };
            }
            _ => {}
        }
    }

    fn start(&mut self, c: &RspConfig) -> Result<(), String> {
        self.write(c);
        let rate = c.output_rate();
        self.stream.rate.set(rate);
        self.stream.center.set(c.center_hz);
        self.stream.pending_center.set(c.center_hz);
        self.stream.block.store((rate / 100.0).round().max(256.0) as u64, Ordering::Relaxed);
        if let Ok(mut b) = self.stream.buf.lock() {
            b.clear();
        }
        let mut fns = ffi::CallbackFns { stream_a: Some(stream_callback), stream_b: None, event: Some(event_callback) };
        let ctx = Arc::as_ptr(&self.stream) as *mut c_void;
        let err = unsafe { (self.api.init)(self.dev.dev, &mut fns, ctx) };
        self.api.check(err, "Starting the RSP")?;
        self.streaming = true;
        Ok(())
    }

    fn stop(&mut self) {
        if self.streaming {
            unsafe { (self.api.uninit)(self.dev.dev) };
            self.streaming = false;
            if let Ok(mut b) = self.stream.buf.lock() {
                self.stream.flush(&mut b);
            }
        }
    }

    /// Applies a configuration, changing only what changed.
    fn apply(&mut self, c: &RspConfig) -> Result<(), String> {
        if !c.running {
            self.stop();
            self.applied = Some(c.clone());
            return Ok(());
        }
        let old = match (&self.applied, self.streaming) {
            (Some(old), true) => old.clone(),
            _ => {
                self.start(c)?;
                self.applied = Some(c.clone());
                return Ok(());
            }
        };
        // Changing the rate, decimation or IF filter restarts the stream.
        if c.sample_rate != old.sample_rate || c.decimation != old.decimation || c.if_bandwidth_khz != old.if_bandwidth_khz {
            self.stop();
            self.start(c)?;
            self.applied = Some(c.clone());
            return Ok(());
        }
        let mut reason = 0u32;
        let mut ext = 0u32;
        let m = self.model;
        if c.center_hz != old.center_hz {
            reason |= ffi::UPDATE_TUNER_FRF;
        }
        if c.lna_state != old.lna_state || c.gr_db != old.gr_db {
            reason |= ffi::UPDATE_TUNER_GR;
        }
        if c.agc_hz != old.agc_hz || c.agc_setpoint_dbfs != old.agc_setpoint_dbfs {
            reason |= ffi::UPDATE_CTRL_AGC;
        }
        if c.ppm != old.ppm {
            reason |= ffi::UPDATE_DEV_PPM;
        }
        if c.dc_correction != old.dc_correction || c.iq_correction != old.iq_correction {
            reason |= ffi::UPDATE_CTRL_DC_IQ;
        }
        let bias = c.bias_t != old.bias_t;
        let fm = c.fm_notch != old.fm_notch;
        let dab = c.dab_notch != old.dab_notch;
        let ant = c.antenna != old.antenna;
        match m {
            Model::Rsp1a | Model::Rsp1b => {
                reason |= if bias { ffi::UPDATE_RSP1A_BIAS_T } else { 0 }
                    | if fm { ffi::UPDATE_RSP1A_RF_NOTCH } else { 0 }
                    | if dab { ffi::UPDATE_RSP1A_DAB_NOTCH } else { 0 };
            }
            Model::Rsp2 => {
                reason |= if bias { ffi::UPDATE_RSP2_BIAS_T } else { 0 }
                    | if fm { ffi::UPDATE_RSP2_RF_NOTCH } else { 0 }
                    | if ant { ffi::UPDATE_RSP2_ANTENNA | ffi::UPDATE_RSP2_AM_PORT } else { 0 };
            }
            Model::RspDuo => {
                reason |= if bias { ffi::UPDATE_RSPDUO_BIAS_T } else { 0 }
                    | if fm { ffi::UPDATE_RSPDUO_RF_NOTCH } else { 0 }
                    | if dab { ffi::UPDATE_RSPDUO_DAB_NOTCH } else { 0 }
                    | if ant { ffi::UPDATE_RSPDUO_AM_PORT } else { 0 };
            }
            Model::RspDx | Model::RspDxR2 => {
                ext |= if bias { ffi::UPDATE_EXT_RSPDX_BIAS_T } else { 0 }
                    | if fm { ffi::UPDATE_EXT_RSPDX_RF_NOTCH } else { 0 }
                    | if dab { ffi::UPDATE_EXT_RSPDX_DAB_NOTCH } else { 0 }
                    | if ant { ffi::UPDATE_EXT_RSPDX_ANTENNA } else { 0 }
                    | if c.hdr != old.hdr { ffi::UPDATE_EXT_RSPDX_HDR } else { 0 };
            }
            Model::Rsp1 => {}
        }
        self.applied = Some(c.clone());
        if reason == 0 && ext == 0 {
            return Ok(());
        }
        self.write(c);
        if reason & ffi::UPDATE_TUNER_FRF != 0 {
            if let Ok(mut p) = self.stream.pending_since.lock() {
                *p = Some(Instant::now());
            }
            self.stream.pending_center.set(c.center_hz);
        }
        let err = unsafe { (self.api.update)(self.dev.dev, ffi::TUNER_A, reason, ext) };
        self.api.check(err, "Updating the RSP")
    }

    fn close(mut self) {
        self.stop();
        self.stream.dev.store(std::ptr::null_mut(), Ordering::Relaxed);
        unsafe {
            (self.api.lock)();
            (self.api.release_device)(&mut *self.dev);
            (self.api.unlock)();
            (self.api.close)();
        }
    }
}

enum Command {
    Apply(RspConfig),
    Quit,
}

/// The UI's handle on the RSP thread.
pub struct Rsp {
    tx: Sender<Command>,
    status: Arc<Mutex<RspStatus>>,
    stream_stats: Arc<Mutex<Option<Arc<Stream>>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Rsp {
    /// Starts the RSP thread; IQ goes to `out`.
    pub fn spawn(config: RspConfig, out: SyncSender<IqBlock>) -> Self {
        let (tx, rx) = channel();
        let status = Arc::new(Mutex::new(RspStatus {
            state: RspState::Connecting,
            since: Instant::now(),
            info: None,
            gain_db: None,
            gr_db: None,
            overload: false,
            samples: 0,
            dropped: 0,
            stream: 0,
        }));
        let stream_stats = Arc::new(Mutex::new(None));
        let (st, ss) = (status.clone(), stream_stats.clone());
        let thread = std::thread::Builder::new().name("sf-rsp".into()).spawn(move || run(config, rx, out, st, ss)).expect("rsp thread");
        Self { tx, status, stream_stats, thread: Some(thread) }
    }

    pub fn apply(&self, config: RspConfig) {
        let _ = self.tx.send(Command::Apply(config));
    }

    pub fn status(&self) -> RspStatus {
        let mut s = self.status.lock().map(|s| s.clone()).expect("status");
        if let Some(stream) = self.stream_stats.lock().ok().and_then(|s| s.clone()) {
            s.overload = stream.overload.load(Ordering::Relaxed);
            s.samples = stream.sample_count.load(Ordering::Relaxed);
            s.dropped = stream.dropped.load(Ordering::Relaxed);
            s.stream = stream.id;
            let g = stream.gain_db.get();
            if g != 0.0 {
                s.gain_db = Some(g);
                s.gr_db = Some(stream.gr_db.load(Ordering::Relaxed));
            }
        }
        s
    }
}

impl Drop for Rsp {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Quit);
        if let Some(t) = self.thread.take() {
            // The API can hang when its service is stuck: don't hang SubFloor's exit with it.
            let deadline = Instant::now() + Duration::from_secs(3);
            while !t.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            if t.is_finished() {
                let _ = t.join();
            }
        }
    }
}

fn run(
    mut config: RspConfig,
    rx: Receiver<Command>,
    out: SyncSender<IqBlock>,
    status: Arc<Mutex<RspStatus>>,
    stream_stats: Arc<Mutex<Option<Arc<Stream>>>>,
) {
    let set = |state: RspState, info: Option<RspInfo>| {
        if let Ok(mut s) = status.lock() {
            if s.state != state {
                s.since = Instant::now();
            }
            s.state = state;
            if info.is_some() {
                s.info = info;
            }
        }
    };
    let api = match Api::load() {
        Ok(a) => Arc::new(a),
        Err(e) => {
            set(
                RspState::Unavailable {
                    reason: format!("No SDRplay API: {e}"),
                    fix: "Install it: scripts/linux/install.sh --with-sdrplay".into(),
                },
                None,
            );
            // Nothing more to do until SubFloor restarts.
            while !matches!(rx.recv(), Ok(Command::Quit) | Err(_)) {}
            return;
        }
    };
    let mut device: Option<Device> = None;
    let mut next_try = Instant::now();
    loop {
        // Open (or reopen) the RSP when it is wanted.
        if device.is_none() && Instant::now() >= next_try {
            set(RspState::Connecting, None);
            static NEXT_STREAM: AtomicU32 = AtomicU32::new(1);
            let stream = Arc::new(Stream {
                id: NEXT_STREAM.fetch_add(1, Ordering::Relaxed),
                out: out.clone(),
                api: api.clone(),
                dev: std::sync::atomic::AtomicPtr::new(std::ptr::null_mut()),
                buf: Mutex::new(Vec::new()),
                block: AtomicU64::new(20_000),
                rate: AtomicF64::new(config.output_rate()),
                center: AtomicF64::new(config.center_hz),
                pending_center: AtomicF64::new(config.center_hz),
                pending_since: Mutex::new(None),
                sample_count: AtomicU64::new(0),
                overload: AtomicBool::new(false),
                dropped: AtomicU64::new(0),
                gain_db: AtomicF64::new(0.0),
                gr_db: AtomicU32::new(0),
                removed: AtomicBool::new(false),
            });
            match Device::open(api.clone(), &config, stream.clone()) {
                Ok((mut d, info)) => {
                    *stream_stats.lock().expect("stats") = Some(stream);
                    match d.apply(&config) {
                        Ok(()) => set(if config.running { RspState::Streaming } else { RspState::Idle }, Some(info)),
                        Err(e) => {
                            set(RspState::Unavailable { reason: e, fix: "Try another sample rate, or replug the RSP".into() }, Some(info))
                        }
                    }
                    device = Some(d);
                }
                Err((reason, fix)) => {
                    set(RspState::Unavailable { reason, fix }, None);
                    next_try = Instant::now() + Duration::from_secs(3);
                }
            }
        }
        // Unplugged or failed: close it and look for it again.
        if device.as_ref().is_some_and(|d| d.stream.removed.load(Ordering::Relaxed)) {
            if let Some(d) = device.take() {
                d.close();
            }
            *stream_stats.lock().expect("stats") = None;
            set(
                RspState::Unavailable { reason: "The RSP was unplugged or stopped responding".into(), fix: "Plug it back in".into() },
                None,
            );
            next_try = Instant::now() + Duration::from_secs(2);
        }
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(Command::Apply(c)) => {
                // Take the newest of any queued configurations.
                let mut c = c;
                let mut quit = false;
                while let Ok(more) = rx.try_recv() {
                    match more {
                        Command::Apply(n) => c = n,
                        Command::Quit => quit = true,
                    }
                }
                let serial_changed = c.serial != config.serial;
                config = c;
                if quit {
                    break;
                }
                if serial_changed && let Some(d) = device.take() {
                    d.close();
                    next_try = Instant::now();
                }
                if let Some(d) = device.as_mut() {
                    match d.apply(&config) {
                        Ok(()) => set(if config.running { RspState::Streaming } else { RspState::Idle }, None),
                        Err(e) => set(RspState::Unavailable { reason: e, fix: "Change the setting back, or replug the RSP".into() }, None),
                    }
                }
            }
            Ok(Command::Quit) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    if let Some(d) = device.take() {
        d.close();
    }
}
