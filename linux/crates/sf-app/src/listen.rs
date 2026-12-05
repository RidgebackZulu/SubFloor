//! The receiver thread: demodulates the active source's IQ and plays it.

use crate::settings::Settings;
use sf_audio::{AudioOut, AudioStatus};
use sf_dsp::rx::{Receiver, RxConfig};
use sf_dsp::{AtomicF64, IqBlock};
use sf_record::{AutoTiming, AutoTrigger, Context, FileFormat, Recorder, SampleFormat, Setup, StreamKind};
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
    /// The mode's label, for recordings' names.
    pub label: String,
    /// The receiver, for SigMF ("SDRplay RSP1B").
    pub hw: String,
    pub rec: RecConfig,
}

/// How recordings are made.
#[derive(Clone, Debug, PartialEq)]
pub struct RecConfig {
    pub folder: std::path::PathBuf,
    pub audio_format: FileFormat,
    pub audio_sample: SampleFormat,
    pub iq_format: FileFormat,
    pub iq_sample: SampleFormat,
    pub pre_roll_s: f64,
    pub iq_memory: u64,
    /// Auto-record (it needs the squelch on).
    pub auto: bool,
    pub timing: AutoTiming,
}

impl RecConfig {
    pub fn from(s: &Settings) -> Self {
        Self {
            folder: s.rec_folder(),
            audio_format: s.rec_audio_format,
            audio_sample: StreamKind::Audio.nearest(s.rec_audio_format, s.rec_audio_sample),
            iq_format: s.rec_iq_format,
            iq_sample: StreamKind::Iq.nearest(s.rec_iq_format, s.rec_iq_sample),
            pre_roll_s: s.rec_pre_roll_s.clamp(5.0, 120.0),
            iq_memory: s.rec_iq_memory_mb.clamp(64, 16_384) << 20,
            auto: s.auto_record && s.squelch_on,
            timing: s.auto_timing.normalized(),
        }
    }

    pub fn audio_setup(&self) -> Setup {
        Setup {
            kind: StreamKind::Audio,
            rate: sf_dsp::rx::AUDIO_RATE,
            file_format: self.audio_format,
            sample_format: self.audio_sample,
            pre_roll_s: self.pre_roll_s,
            // Room for auto-recording to commit late, for the longest timing on offer.
            holdback_s: AutoTiming { stop_after: 600.0, start_after: 10.0, ..self.timing }.holdback_s(),
            memory_limit: 512 << 20,
            folder: self.folder.clone(),
        }
    }

    pub fn iq_setup(&self, rate: f64) -> Setup {
        Setup {
            kind: StreamKind::Iq,
            rate,
            file_format: self.iq_format,
            sample_format: self.iq_sample,
            pre_roll_s: self.pre_roll_s,
            holdback_s: 0.0,
            memory_limit: self.iq_memory,
            folder: self.folder.clone(),
        }
    }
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
            label: s.mode.label().to_string(),
            hw: String::new(),
            rec: RecConfig::from(s),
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
    /// The radio's audio is held (a recording is playing).
    pub hold: Arc<AtomicBool>,
    pub audio_rec: Arc<Recorder>,
    pub iq_rec: Arc<Recorder>,
    /// The second output, and where it goes.
    digi: Digi,
    play: bool,
    thread: Option<std::thread::JoinHandle<()>>,
}

type Digi = Arc<Mutex<Option<(String, Arc<AudioOut>)>>>;

impl Listener {
    /// `modem`: where IQ goes for the decoders, and whether it is wanted.
    pub fn spawn(
        config: ListenConfig,
        input: Rx<IqBlock>,
        play: bool,
        modem: (std::sync::mpsc::SyncSender<IqBlock>, Arc<AtomicBool>),
    ) -> Self {
        let config = Arc::new(Mutex::new(config));
        let version = Arc::new(AtomicU64::new(1));
        let quit = Arc::new(AtomicBool::new(false));
        let signal_db = Arc::new(AtomicF64::new(-200.0));
        let squelch_open = Arc::new(AtomicBool::new(false));
        let audio = Arc::new(AudioOut::start(play));
        let hold = Arc::new(AtomicBool::new(false));
        let rec = config.lock().unwrap().rec.clone();
        let audio_rec = Arc::new(Recorder::new(rec.audio_setup()));
        let iq_rec = Arc::new(Recorder::new(rec.iq_setup(2e6)));
        let digi: Digi = Arc::new(Mutex::new(None));
        let shared = Shared {
            digi: digi.clone(),
            config: config.clone(),
            version: version.clone(),
            quit: quit.clone(),
            signal_db: signal_db.clone(),
            squelch_open: squelch_open.clone(),
            audio: audio.clone(),
            hold: hold.clone(),
            audio_rec: audio_rec.clone(),
            iq_rec: iq_rec.clone(),
            modem,
        };
        let thread = std::thread::Builder::new().name("sf-receiver".into()).spawn(move || run(shared, input)).expect("receiver thread");
        Self { config, version, quit, signal_db, squelch_open, audio, hold, audio_rec, iq_rec, digi, play, thread: Some(thread) }
    }

    pub fn set(&self, config: ListenConfig) {
        let mut c = self.config.lock().unwrap();
        if *c != config {
            self.audio.set_volume(config.volume);
            *c = config;
            self.version.fetch_add(1, Ordering::Release);
        }
    }

