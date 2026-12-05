//! Audio out. SubFloor plays through the PulseAudio interface, which PipeWire provides on Omarchy
//! (pipewire-pulse): libpulse-simple is loaded at run time, so the build needs no audio headers
//! and a machine without it still runs (silently, saying why). The stream is named "SubFloor", so
//! it can be found and routed in the mixer (to WSJT-X or fldigi, say).
//!
//! The receiver pushes audio in bursts (one per IQ block); a playback thread writes it out in 10 ms
//! pieces at the sound card's pace. A jitter buffer between them absorbs the bursts and the drift
//! between the radio's clock and the sound card's.
//!
//! The server's own buffer is capped (MAX_SERVER_MS) and its latency watched: more than two seconds
//! there is a backlog, and is dropped, so what you hear stays live. Connecting, the first sound and any such correction are logged to stderr.

use std::collections::VecDeque;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub mod sinks;

pub const RATE: u32 = 48_000;
/// One write: 10 ms.
const CHUNK: usize = 480;
/// Audio to gather before (re)starting: 60 ms.
const PREBUFFER: usize = 2_880;
/// More than this queued (a stall, or clock drift over hours) is cut back to TRIM_TO.
const OVERFULL: usize = 14_400;
const TRIM_TO: usize = 3_840;
/// The most audio the server may hold for us, ms.
const MAX_SERVER_MS: usize = 250;
/// Server latency above this (twice running) is a backlog, and it is flushed. Our share is capped
/// at MAX_SERVER_MS, so anything less is the output device's own (which climbs for a few seconds
/// while it starts, on a MacBook's T2 speakers): flushing that would only cut the audio.
const BACKLOG_CAP_MS: f32 = 2_000.0;
/// No write taken for this long: the server's output is not running.
const STALL_MS: u64 = 2_000;

#[repr(C)]
struct SampleSpec {
    format: c_int,
    rate: u32,
    channels: u8,
}

#[repr(C)]
struct BufferAttr {
    maxlength: u32,
    tlength: u32,
    prebuf: u32,
    minreq: u32,
    fragsize: u32,
}

const PA_STREAM_PLAYBACK: c_int = 1;
const PA_SAMPLE_FLOAT32LE: c_int = 5;

type NewFn = unsafe extern "C" fn(
    *const c_char,
    *const c_char,
    c_int,
    *const c_char,
    *const c_char,
    *const SampleSpec,
    *const c_void,
    *const BufferAttr,
    *mut c_int,
) -> *mut c_void;
type WriteFn = unsafe extern "C" fn(*mut c_void, *const c_void, usize, *mut c_int) -> c_int;
type FreeFn = unsafe extern "C" fn(*mut c_void);
type LatencyFn = unsafe extern "C" fn(*mut c_void, *mut c_int) -> u64;
type FlushFn = unsafe extern "C" fn(*mut c_void, *mut c_int) -> c_int;
type StrErrorFn = unsafe extern "C" fn(c_int) -> *const c_char;

struct Pulse {
    _simple: libloading::Library,
    _pulse: Option<libloading::Library>,
    new: NewFn,
    write: WriteFn,
    free: FreeFn,
    latency: Option<LatencyFn>,
    flush: Option<FlushFn>,
    strerror: Option<StrErrorFn>,
}

impl Pulse {
    fn load() -> Result<Self, String> {
        // SAFETY: loading libpulse runs its initialisers, which are benign.
        let simple = unsafe { libloading::Library::new("libpulse-simple.so.0") }
            .map_err(|e| format!("no PulseAudio/PipeWire client library ({e}); install libpulse"))?;
        let pulse = unsafe { libloading::Library::new("libpulse.so.0") }.ok();
        unsafe {
            let new = *simple.get::<NewFn>(b"pa_simple_new\0").map_err(|e| e.to_string())?;
            let write = *simple.get::<WriteFn>(b"pa_simple_write\0").map_err(|e| e.to_string())?;
            let free = *simple.get::<FreeFn>(b"pa_simple_free\0").map_err(|e| e.to_string())?;
            let latency = simple.get::<LatencyFn>(b"pa_simple_get_latency\0").ok().map(|f| *f);
            let flush = simple.get::<FlushFn>(b"pa_simple_flush\0").ok().map(|f| *f);
            let strerror = pulse.as_ref().and_then(|p| p.get::<StrErrorFn>(b"pa_strerror\0").ok().map(|s| *s));
            Ok(Self { _simple: simple, _pulse: pulse, new, write, free, latency, flush, strerror })
        }
    }

