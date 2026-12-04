//! The receiver thread: demodulates the active source's IQ and plays it.

use crate::settings::Settings;
use sf_audio::{AudioOut, AudioStatus};
use sf_dsp::rx::{Receiver, RxConfig};
use sf_dsp::{AtomicF64, IqBlock};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver as Rx, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What the receiver needs from the settings (the offset comes from each block's own tuning).
#[derive(Clone, Debug, PartialEq)]
pub struct ListenConfig {
    pub vfo_hz: f64,
    pub rx: RxConfig,
    pub volume: f32,
    pub mute: bool,
    pub running: bool,
}

impl ListenConfig {
    pub fn from(s: &Settings) -> Self {
        Self {
            vfo_hz: s.vfo_hz,
            rx: RxConfig {
                input_rate: 0.0,
                offset_hz: 0.0,
                mode: s.mode.rx(),
                bandwidth_hz: s.bandwidth_hz,
                cw_pitch_hz: s.cw_pitch,
                deemphasis_us: s.deemphasis_us,
                squelch_db: s.squelch_on.then_some(s.squelch_db as f32),
                agc: s.rx_agc.dsp(),
                blanker: s.nb_on.then_some(s.nb_level as f32),
                noise_reduction: s.nr_on.then_some(s.nr_strength),
                notch: s.notch,
            },
            volume: s.volume as f32,
            mute: s.mute,
            running: s.running,
        }
    }
}

pub struct Listener {
    config: Arc<Mutex<ListenConfig>>,
    version: Arc<AtomicU64>,
    quit: Arc<AtomicBool>,
    /// Channel power, dBFS (the S-meter).
    pub signal_db: Arc<AtomicF64>,
    pub squelch_open: Arc<AtomicBool>,
    audio: Arc<AudioOut>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Listener {
    pub fn spawn(config: ListenConfig, input: Rx<IqBlock>, play: bool) -> Self {
        let config = Arc::new(Mutex::new(config));
        let version = Arc::new(AtomicU64::new(1));
        let quit = Arc::new(AtomicBool::new(false));
        let signal_db = Arc::new(AtomicF64::new(-200.0));
        let squelch_open = Arc::new(AtomicBool::new(false));
        let audio = Arc::new(AudioOut::start(play));
        let (c, v, q, sd, so, a) = (config.clone(), version.clone(), quit.clone(), signal_db.clone(), squelch_open.clone(), audio.clone());
        let thread =
            std::thread::Builder::new().name("sf-receiver".into()).spawn(move || run(c, v, q, input, sd, so, a)).expect("receiver thread");
        Self { config, version, quit, signal_db, squelch_open, audio, thread: Some(thread) }
    }

    pub fn set(&self, config: ListenConfig) {
        let mut c = self.config.lock().unwrap();
        if *c != config {
            self.audio.set_volume(config.volume);
            *c = config;
            self.version.fetch_add(1, Ordering::Release);
        }
    }

    pub fn audio_status(&self) -> AudioStatus {
        self.audio.status()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn run(
    config: Arc<Mutex<ListenConfig>>,
    version: Arc<AtomicU64>,
    quit: Arc<AtomicBool>,
    input: Rx<IqBlock>,
    signal_db: Arc<AtomicF64>,
    squelch_open: Arc<AtomicBool>,
    audio: Arc<AudioOut>,
) {
    let mut seen = 0u64;
    let mut current = config.lock().unwrap().clone();
    audio.set_volume(current.volume);
    let mut rx: Option<Receiver> = None;
    let mut out = Vec::with_capacity(4096);
    // For testing: SUBFLOOR_AUDIO_WAV writes what is played to a WAV file as well.
    let mut wav = std::env::var("SUBFLOOR_AUDIO_WAV").ok().and_then(|p| crate::wav::Writer::create(&p, 48_000).ok());
    while !quit.load(Ordering::Relaxed) {
        let block = match input.recv_timeout(Duration::from_millis(100)) {
            Ok(b) => b,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let v = version.load(Ordering::Acquire);
        if v != seen {
            seen = v;
            current = config.lock().unwrap().clone();
        }
        // The VFO's offset in this block, from the tuning the block was taken at.
        let mut cfg = current.rx.clone();
        cfg.input_rate = block.rate_hz;
        cfg.offset_hz = current.vfo_hz - block.center_hz;
        match &mut rx {
            Some(r) => {
                if *r.config() != cfg {
                    r.update(cfg);
                }
            }
            None => rx = Some(Receiver::new(cfg)),
        }
        let r = rx.as_mut().expect("receiver");
        out.clear();
        r.process(&block.samples, &mut out);
        signal_db.set(r.signal_db as f64);
        squelch_open.store(r.squelch_open(), Ordering::Relaxed);
        if current.mute || !current.running {
            out.iter_mut().for_each(|v| *v = 0.0);
        }
        audio.push(&out);
        if let Some(w) = &mut wav {
            let g = if current.volume <= 0.0 { 0.0 } else { 10f32.powf((current.volume - 1.0) * 2.0) };
            let _ = w.write(&out.iter().map(|v| v * g).collect::<Vec<_>>());
        }
    }
}