    /// The second output: on to `target` ("cable", "default" or a sink's name), or off.
    pub fn set_digi(&self, target: Option<&str>, level: f32) {
        let mut d = self.digi.lock().unwrap();
        if d.as_ref().map(|x| x.0.as_str()) != target {
            let old = d.take();
            *d = target.map(|t| {
                let device = match t {
                    "cable" => Some(sf_audio::sinks::CABLE.to_string()),
                    "default" | "" => None,
                    sink => Some(sink.to_string()),
                };
                (t.to_string(), Arc::new(AudioOut::start_to(self.play, "Digital", "digi", device)))
            });
            // Stopping waits for the sound server: not on the window's thread.
            if let Some(old) = old {
                std::thread::spawn(move || drop(old));
            }
        }
        if let Some((_, a)) = d.as_ref() {
            a.set_volume(level);
        }
    }

    /// The second output's state (None while it is off).
    pub fn digi_status(&self) -> Option<AudioStatus> {
        self.digi.lock().unwrap().as_ref().map(|(_, a)| a.status())
    }

    pub fn audio_status(&self) -> AudioStatus {
        self.audio.status()
    }

    pub fn audio(&self) -> Arc<AudioOut> {
        self.audio.clone()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        // Complete any recording.
        self.audio_rec.finish(Duration::from_secs(5));
        self.iq_rec.finish(Duration::from_secs(5));
    }
}

/// What the receiver thread shares with the panel.
struct Shared {
    config: Arc<Mutex<ListenConfig>>,
    version: Arc<AtomicU64>,
    quit: Arc<AtomicBool>,
    signal_db: Arc<AtomicF64>,
    squelch_open: Arc<AtomicBool>,
    audio: Arc<AudioOut>,
    hold: Arc<AtomicBool>,
    audio_rec: Arc<Recorder>,
    iq_rec: Arc<Recorder>,
    digi: Digi,
    modem: (std::sync::mpsc::SyncSender<IqBlock>, Arc<AtomicBool>),
}

fn run(sh: Shared, input: Rx<IqBlock>) {
    let mut seen = 0u64;
    let mut current = sh.config.lock().unwrap().clone();
    sh.audio.set_volume(current.volume);
    let mut rx: Option<Receiver> = None;
    let mut out = Vec::with_capacity(4096);
    let mut wav = std::env::var("SUBFLOOR_AUDIO_WAV").ok().and_then(|p| crate::wav::Writer::create(&p, 48_000).ok());
    let mut trigger: Option<AutoTrigger> = None;
    let mut events = Vec::new();
    // What the auto trigger last saw tuned: a retune or a new mode cuts a recording.
    let mut tuned = (current.vfo_hz, current.label.clone());
    let mut iq_rate = 0.0;
    while !sh.quit.load(Ordering::Relaxed) {
        let block = match input.recv_timeout(Duration::from_millis(100)) {
            Ok(b) => b,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let v = sh.version.load(Ordering::Acquire);
        if v != seen {
            seen = v;
            current = sh.config.lock().unwrap().clone();
            sh.audio_rec.configure(current.rec.audio_setup());
        }

        // The decoders take their own channel from the IQ.
        if sh.modem.1.load(Ordering::Relaxed) {
            let _ = sh.modem.0.try_send(block.clone());
        }
        // IQ, as it came from the radio. A new sample rate ends an IQ recording (a file has one rate).
        if block.rate_hz != iq_rate {
            iq_rate = block.rate_hz;
            sh.iq_rec.stop();
        }
        let iq_setup = current.rec.iq_setup(block.rate_hz);
        sh.iq_rec.configure(iq_setup);
        // SAFETY: Complex32 is #[repr(C)] { re, im }: the block is that many pairs of f32.
        let iq: &[f32] = unsafe { std::slice::from_raw_parts(block.samples.as_ptr() as *const f32, block.samples.len() * 2) };
        let iq_ctx = Context { center_hz: block.center_hz, label: "IQ".into(), hw: current.hw.clone() };
        sh.iq_rec.push(iq, &iq_ctx);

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
        sh.signal_db.set(r.signal_db as f64);
        sh.squelch_open.store(r.squelch_open(), Ordering::Relaxed);

        // Audio, as the receiver made it (before the volume and the mute).
        let audio_ctx = Context { center_hz: current.vfo_hz, label: current.label.clone(), hw: current.hw.clone() };
        sh.audio_rec.push(&out, &audio_ctx);
        // Auto-recording follows the squelch gate.
        events.clear();
        let now_tuned = (current.vfo_hz, current.label.clone());
        if current.rec.auto {
            let t = trigger.get_or_insert_with(|| AutoTrigger::new(sf_dsp::rx::AUDIO_RATE, current.rec.timing));
            t.timing = current.rec.timing;
            if now_tuned != tuned {
                t.cut(&mut events);
            }
            t.advance(sh.audio_rec.head(), r.squelch_open(), &mut events);
        } else if let Some(mut t) = trigger.take() {
            t.cut(&mut events);
        }
        tuned = now_tuned;
        for e in &events {
            sh.audio_rec.auto(e);
        }

        // The second output: before the mute, while running.
        if current.running
            && let Some((_, d)) = sh.digi.lock().unwrap().as_ref()
        {
            d.push(&out);
        }
        if current.mute || !current.running {
            out.iter_mut().for_each(|v| *v = 0.0);
        }
        if !sh.hold.load(Ordering::Relaxed) {
            sh.audio.push(&out);
        }
        if let Some(w) = &mut wav {
            let g = if current.volume <= 0.0 { 0.0 } else { 10f32.powf((current.volume - 1.0) * 2.0) };
            let _ = w.write(&out.iter().map(|v| v * g).collect::<Vec<_>>());
        }
    }
}