    fn describe(&self, err: c_int) -> String {
        match self.strerror {
            Some(f) => {
                let p = unsafe { f(err) };
                if p.is_null() { format!("error {err}") } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
            }
            None => format!("error {err}"),
        }
    }
}

/// What the panel shows about the audio.
#[derive(Clone, Debug, Default)]
pub struct AudioStatus {
    pub playing: bool,
    pub error: Option<String>,
    pub underruns: u64,
    /// Audio queued, ms.
    pub buffered_ms: f32,
    /// The sound server's latency for our stream, ms (None until it is known).
    pub server_ms: Option<f32>,
    /// Waiting for the sound server to accept the stream.
    pub connecting: bool,
    /// Seconds since the server last took audio, when it has stopped taking it (its output device
    /// is not running).
    pub stalled_s: Option<f32>,
    /// The server takes audio but plays it nowhere yet (no output device attached).
    pub unattached: bool,
}

struct Shared {
    /// The stream's name in the mixer, and the word its log lines start with.
    stream: String,
    tag: &'static str,
    /// The sink to play to (None: the default output), or `sinks::CABLE` for SubFloor's own.
    device: Option<String>,
    queue: Mutex<VecDeque<f32>>,
    quit: AtomicBool,
    playing: AtomicBool,
    error: Mutex<Option<String>>,
    underruns: AtomicU64,
    volume: AtomicU32,
    /// Server latency, ms, as f32 bits (NaN: unknown).
    server_ms: AtomicU32,
    connecting: AtomicBool,
    /// The server takes audio but no output device is attached to the stream.
    unattached: AtomicBool,
    epoch: std::time::Instant,
    /// When the server last took a write, ms since `epoch`.
    last_write_ms: AtomicU64,
    stall_logged: AtomicBool,
}

impl Shared {
    fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    /// How long the server has not taken audio, ms, while connected.
    fn stalled_ms(&self) -> Option<u64> {
        if !self.playing.load(Ordering::Relaxed) {
            return None;
        }
        let idle = self.now_ms().saturating_sub(self.last_write_ms.load(Ordering::Relaxed));
        (idle >= STALL_MS).then_some(idle)
    }
}

/// The audio output. Dropping it stops playback.
pub struct AudioOut {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl AudioOut {
    /// Starts the playback thread. With `enabled` false (tests, headless runs) audio is accepted
    /// and thrown away.
    pub fn start(enabled: bool) -> Self {
        Self::start_to(enabled, "Receiver", "audio", None)
    }

    /// An output named `stream` in the mixer, to `device` (a sink's name; None: the default
    /// output; `sinks::CABLE`: SubFloor's virtual cable, made when needed and removed after).
    pub fn start_to(enabled: bool, stream: &str, tag: &'static str, device: Option<String>) -> Self {
        let shared = Arc::new(Shared {
            stream: stream.to_string(),
            tag,
            device,
            queue: Mutex::new(VecDeque::with_capacity(OVERFULL * 2)),
            quit: AtomicBool::new(false),
            playing: AtomicBool::new(false),
            error: Mutex::new(None),
            underruns: AtomicU64::new(0),
            volume: AtomicU32::new(0.5f32.to_bits()),
            server_ms: AtomicU32::new(f32::NAN.to_bits()),
            connecting: AtomicBool::new(false),
            unattached: AtomicBool::new(false),
            epoch: std::time::Instant::now(),
            last_write_ms: AtomicU64::new(0),
            stall_logged: AtomicBool::new(false),
        });
        let thread = enabled.then(|| {
            let s = shared.clone();
            std::thread::Builder::new().name(format!("sf-{tag}")).spawn(move || run(s)).expect("audio thread")
        });
        if !enabled {
            *shared.error.lock().unwrap() = Some("audio off".into());
        }
        Self { shared, thread }
    }

