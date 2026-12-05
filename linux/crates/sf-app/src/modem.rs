//! The decoder thread: the modem channel (12 kHz USB audio of the decoder's dial, taken from the IQ)
//! and the modem engine (FT8 and WSPR per UTC slot, CW and PSK31 per signal), with what they found
//! published for the panel and written to the decode log
//! (~/.local/share/subfloor/decodes.log).

use sf_dsp::IqBlock;
use sf_modem::channel::ModemChannel;
use sf_modem::engine::{Engine, Output};
use sf_modem::{ModeId, SlotDecode};
use std::collections::VecDeque;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What to decode, and where.
#[derive(Clone, Debug, PartialEq)]
pub struct ModemConfig {
    pub mode: Option<ModeId>,
    /// The USB dial: the box is 300–3300 Hz above it.
    pub dial_hz: f64,
}

/// One slot decode, with the dial it was heard on.
#[derive(Clone, Debug)]
pub struct Heard {
    pub decode: SlotDecode,
    pub dial_hz: f64,
}

/// What one streaming decoder has read.
#[derive(Clone, Debug)]
pub struct Stream {
    pub track: u32,
    pub rf_hz: f64,
    pub submode: String,
    /// The newest text (up to 600 characters).
    pub text: String,
    pub updated: f64,
}

/// What the panel shows.
#[derive(Default)]
pub struct ModemView {
    /// Slot decodes, oldest first (at most 1000).
    pub heard: VecDeque<Heard>,
    pub streams: Vec<Stream>,
    /// Signals followed: (track, RF Hz, SNR dB, has a decoder).
    pub tracks: Vec<(u32, f64, f32, bool)>,
    pub next_slot: Option<f64>,
    /// The last slot decoded: its start and how many messages.
    pub last_slot: Option<(f64, usize)>,
    pub skipped: usize,
    pub dial_hz: f64,
    pub mode: Option<ModeId>,
}

