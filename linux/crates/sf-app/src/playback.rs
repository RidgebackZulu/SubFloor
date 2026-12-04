//! Playing recordings back: an IQ file as the radio's source (with pause, seek, loop and speed), and
//! an audio file through the speakers (the radio's audio is held while it plays).

use sf_audio::AudioOut;
use sf_dsp::{AtomicF64, C32, IqBlock};
use sf_record::reader::{AudioReader, IqInfo, IqReader};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The stream number IQ playback's blocks carry (the RSP's count up from 1; the demo is 0).
pub const FILE_STREAM: u32 = 0xF11E_0000;

/// Transport controls, shared with the panel.
pub struct Transport {
    pub paused: AtomicBool,
    pub looping: AtomicBool,
    pub speed: AtomicF64,
    /// A seek waiting to happen (a frame), or −1.
    pub seek_to: AtomicI64,
    pub position: AtomicU64,
    pub ended: AtomicBool,
    pub quit: AtomicBool,
    pub error: Mutex<Option<String>>,
}

impl Transport {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            paused: AtomicBool::new(false),
            looping: AtomicBool::new(false),
            speed: AtomicF64::new(1.0),
            seek_to: AtomicI64::new(-1),
            position: AtomicU64::new(0),
            ended: AtomicBool::new(false),
            quit: AtomicBool::new(false),
            error: Mutex::new(None),
        })
    }

    pub fn seek(&self, frame: u64) {
        self.seek_to.store(frame as i64, Ordering::Relaxed);
        self.ended.store(false, Ordering::Relaxed);
    }
}

/// An IQ recording playing as the source.
pub struct IqPlayback {
    pub info: IqInfo,
    /// The centre the blocks are tagged with (the file's, or the radio's when the file has none).
    pub center_hz: f64,
    pub transport: Arc<Transport>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl IqPlayback {
    pub fn start(info: IqInfo, fallback_center_hz: f64, out: SyncSender<IqBlock>) -> Result<Self, String> {
        let mut reader = IqReader::new(info.clone()).map_err(|e| e.to_string())?;
        let transport = Transport::new();
        let center_hz = info.center_hz.unwrap_or(fallback_center_hz);
        let t = transport.clone();
        let rate = info.rate;
        let thread = std::thread::Builder::new()
            .name("sf-iq-file".into())
            .spawn(move || {
                let block = ((rate / 100.0).round() as usize).max(64);
                let mut buf = Vec::with_capacity(block * 2);
                let mut deadline = Instant::now();
                let mut t0 = 0.0;
                while !t.quit.load(Ordering::Relaxed) {
                    let seek = t.seek_to.swap(-1, Ordering::Relaxed);
                    if seek >= 0 {
                        let _ = reader.seek(seek as u64);
                        t.position.store(reader.position(), Ordering::Relaxed);
                    }
                    if t.paused.load(Ordering::Relaxed) || t.ended.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(15));
                        deadline = Instant::now();
                        continue;
                    }
                    buf.clear();
                    let n = match reader.read(block, &mut buf) {
                        Ok(n) => n,
                        Err(e) => {
                            *t.error.lock().unwrap() = Some(e.to_string());
                            0
                        }
                    };
                    if n == 0 {
                        if t.looping.load(Ordering::Relaxed) {
                            let _ = reader.seek(0);
                        } else {
                            t.ended.store(true, Ordering::Relaxed);
                        }
                        continue;
                    }
                    let samples: Vec<C32> = buf.chunks_exact(2).map(|p| C32::new(p[0], p[1])).collect();
                    let iq = IqBlock { samples: Arc::new(samples), center_hz, rate_hz: rate, t0, overload: false, stream: FILE_STREAM };
                    t0 += n as f64 / rate;
                    if out.send(iq).is_err() {
                        return;
                    }
                    t.position.store(reader.position(), Ordering::Relaxed);
                    // Paced to real time, times the speed.
                    let speed = t.speed.get().clamp(0.1, 16.0);
                    deadline += Duration::from_secs_f64(n as f64 / rate / speed);
                    let now = Instant::now();
                    if deadline > now {
                        std::thread::sleep(deadline - now);
                    } else if now - deadline > Duration::from_millis(200) {
                        deadline = now;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { info, center_hz, transport, thread: Some(thread) })
    }
}

impl Drop for IqPlayback {
    fn drop(&mut self) {
        self.transport.quit.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// An audio recording playing through the speakers.
pub struct AudioPlayback {
    pub path: std::path::PathBuf,
    pub rate: u32,
    pub frames: u64,
    pub transport: Arc<Transport>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl AudioPlayback {
    pub fn start(path: &std::path::Path, audio: Arc<AudioOut>) -> Result<Self, String> {
        let mut reader = AudioReader::open(path)?;
        let (rate, frames) = (reader.rate, reader.frames);
        let transport = Transport::new();
        let t = transport.clone();
        let thread = std::thread::Builder::new()
            .name("sf-player".into())
            .spawn(move || {
                let step = rate as f64 / sf_audio::RATE as f64;
                let mut input = Vec::new();
                let mut phase = 0.0f64;
                let mut out = Vec::new();
                while !t.quit.load(Ordering::Relaxed) {
                    let seek = t.seek_to.swap(-1, Ordering::Relaxed);
                    if seek >= 0 {
                        if let Err(e) = reader.seek(seek as u64) {
                            *t.error.lock().unwrap() = Some(e);
                        }
                        input.clear();
                        phase = 0.0;
                        t.position.store(reader.position(), Ordering::Relaxed);
                    }
                    if t.paused.load(Ordering::Relaxed) || t.ended.load(Ordering::Relaxed) || audio.status().buffered_ms > 120.0 {
                        std::thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                    // 20 ms at a time, resampled to the output's rate (linearly: recordings are 48 kHz).
                    let need = ((sf_audio::RATE as f64 * 0.02) * step).ceil() as usize + 2;
                    while input.len() < need {
                        match reader.read(need, &mut input) {
                            Ok(0) => break,
                            Ok(_) => {}
                            Err(e) => {
                                *t.error.lock().unwrap() = Some(e);
                                break;
                            }
                        }
                    }
                    if input.len() < 2 {
                        if t.looping.load(Ordering::Relaxed) {
                            let _ = reader.seek(0);
                        } else {
                            t.ended.store(true, Ordering::Relaxed);
                        }
                        input.clear();
                        continue;
                    }
                    out.clear();
                    while phase + 1.0 < input.len() as f64 && out.len() < sf_audio::RATE as usize / 50 {
                        let i = phase as usize;
                        let f = (phase - i as f64) as f32;
                        out.push(input[i] + (input[i + 1] - input[i]) * f);
                        phase += step;
                    }
                    let used = phase as usize;
                    input.drain(..used);
                    phase -= used as f64;
                    audio.push(&out);
                    t.position.store(reader.position().saturating_sub(input.len() as u64), Ordering::Relaxed);
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { path: path.to_path_buf(), rate, frames, transport, thread: Some(thread) })
    }

    pub fn seconds(&self) -> f64 {
        self.frames as f64 / self.rate.max(1) as f64
    }
}

impl Drop for AudioPlayback {
    fn drop(&mut self) {
        self.transport.quit.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