    /// Volume 0–1 (applied as the audio is queued).
    pub fn set_volume(&self, v: f32) {
        self.shared.volume.store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    /// Queues 48 kHz mono audio.
    pub fn push(&self, audio: &[f32]) {
        if self.thread.is_none() {
            return;
        }
        // A perceptual curve: the knob's middle is about −20 dB.
        let v = f32::from_bits(self.shared.volume.load(Ordering::Relaxed));
        let gain = if v <= 0.0 { 0.0 } else { 10f32.powf((v - 1.0) * 2.0) };
        if let Some(idle) = self.shared.stalled_ms()
            && !self.shared.stall_logged.swap(true, Ordering::Relaxed)
        {
            log(
                &self.shared,
                &format!(
                    "the sound server has taken no audio for {:.1} s: its output device is not running (asleep or stuck)",
                    idle as f32 / 1000.0
                ),
            );
        }
        let mut q = self.shared.queue.lock().unwrap();
        q.extend(audio.iter().map(|x| (x * gain).clamp(-1.0, 1.0)));
        if q.len() > OVERFULL {
            let excess = q.len() - TRIM_TO;
            q.drain(..excess);
        }
    }

    pub fn status(&self) -> AudioStatus {
        AudioStatus {
            playing: self.shared.playing.load(Ordering::Relaxed),
            error: self.shared.error.lock().unwrap().clone(),
            underruns: self.shared.underruns.load(Ordering::Relaxed),
            buffered_ms: self.shared.queue.lock().unwrap().len() as f32 / RATE as f32 * 1000.0,
            server_ms: Some(f32::from_bits(self.shared.server_ms.load(Ordering::Relaxed))).filter(|v| v.is_finite()),
            connecting: self.shared.connecting.load(Ordering::Relaxed),
            stalled_s: self.shared.stalled_ms().map(|ms| ms as f32 / 1000.0),
            unattached: self.shared.playing.load(Ordering::Relaxed) && self.shared.unattached.load(Ordering::Relaxed),
        }
    }
}

impl Drop for AudioOut {
    fn drop(&mut self) {
        self.shared.quit.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A line on stderr, with the time since the audio thread started.
fn log(s: &Shared, what: &str) {
    eprintln!("subfloor: {} {:6.2} s: {what}", s.tag, s.epoch.elapsed().as_secs_f32());
}

fn run(s: Arc<Shared>) {
    // SubFloor's virtual cable, made for this output (and removed when it stops).
    let mut cable_module = None;
    if s.device.as_deref() == Some(sinks::CABLE) {
        match sinks::ensure_cable() {
            Ok(m) => {
                cable_module = m;
                if m.is_some() {
                    log(&s, "made the SubFloor Cable sink (its monitor is the input for other programs)");
                }
            }
            Err(e) => {
                log(&s, &e);
                *s.error.lock().unwrap() = Some(e);
                return;
            }
        }
    }
    play(&s);
    if let Some(m) = cable_module {
        sinks::remove_cable(m);
    }
}

fn play(s: &Arc<Shared>) {
    let pulse = match Pulse::load() {
        Ok(p) => p,
        Err(e) => {
            *s.error.lock().unwrap() = Some(e);
            return;
        }
    };
    let app = CString::new("SubFloor").unwrap();
    let stream = CString::new(s.stream.as_str()).unwrap_or_default();
    let device = s.device.as_deref().map(|d| CString::new(d).unwrap_or_default());
    let spec = SampleSpec { format: PA_SAMPLE_FLOAT32LE, rate: RATE, channels: 1 };
    // 100 ms in the server: still immediate enough when tuning, and long enough for output devices
    // with long periods. A MacBook's T2 speakers were attached to a 40 ms stream only after 14 s to
    // 5 minutes, and to a 100 ms one at once. SUBFLOOR_AUDIO_MS changes it. The server may hold no
    // more than MAX_SERVER_MS (or three buffers): an unbounded buffer could fill with silence
    // before playback starts.
    let buffer_ms = std::env::var("SUBFLOOR_AUDIO_MS").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(100).clamp(10, 1000);
    let bytes_per_ms = RATE as usize * 4 / 1000;
    let attr = BufferAttr {
        maxlength: (bytes_per_ms * MAX_SERVER_MS.max(buffer_ms * 3)) as u32,
        tlength: (bytes_per_ms * buffer_ms) as u32,
        prebuf: u32::MAX,
        minreq: u32::MAX,
        fragsize: u32::MAX,
    };
    let mut chunk = [0f32; CHUNK];
    let mut heard = false;
    while !s.quit.load(Ordering::Relaxed) {
        let mut err: c_int = 0;
        log(s, "connecting to the sound server");
        s.connecting.store(true, Ordering::Relaxed);
        let asked = std::time::Instant::now();
        let handle = unsafe {
            (pulse.new)(
                std::ptr::null(),
                app.as_ptr(),
                PA_STREAM_PLAYBACK,
                device.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()),
                stream.as_ptr(),
                &spec,
                std::ptr::null(),
                &attr,
                &mut err,
            )
        };
        s.connecting.store(false, Ordering::Relaxed);
        if handle.is_null() {
            let e = format!("no sound server ({})", pulse.describe(err));
            log(s, &e);
            *s.error.lock().unwrap() = Some(e);
            s.playing.store(false, Ordering::Relaxed);
            std::thread::sleep(Duration::from_secs(2));
            continue;
        }
        log(
            s,
            &format!(
                "connected with a {buffer_ms} ms buffer (the server took {:.2} s to accept the stream)",
                asked.elapsed().as_secs_f32()
            ),
        );
        *s.error.lock().unwrap() = None;
        s.playing.store(true, Ordering::Relaxed);
        let mut primed = false;
        let mut checked = std::time::Instant::now();
        let mut high = 0;
        let mut logged_ms = f32::NAN;
        let mut logged_at = std::time::Instant::now();
        // Latency 0 while the server takes audio: no output device is attached to the stream yet.
        let mut unattached_since: Option<std::time::Instant> = None;
        let mut unattached_logged = false;
        s.last_write_ms.store(s.now_ms(), Ordering::Relaxed);
        while !s.quit.load(Ordering::Relaxed) {
            {
                let mut q = s.queue.lock().unwrap();
                if !primed && q.len() >= PREBUFFER {
                    primed = true;
                }
                if primed && q.len() >= CHUNK {
                    for v in chunk.iter_mut() {
                        *v = q.pop_front().unwrap_or(0.0);
                    }
                } else {
                    if primed {
                        // Ran dry: play what there is, then wait for a fresh prebuffer.
                        s.underruns.fetch_add(1, Ordering::Relaxed);
                        primed = false;
                    }
                    let n = q.len().min(CHUNK);
                    for (i, v) in chunk.iter_mut().enumerate() {
                        *v = if i < n && primed { q.pop_front().unwrap_or(0.0) } else { 0.0 };
                    }
                }
            }
            // Blocks until the server has room: this paces the loop to the sound card.
            let mut werr: c_int = 0;
            let ok = unsafe { (pulse.write)(handle, chunk.as_ptr() as *const c_void, CHUNK * 4, &mut werr) };
            let now = s.now_ms();
            let waited = now.saturating_sub(s.last_write_ms.swap(now, Ordering::Relaxed));
            if waited >= STALL_MS {
                log(s, &format!("the sound server took audio again after {:.1} s", waited as f32 / 1000.0));
                s.stall_logged.store(false, Ordering::Relaxed);
            }
            if ok < 0 {
                let e = format!("sound server went away ({})", pulse.describe(werr));
                log(s, &e);
                *s.error.lock().unwrap() = Some(e);
                break;
            }
            if !heard && chunk.iter().any(|v| *v != 0.0) {
                heard = true;
                log(s, "first sound sent to the server");
            }
            // Watch the server's latency; drop a backlog if one builds up.
            if checked.elapsed() >= Duration::from_millis(500)
                && let Some(latency) = pulse.latency
            {
                checked = std::time::Instant::now();
                let mut lerr: c_int = 0;
                let us = unsafe { latency(handle, &mut lerr) };
                if us != u64::MAX {
                    let ms = us as f32 / 1000.0;
                    s.server_ms.store(ms.to_bits(), Ordering::Relaxed);
                    if ms < 1.0 {
                        let since = *unattached_since.get_or_insert_with(std::time::Instant::now);
                        if !unattached_logged && since.elapsed() >= Duration::from_secs(2) {
                            log(s, "the server is taking audio but playing it nowhere yet: no output device is attached to the stream");
                            unattached_logged = true;
                        }
                        s.unattached.store(since.elapsed() >= Duration::from_secs(2), Ordering::Relaxed);
                    } else if let Some(since) = unattached_since.take() {
                        if unattached_logged {
                            log(s, &format!("an output device was attached after {:.1} s", since.elapsed().as_secs_f32()));
                        }
                        unattached_logged = false;
                        s.unattached.store(false, Ordering::Relaxed);
                    }
                    // Logged when it moves a lot, at most every 5 s.
                    if logged_ms.is_nan() || ((ms - logged_ms).abs() >= 200.0 && logged_at.elapsed() >= Duration::from_secs(5)) {
                        log(s, &format!("the server's latency is {ms:.0} ms"));
                        logged_ms = ms;
                        logged_at = std::time::Instant::now();
                    }
                    high = if ms > BACKLOG_CAP_MS { high + 1 } else { 0 };
                    if high >= 2
                        && let Some(flush) = pulse.flush
                    {
                        log(s, &format!("the server held {ms:.0} ms of audio: dropping the backlog"));
                        let mut ferr: c_int = 0;
                        unsafe { flush(handle, &mut ferr) };
                        high = 0;
                    }
                }
            }
        }
        s.playing.store(false, Ordering::Relaxed);
        s.unattached.store(false, Ordering::Relaxed);
        s.server_ms.store(f32::NAN.to_bits(), Ordering::Relaxed);
        unsafe { (pulse.free)(handle) };
    }
}