pub struct Modem {
    config: Arc<Mutex<ModemConfig>>,
    pub view: Arc<Mutex<ModemView>>,
    /// The listener hands IQ blocks over while this is set.
    pub on: Arc<AtomicBool>,
    pub input: SyncSender<IqBlock>,
    quit: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Modem {
    pub fn spawn() -> Self {
        let config = Arc::new(Mutex::new(ModemConfig { mode: None, dial_hz: 0.0 }));
        let view = Arc::new(Mutex::new(ModemView::default()));
        let on = Arc::new(AtomicBool::new(false));
        let quit = Arc::new(AtomicBool::new(false));
        let (input, rx) = sync_channel::<IqBlock>(64);
        let (c, v, q) = (config.clone(), view.clone(), quit.clone());
        let thread = std::thread::Builder::new().name("sf-modem".into()).spawn(move || run(c, v, q, rx)).expect("modem thread");
        Self { config, view, on, input, quit, thread: Some(thread) }
    }

    pub fn set(&self, config: ModemConfig) {
        self.on.store(config.mode.is_some(), Ordering::Relaxed);
        *self.config.lock().unwrap() = config;
    }
}

impl Drop for Modem {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn now() -> f64 {
    sf_record::time::now()
}

/// The decode log, appended to.
pub fn log_path() -> std::path::PathBuf {
    let home = std::env::var("HOME").map(std::path::PathBuf::from).unwrap_or_else(|_| "/tmp".into());
    let data = std::env::var("XDG_DATA_HOME")
        .ok()
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"));
    data.join("subfloor/decodes.log")
}

fn stamp(t: f64) -> String {
    let u = sf_record::time::utc(t);
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}Z", u.year, u.month, u.day, u.hour, u.minute, u.second)
}

fn run(config: Arc<Mutex<ModemConfig>>, view: Arc<Mutex<ModemView>>, quit: Arc<AtomicBool>, input: Receiver<IqBlock>) {
    let mut engine = Engine::new();
    let mut channel: Option<ModemChannel> = None;
    let mut audio = Vec::new();
    let mut out = Vec::new();
    // The audio's clock: sample count from an anchor in UTC, re-anchored when it strays.
    let mut anchor: Option<f64> = None;
    let mut count = 0u64;
    let mut log: Option<std::fs::File> = None;
    // Streaming text not yet logged, per track.
    let mut pending: std::collections::HashMap<u32, (f64, String, String, f64)> = Default::default();
    while !quit.load(Ordering::Relaxed) {
        let block = match input.recv_timeout(Duration::from_millis(200)) {
            Ok(b) => Some(b),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let cfg = config.lock().unwrap().clone();
        if engine.mode() != cfg.mode {
            engine.set_mode(cfg.mode);
            let mut v = view.lock().unwrap();
            v.streams.clear();
            v.tracks.clear();
            v.mode = cfg.mode;
        }
        let Some(block) = block else {
            out.clear();
            engine.process(&[], 0.0, &mut out);
            publish(&view, &engine, &cfg, &mut out, &mut log, &mut pending);
            continue;
        };
        if cfg.mode.is_none() {
            continue;
        }
        // The box: rebuilt (and the engine reset) when the dial or the rate moves.
        let offset = (cfg.dial_hz - block.center_hz).round();
        if channel.as_ref().is_none_or(|c| c.input_rate() != block.rate_hz || c.dial_offset_hz() != offset) {
            channel = Some(ModemChannel::new(block.rate_hz, offset));
            engine.reset();
            anchor = None;
            let mut v = view.lock().unwrap();
            v.streams.clear();
            v.tracks.clear();
        }
        audio.clear();
        channel.as_mut().expect("channel").process(&block.samples, &mut audio);
        if audio.is_empty() {
            continue;
        }
        let n = audio.len() as u64;
        let t_now = now();
        let predicted_end = anchor.map(|a| a + (count + n) as f64 / sf_modem::RATE);
        if predicted_end.is_none_or(|p| (t_now - p).abs() > 0.3) {
            anchor = Some(t_now - (count + n) as f64 / sf_modem::RATE);
        }
        let t0 = anchor.expect("anchored") + count as f64 / sf_modem::RATE;
        count += n;
        out.clear();
        engine.process(&audio, t0, &mut out);
        publish(&view, &engine, &cfg, &mut out, &mut log, &mut pending);
    }
    // Stopping: what is still waiting is logged.
    for p in pending.values_mut() {
        p.3 = f64::NEG_INFINITY;
    }
    let cfg = config.lock().unwrap().clone();
    publish(&view, &engine, &cfg, &mut Vec::new(), &mut log, &mut pending);
}

fn publish(
    view: &Mutex<ModemView>,
    engine: &Engine,
    cfg: &ModemConfig,
    out: &mut Vec<Output>,
    log: &mut Option<std::fs::File>,
    pending: &mut std::collections::HashMap<u32, (f64, String, String, f64)>,
) {
    let t = now();
    let mut lines: Vec<String> = Vec::new();
    {
        let mut v = view.lock().unwrap();
        v.dial_hz = cfg.dial_hz;
        v.next_slot = engine.next_slot();
        v.tracks = engine.tracks().iter().map(|tr| (tr.id, cfg.dial_hz + tr.frequency_hz, tr.snr_db, tr.decoding)).collect();
        for o in out.drain(..) {
            match o {
                Output::Slot { slot_start, decodes, mode } => {
                    v.last_slot = Some((slot_start, decodes.len()));
                    for d in decodes {
                        lines.push(format!(
                            "{}  {:<5} {:>11.6} MHz  {:>+5.0} Hz  {:>+4.0} dB  {:>+4.1} s  {}",
                            stamp(slot_start),
                            mode.label(),
                            (cfg.dial_hz) / 1e6,
                            d.frequency_hz,
                            d.snr_db,
                            d.time_offset,
                            d.message
                        ));
                        v.heard.push_back(Heard { decode: d, dial_hz: cfg.dial_hz });
                    }
                    while v.heard.len() > 1_000 {
                        v.heard.pop_front();
                    }
                }
                Output::Skipped { .. } => v.skipped += 1,
                Output::Text { track, frequency_hz, submode, text } => {
                    let rf = cfg.dial_hz + frequency_hz;
                    match v.streams.iter_mut().find(|s| s.track == track) {
                        Some(s) => {
                            s.text.push_str(&text);
                            s.rf_hz = rf;
                            s.submode = submode.clone();
                            s.updated = t;
                        }
                        None => v.streams.push(Stream { track, rf_hz: rf, submode: submode.clone(), text: text.clone(), updated: t }),
                    }
                    let p = pending.entry(track).or_insert((rf, submode.clone(), String::new(), t));
                    p.0 = rf;
                    p.1 = submode;
                    p.2.push_str(&text);
                    p.3 = t;
                }
            }
        }
        for s in v.streams.iter_mut() {
            if s.text.len() > 600 {
                let cut = s.text.len() - 600;
                let cut = (cut..s.text.len()).find(|i| s.text.is_char_boundary(*i)).unwrap_or(cut);
                s.text.drain(..cut);
            }
        }
        // Streams gone quiet for two minutes are dropped.
        v.streams.retain(|s| t - s.updated < 120.0);
    }
    // Streaming text is logged a line at a time: at a line break, 64 characters, or 5 s of quiet.
    let mode = cfg.mode.map(|m| m.label()).unwrap_or("");
    for (rf, submode, text, last) in pending.values_mut() {
        if !text.is_empty() && (text.contains('\n') || text.len() >= 64 || t - *last > 5.0) {
            let body: String = text.replace('\n', " ").split_whitespace().collect::<Vec<_>>().join(" ");
            if !body.is_empty() {
                lines.push(format!("{}  {:<5} {:>11.6} MHz  {}  {}", stamp(t), mode, *rf / 1e6, submode, body));
            }
            text.clear();
        }
    }
    pending.retain(|_, p| t - p.3 < 300.0);
    if lines.is_empty() {
        return;
    }
    if log.is_none() {
        let path = log_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        *log = std::fs::OpenOptions::new().create(true).append(true).open(path).ok();
    }
    if let Some(f) = log {
        for l in lines {
            let _ = writeln!(f, "{l}");
        }
    }
}
