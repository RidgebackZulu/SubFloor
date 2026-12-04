//! The demo band: a realistic slice of HF (9–19 MHz) generated as IQ in real time, so SubFloor can
//! be used without a radio. It models the RSP's front end too: gain, the IF filter and clipping, so
//! the front-panel controls behave as they will with the real radio.
//!
//! Narrowband signals cost one rotating phasor per output sample. Voice and broadcast audio are
//! made at 48 kHz and interpolated, so they stay cheap at 10 MS/s.

use crate::morse;
use crate::{AtomicF64, C32, IqBlock};
use std::f64::consts::TAU;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::time::{Duration, Instant};

/// The demo's controls, shared with the UI thread.
#[derive(Debug)]
pub struct DemoControl {
    pub center_hz: AtomicF64,
    /// Output sample rate (the RSP's rate after decimation).
    pub rate_hz: AtomicF64,
    /// Front-end gain relative to nominal, dB (LNA state and IF gain reduction).
    pub gain_db: AtomicF64,
    /// The IF filter's bandwidth, Hz.
    pub if_bandwidth_hz: AtomicF64,
    pub running: AtomicBool,
    pub quit: AtomicBool,
    /// Samples the consumer could not take in time.
    pub dropped_samples: AtomicU64,
    pub generated_samples: AtomicU64,
    /// Generation time as a fraction of real time (×1000).
    pub load_permille: AtomicU64,
    /// Real FT8 and WSPR transmissions for the demo's digital signals (tone sequences), handed in by
    /// the app (the encoders live above this crate). Taken by the demo thread.
    pub digital: std::sync::Mutex<Option<Digital>>,
}

/// Tone sequences for the demo's FT8 (79 tones, 0–7) and WSPR (162 symbols, 0–3) signals. With
/// them, those signals send real messages in UTC-aligned slots, so the decoders can read them.
#[derive(Clone, Debug, Default)]
pub struct Digital {
    pub ft8: Vec<Vec<u8>>,
    pub wspr: Vec<Vec<u8>>,
}

impl DemoControl {
    pub fn new(center_hz: f64, rate_hz: f64) -> Arc<Self> {
        Arc::new(Self {
            center_hz: AtomicF64::new(center_hz),
            rate_hz: AtomicF64::new(rate_hz),
            gain_db: AtomicF64::new(0.0),
            if_bandwidth_hz: AtomicF64::new(1.536e6),
            running: AtomicBool::new(true),
            quit: AtomicBool::new(false),
            dropped_samples: AtomicU64::new(0),
            generated_samples: AtomicU64::new(0),
            load_permille: AtomicU64::new(0),
            digital: std::sync::Mutex::new(None),
        })
    }
}

/// Starts the demo source: one 10 ms block at a time, paced to real time.
pub fn spawn(control: Arc<DemoControl>, out: SyncSender<IqBlock>) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("sf-demo".into())
        .spawn(move || {
            let mut band = DemoBand::new(0x5EED_F100);
            let mut deadline = Instant::now();
            let mut t = 0.0f64;
            while !control.quit.load(Ordering::Relaxed) {
                if let Ok(mut d) = control.digital.try_lock()
                    && let Some(digital) = d.take()
                {
                    // The stream clock against UTC, so slots line up with real time.
                    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
                    band.set_digital(digital, unix - t);
                }
                if !control.running.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(20));
                    deadline = Instant::now();
                    continue;
                }
                let rate = control.rate_hz.get();
                let count = (rate / 100.0).round() as usize;
                let started = Instant::now();
                let block = band.block(t, count, rate, control.center_hz.get(), control.gain_db.get(), control.if_bandwidth_hz.get());
                let spent = started.elapsed().as_secs_f64();
                control.load_permille.store((spent / 0.010 * 1000.0) as u64, Ordering::Relaxed);
                control.generated_samples.fetch_add(count as u64, Ordering::Relaxed);
                t += count as f64 / rate;
                match out.try_send(block) {
                    Ok(()) => {}
                    Err(TrySendError::Full(_)) => {
                        control.dropped_samples.fetch_add(count as u64, Ordering::Relaxed);
                    }
                    Err(TrySendError::Disconnected(_)) => return,
                }
                deadline += Duration::from_millis(10);
                let now = Instant::now();
                if deadline > now {
                    std::thread::sleep(deadline - now);
                } else if now - deadline > Duration::from_millis(200) {
                    // Too far behind (a stalled machine): start again from now rather than burst.
                    deadline = now;
                }
            }
        })
        .expect("demo thread")
}

// MARK: The band

/// Small, fast, deterministic random numbers.
#[derive(Clone, Debug)]
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    /// Uniform in [0, 1).
    fn f(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.f()
    }
    /// Approximately normal (sum of four uniforms), unit variance.
    fn normal_f32(&mut self) -> f32 {
        let v = self.next();
        let a = (v & 0xFFFF) as f32 + ((v >> 16) & 0xFFFF) as f32 + ((v >> 32) & 0xFFFF) as f32 + ((v >> 48) & 0xFFFF) as f32;
        (a / 65535.0 - 2.0) * 1.7320508
    }
}

fn hash(a: u64) -> u64 {
    let mut x = a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03;
    x ^= x >> 31;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^ (x >> 29)
}

/// Audio made at 48 kHz for voice and broadcast signals.
const BB_RATE: f64 = 48_000.0;

#[derive(Debug)]
enum Kind {
    Carrier,
    /// On–off keying of `units` (one entry per dot length).
    Keyed {
        units: Vec<bool>,
        unit_s: f64,
        edge_s: f64,
    },
    /// Frequency-shift keying: `tones` tones `spacing` Hz apart, transmitted for `length_s` from
    /// `start_s` into every `period_s`, on a share `duty` of the periods.
    Fsk {
        tones: u32,
        spacing: f64,
        baud: f64,
        period_s: f64,
        start_s: f64,
        length_s: f64,
        duty: f64,
        seed: u64,
        /// Real tone sequences to send (one per period, chosen by the period), else random tones.
        messages: Option<std::sync::Arc<Vec<Vec<u8>>>>,
        /// Added to the stream time for the period's timing (UTC alignment).
        clock: f64,
    },
    /// PSK31: phase reversals with a cosine amplitude shape. `sign` is the carrier's sign entering
    /// symbol `symbol`.
    Psk31 {
        seed: u64,
        sign: f32,
        symbol: i64,
    },
    /// Double-sideband AM with a real 48 kHz audio programme.
    Am {
        audio: Audio,
        depth: f32,
    },
    /// A complex 48 kHz baseband (SSB voice, wide data) on a suppressed carrier.
    Baseband {
        source: Complex48,
    },
}

/// A source of 48 kHz audio for AM stations.
#[derive(Debug)]
enum Audio {
    Music(Music),
    Speech(Voice),
}

#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
enum Complex48 {
    /// Single-sideband voice; `upper` for USB.
    Ssb { voice: Voice, upper: bool },
    /// A wide PSK data signal: random QPSK symbols at `baud`, linearly interpolated.
    Data { baud: f64, symbols: (C32, C32), next_symbol_k: u64, rng: Rng },
}

#[derive(Debug)]
struct Signal {
    freq_hz: f64,
    /// Drift, Hz per second (a few transmitters wander).
    drift_hz_s: f64,
    amp: f32,
    kind: Kind,
    /// Fading: depth 0–1 and period in seconds.
    qsb_depth: f64,
    qsb_period: f64,
    qsb_phase: f64,
    /// Carrier phase at the start of the next block, radians.
    phase: f64,
    /// 48 kHz samples covering the current block: `bb[i]` is sample `bb_k0 + i`.
    bb: Vec<C32>,
    bb_k0: u64,
}

impl Signal {
    fn new(freq_hz: f64, amp_db: f64, kind: Kind, rng: &mut Rng) -> Self {
        Self {
            freq_hz,
            drift_hz_s: 0.0,
            amp: 10f64.powf(amp_db / 20.0) as f32,
            kind,
            qsb_depth: rng.range(0.0, 0.7),
            qsb_period: rng.range(6.0, 30.0),
            qsb_phase: rng.range(0.0, TAU),
            phase: rng.range(0.0, TAU),
            bb: Vec::new(),
            bb_k0: 0,
        }
    }

    fn fade(&self, t: f64) -> f32 {
        let s = 0.5 + 0.5 * (TAU * t / self.qsb_period + self.qsb_phase).sin();
        (1.0 - self.qsb_depth * s) as f32
    }

    fn frequency(&self, t: f64) -> f64 {
        if self.drift_hz_s == 0.0 {
            return self.freq_hz;
        }
        // Wanders back and forth over a few kHz with a period of about three minutes.
        self.freq_hz + self.drift_hz_s * 30.0 * (TAU * t / 180.0).sin()
    }

    /// Adds this signal's samples for the block to `out`.
    fn render(&mut self, out: &mut [C32], t0: f64, rate: f64, center: f64, gain: f32, if_bw: f64) {
        let n = out.len();
        let offset = self.frequency(t0) - center;
        let half = rate / 2.0;
        if offset.abs() > half * 0.995 {
            // Out of the span: keep the carrier phase moving so it is continuous when it returns.
            return;
        }
        // The IF filter: flat inside its passband, steep skirts outside.
        let edge = if_bw / 2.0;
        let filter = if offset.abs() <= edge { 1.0 } else { (-((offset.abs() - edge) / (if_bw * 0.04 + 1e3)).powi(2)).exp() };
        let dur = n as f64 / rate;
        let a0 = self.amp * gain * self.fade(t0) * filter as f32;
        let a1 = self.amp * gain * self.fade(t0 + dur) * filter as f32;
        let da = (a1 - a0) / n as f32;
        let step = TAU * offset / rate;

        match &mut self.kind {
            Kind::Carrier => {
                rotate_into(out, self.phase, step, |k| a0 + da * k as f32);
                self.phase = (self.phase + step * n as f64).rem_euclid(TAU);
            }
            Kind::Keyed { units, unit_s, edge_s } => {
                let units = &*units;
                let len = units.len();
                let (unit_s, edge_s) = (*unit_s, *edge_s);
                let dt = 1.0 / rate;
                // The unit and the position in it, advanced per sample without divisions.
                let u0 = (t0 / unit_s).floor();
                let mut p = t0 - u0 * unit_s;
                let mut i = (u0 as i64).rem_euclid(len as i64) as usize;
                let mut on = units[i];
                let mut prev = units[(i + len - 1) % len];
                rotate_into(out, self.phase, step, |k| {
                    if p >= unit_s {
                        p -= unit_s;
                        i = (i + 1) % len;
                        prev = on;
                        on = units[i];
                    }
                    let env = if on != prev && p < edge_s {
                        let x = 0.5 - 0.5 * (std::f64::consts::PI * p / edge_s).cos();
                        if on { x } else { 1.0 - x }
                    } else if on {
                        1.0
                    } else {
                        0.0
                    };
                    p += dt;
                    (a0 + da * k as f32) * env as f32
                });
                self.phase = (self.phase + step * n as f64).rem_euclid(TAU);
            }
            Kind::Fsk { tones, spacing, baud, period_s, start_s, length_s, duty, seed, messages, clock } => {
                // Split the block at symbol boundaries; the phase is carried exactly across them.
                let (tones, spacing, baud, period_s, start_s, length_s, duty, seed, clock) =
                    (*tones, *spacing, *baud, *period_s, *start_s, *length_s, *duty, *seed, *clock);
                let messages = messages.clone();
                let t0 = t0 + clock;
                let mut k = 0usize;
                let mut phase = self.phase;
                while k < n {
                    let t = t0 + k as f64 / rate;
                    let period = (t / period_s).floor();
                    let into = t - period * period_s - start_s;
                    let transmitting = into >= 0.0 && into < length_s && (hash(seed ^ period as u64) % 1000) as f64 / 1000.0 < duty;
                    // The next boundary: the next symbol, the end of the transmission, or the next period.
                    let next_t = if transmitting {
                        let sym = (into * baud).floor();
                        (period * period_s + start_s + (sym + 1.0) / baud).min(period * period_s + start_s + length_s)
                    } else if into < 0.0 {
                        period * period_s + start_s
                    } else {
                        (period + 1.0) * period_s + start_s
                    };
                    let end = (((next_t - t0) * rate).ceil() as usize).clamp(k + 1, n);
                    if transmitting {
                        let sym = (into * baud).floor() as u64;
                        let tone = match &messages {
                            Some(m) if !m.is_empty() => {
                                let msg = &m[(hash(seed ^ period as u64) % m.len() as u64) as usize];
                                *msg.get(sym as usize).unwrap_or(&0) as u64
                            }
                            _ => hash(seed ^ (period as u64).wrapping_mul(1_000_003) ^ sym) % tones as u64,
                        };
                        let w = step + TAU * (tone as f64 * spacing) / rate;
                        // 5 ms ramps at the start and end of a transmission.
                        let ramp = |tt: f64| -> f32 {
                            let x = (tt / 0.005).min((length_s - tt) / 0.005);
                            if x >= 1.0 {
                                return 1.0;
                            }
                            (0.5 - 0.5 * (std::f64::consts::PI * x.max(0.0)).cos()) as f32
                        };
                        let base_into = into;
                        rotate_into(&mut out[k..end], phase, w, |j| (a0 + da * (k + j) as f32) * ramp(base_into + j as f64 / rate));
                        phase = (phase + w * (end - k) as f64).rem_euclid(TAU);
                    } else {
                        phase = (phase + step * (end - k) as f64).rem_euclid(TAU);
                    }
                    k = end;
                }
                self.phase = phase;
            }
            Kind::Psk31 { seed, sign, symbol } => {
                let seed = *seed;
                let symbol_s = 1.0 / 31.25;
                let reversal_at = |s: i64| {
                    // Idle (all reversals) half the time, random text the rest.
                    let idle = (s / 120) % 2 == 0;
                    idle || !hash(seed ^ s as u64).is_multiple_of(3)
                };
                let dt = 1.0 / rate;
                let s0 = (t0 / symbol_s).floor() as i64;
                let (mut cur, mut sgn) = (*symbol, *sign);
                while cur < s0 {
                    if reversal_at(cur) {
                        sgn = -sgn;
                    }
                    cur += 1;
                }
                let mut p = t0 - s0 as f64 * symbol_s;
                let mut rev = reversal_at(cur);
                // cos(π·p/T) by a rotating phasor, reset at each symbol.
                let w = std::f64::consts::PI * dt / symbol_s;
                let r = C32::new(w.cos() as f32, w.sin() as f32);
                let ph = std::f64::consts::PI * p / symbol_s;
                let mut e = C32::new(ph.cos() as f32, ph.sin() as f32);
                rotate_into(out, self.phase, step, |k| {
                    if p >= symbol_s {
                        p -= symbol_s;
                        if rev {
                            sgn = -sgn;
                        }
                        cur += 1;
                        rev = reversal_at(cur);
                        let ph = std::f64::consts::PI * p / symbol_s;
                        e = C32::new(ph.cos() as f32, ph.sin() as f32);
                    }
                    let env = if rev { e.re } else { 1.0 };
                    e *= r;
                    p += dt;
                    (a0 + da * k as f32) * sgn * env
                });
                *symbol = cur;
                *sign = sgn;
                self.phase = (self.phase + step * n as f64).rem_euclid(TAU);
            }
            Kind::Am { audio, depth } => {
                let depth = *depth;
                fill_baseband(&mut self.bb, &mut self.bb_k0, t0, n, rate, |k| C32::new(audio.sample(k), 0.0));
                let mut cur = Cursor::new(&self.bb, self.bb_k0, t0, rate);
                rotate_into(out, self.phase, step, |k| {
                    let a = cur.next().re;
                    (a0 + da * k as f32) * (1.0 + depth * a)
                });
                self.phase = (self.phase + step * n as f64).rem_euclid(TAU);
            }
            Kind::Baseband { source } => {
                fill_baseband(&mut self.bb, &mut self.bb_k0, t0, n, rate, |k| source.sample(k));
                let mut cur = Cursor::new(&self.bb, self.bb_k0, t0, rate);
                let r = C32::new(step.cos() as f32, step.sin() as f32);
                for (chunk_index, chunk) in out.chunks_mut(256).enumerate() {
                    let p = self.phase + step * (chunk_index * 256) as f64;
                    let mut c = C32::new(p.cos() as f32, p.sin() as f32);
                    let base = chunk_index * 256;
                    for (j, o) in chunk.iter_mut().enumerate() {
                        *o += c * cur.next() * (a0 + da * (base + j) as f32);
                        c *= r;
                    }
                }
                self.phase = (self.phase + step * n as f64).rem_euclid(TAU);
            }
        }
    }
}

/// `out[k] += amplitude(k) · e^{i(phase + k·step)}`, by a rotating phasor re-seeded every 256
/// samples so rounding never accumulates.
#[inline]
fn rotate_into(out: &mut [C32], phase: f64, step: f64, mut amplitude: impl FnMut(usize) -> f32) {
    let r = C32::new(step.cos() as f32, step.sin() as f32);
    for (chunk_index, chunk) in out.chunks_mut(256).enumerate() {
        let p = phase + step * (chunk_index * 256) as f64;
        let mut c = C32::new(p.cos() as f32, p.sin() as f32);
        let base = chunk_index * 256;
        for (j, o) in chunk.iter_mut().enumerate() {
            let a = amplitude(base + j);
            o.re += a * c.re;
            o.im += a * c.im;
            c *= r;
        }
    }
}

/// Makes sure `bb` holds the 48 kHz samples `k0..` that cover `[t0, t0 + n/rate]` plus one.
fn fill_baseband(bb: &mut Vec<C32>, k0: &mut u64, t0: f64, n: usize, rate: f64, mut source: impl FnMut(u64) -> C32) {
    let first = (t0 * BB_RATE).floor() as u64;
    let last = ((t0 + n as f64 / rate) * BB_RATE).floor() as u64 + 1;
    let have_until = *k0 + bb.len() as u64; // exclusive
    if bb.is_empty() || first < *k0 || first > have_until {
        bb.clear();
        *k0 = first;
        for k in first..=last {
            bb.push(source(k));
        }
        return;
    }
    let drop = (first - *k0) as usize;
    bb.drain(..drop.min(bb.len()));
    *k0 = first;
    let mut k = *k0 + bb.len() as u64;
    while k <= last {
        bb.push(source(k));
        k += 1;
    }
}

/// Walks the 48 kHz samples at the output rate, interpolating linearly.
struct Cursor<'a> {
    bb: &'a [C32],
    i: usize,
    f: f32,
    step: f32,
}

impl<'a> Cursor<'a> {
    fn new(bb: &'a [C32], k0: u64, t0: f64, rate: f64) -> Self {
        let x = (t0 * BB_RATE - k0 as f64).max(0.0);
        let i = x.floor() as usize;
        Self { bb, i, f: (x - i as f64) as f32, step: (BB_RATE / rate) as f32 }
    }

    #[inline]
    fn next(&mut self) -> C32 {
        let i = self.i.min(self.bb.len() - 2);
        let v = self.bb[i] + (self.bb[i + 1] - self.bb[i]) * self.f;
        self.f += self.step;
        if self.f >= 1.0 {
            self.f -= 1.0;
            self.i += 1;
        }
        v
    }
}

// MARK: Audio programmes

/// A speaking voice: a glottal pitch with its harmonics, shaped by moving formants, in syllables
/// and talk spurts. The harmonics are powers of one phasor, so a sample costs no trigonometry
/// beyond the fundamental's.
#[derive(Debug)]
struct Voice {
    rng: Rng,
    pitch: f64,
    pitch_target: f64,
    base_pitch: f64,
    phi: f64,
    weights: [f32; 32],
    harmonics: usize,
    countdown: u32,
    syllable_phase: f64,
    syllable_rate: f64,
    talking: bool,
    spurt_left: f64,
    formants: (f64, f64),
    formant_target: (f64, f64),
    level: f32,
    level_target: f32,
}

impl Voice {
    fn new(seed: u64, base_pitch: f64) -> Self {
        let mut rng = Rng(seed | 1);
        Self {
            pitch: base_pitch,
            pitch_target: base_pitch,
            base_pitch,
            phi: rng.range(0.0, TAU),
            weights: [0.0; 32],
            harmonics: 0,
            countdown: 0,
            syllable_phase: 0.0,
            syllable_rate: 4.0,
            talking: true,
            spurt_left: rng.range(2.0, 8.0),
            formants: (600.0, 1500.0),
            formant_target: (600.0, 1500.0),
            level: 0.0,
            level_target: 0.0,
            rng,
        }
    }

    /// The slow parts (talk spurts, syllables, intonation, formants), every 64 samples.
    fn update(&mut self) {
        let dt = 64.0 / BB_RATE;
        self.spurt_left -= dt;
        if self.spurt_left <= 0.0 {
            self.talking = !self.talking;
            self.spurt_left = if self.talking { self.rng.range(2.5, 9.0) } else { self.rng.range(0.6, 3.5) };
        }
        self.syllable_phase += TAU * self.syllable_rate * dt;
        if self.syllable_phase > TAU {
            self.syllable_phase -= TAU;
            self.syllable_rate = self.rng.range(3.0, 6.0);
            self.pitch_target = self.base_pitch * self.rng.range(0.85, 1.3);
            self.formant_target = (self.rng.range(350.0, 850.0), self.rng.range(1000.0, 2300.0));
        }
        self.pitch += (self.pitch_target - self.pitch) * 0.025;
        self.formants.0 += (self.formant_target.0 - self.formants.0) * 0.05;
        self.formants.1 += (self.formant_target.1 - self.formants.1) * 0.05;
        let syllable = self.syllable_phase.sin().max(0.0).powf(0.6);
        self.level_target = if self.talking { (0.25 + 0.75 * syllable) as f32 } else { 0.0 };
        self.harmonics = ((2700.0 / self.pitch) as usize).min(32);
        for h in 1..=self.harmonics {
            let f = self.pitch * h as f64;
            self.weights[h - 1] =
                if f < 300.0 { 0.0 } else { (formant(f, self.formants.0, 180.0) + 0.6 * formant(f, self.formants.1, 260.0) + 0.04) as f32 };
        }
    }

    /// The next 48 kHz sample as an analytic (positive-frequency) signal, band-limited to the
    /// 300–2700 Hz of an SSB filter; mirrored for LSB.
    fn analytic(&mut self, upper: bool) -> C32 {
        if self.countdown == 0 {
            self.update();
            self.countdown = 64;
        }
        self.countdown -= 1;
        self.phi = (self.phi + TAU * self.pitch / BB_RATE).rem_euclid(TAU);
        self.level += (self.level_target - self.level) * 0.004;
        if self.level < 1e-4 {
            return C32::new(0.0, 0.0);
        }
        let z = C32::new(self.phi.cos() as f32, self.phi.sin() as f32);
        let mut zh = z;
        let mut acc = C32::new(0.0, 0.0);
        for h in 0..self.harmonics {
            acc += zh * self.weights[h];
            zh *= z;
        }
        if !upper {
            acc = acc.conj();
        }
        acc * (0.35 * self.level)
    }

    fn real(&mut self) -> f32 {
        self.analytic(true).re * 2.0
    }
}

fn formant(f: f64, centre: f64, width: f64) -> f64 {
    let x = (f - centre) / width;
    (-x * x).exp()
}

/// Simple broadcast music: chords that change every half second or so, each note with harmonics
/// and a decay. Every partial is a rotating phasor.
#[derive(Debug)]
struct Music {
    rng: Rng,
    partials: Vec<(C32, C32, f32)>,
    age: f64,
    note_len: f64,
}

impl Music {
    fn new(seed: u64) -> Self {
        let mut m = Self { rng: Rng(seed | 1), partials: Vec::new(), age: 0.0, note_len: 0.5 };
        m.change();
        m
    }

    fn change(&mut self) {
        const SCALE: [f64; 8] = [0.0, 2.0, 4.0, 7.0, 9.0, 12.0, 14.0, 16.0];
        let root = 110.0 * 2f64.powf(self.rng.range(0.0, 12.0).floor() / 12.0);
        self.partials.clear();
        for i in 0..3 {
            let step = SCALE[(self.rng.next() % SCALE.len() as u64) as usize];
            let octave = if i == 0 { 1.0 } else { 2.0 + (self.rng.next() % 2) as f64 };
            let f = root * octave * 2f64.powf(step / 12.0);
            let a = self.rng.range(0.4, 1.0);
            for h in 0..3 {
                let fh = f * (h + 1) as f64;
                if fh > 4500.0 {
                    continue;
                }
                let w = TAU * fh / BB_RATE;
                let p0 = self.rng.range(0.0, TAU);
                self.partials.push((
                    C32::new(p0.cos() as f32, p0.sin() as f32),
                    C32::new(w.cos() as f32, w.sin() as f32),
                    (a / (h + 1) as f64) as f32,
                ));
            }
        }
        self.age = 0.0;
        self.note_len = self.rng.range(0.25, 0.8);
    }

    fn sample(&mut self) -> f32 {
        self.age += 1.0 / BB_RATE;
        if self.age > self.note_len {
            self.change();
        }
        let env = ((-(self.age) * 2.5).exp() * 0.7 + 0.3) as f32;
        let mut s = 0.0;
        for (z, r, a) in self.partials.iter_mut() {
            *z *= *r;
            s += *a * z.im;
        }
        s * env * 0.3
    }
}

impl Audio {
    fn sample(&mut self, _k: u64) -> f32 {
        match self {
            Audio::Music(m) => m.sample(),
            Audio::Speech(v) => v.real(),
        }
    }
}

impl Complex48 {
    fn sample(&mut self, k: u64) -> C32 {
        match self {
            Complex48::Ssb { voice, upper } => voice.analytic(*upper),
            Complex48::Data { baud, symbols, next_symbol_k, rng } => {
                let per = BB_RATE / *baud;
                let pos = k as f64 / per;
                let s = pos.floor() as u64;
                if s >= *next_symbol_k {
                    symbols.0 = symbols.1;
                    let q = |b: u64| if b & 1 == 0 { std::f32::consts::FRAC_1_SQRT_2 } else { -std::f32::consts::FRAC_1_SQRT_2 };
                    let v = rng.next();
                    symbols.1 = C32::new(q(v), q(v >> 1));
                    *next_symbol_k = s + 1;
                }
                let f = (pos - s as f64) as f32;
                symbols.0 + (symbols.1 - symbols.0) * f
            }
        }
    }
}

// MARK: The band plan of the demo

/// The demo's whole scene.
pub struct DemoBand {
    signals: Vec<Signal>,
    rng: Rng,
    /// Lightning: remaining crash energy and its decay.
    crash: f32,
    next_crash_t: f64,
}

impl DemoBand {
    pub fn new(seed: u64) -> Self {
        let mut rng = Rng(seed);
        let mut s: Vec<Signal> = Vec::new();

        // Shortwave broadcasters (AM, 5 kHz channels): 31, 25, 22, 19 and 16 m.
        for &(lo, hi, count) in
            &[(9.40e6, 9.90e6, 16), (11.60e6, 12.10e6, 14), (13.57e6, 13.87e6, 11), (15.10e6, 15.80e6, 16), (17.48e6, 17.90e6, 9)]
        {
            let mut used = std::collections::HashSet::new();
            for _ in 0..count {
                let ch = ((rng.range(lo, hi) / 5e3).round() * 5e3) as i64;
                if !used.insert(ch) {
                    continue;
                }
                let audio = if rng.f() < 0.6 {
                    Audio::Music(Music::new(rng.next()))
                } else {
                    Audio::Speech(Voice::new(rng.next(), rng.range(100.0, 210.0)))
                };
                let mut sig = Signal::new(ch as f64, rng.range(-75.0, -28.0), Kind::Am { audio, depth: 0.75 }, &mut rng);
                sig.qsb_depth = rng.range(0.1, 0.6);
                s.push(sig);
            }
        }

        // 20 m: CW at the bottom, digital modes, then phone.
        let cw_texts = [
            "CQ CQ DE SUBFLOOR K",
            "CQ TEST DE W1AW W1AW TEST",
            "TNX FER QSO 73 DE G4ABC SK",
            "CQ DX CQ DX DE JA1XYZ K",
            "UR RST 599 599 NAME BOB QTH OHIO",
            "QRZ? DE VK2DEF K",
            "CQ CQ CQ DE DL0SF DL0SF K",
            "5NN TU",
            "CQ POTA DE K9POTA K",
            "R R 73 GL",
        ];
        for (i, text) in cw_texts.iter().enumerate() {
            let f = 14_000_000.0 + 2_500.0 + rng.range(0.0, 64_000.0);
            let wpm = rng.range(14.0, 32.0);
            let unit_s = morse::dot_seconds(wpm);
            let kind = Kind::Keyed { units: morse::key_units(text, 14), unit_s, edge_s: 0.004 };
            let mut sig = Signal::new(f, rng.range(-100.0, -45.0), kind, &mut rng);
            if i == 0 {
                sig.freq_hz = 14_030_000.0;
                sig.amp = 10f32.powf(-50.0 / 20.0);
            }
            s.push(sig);
        }
        // The NCDXF beacon on 14.100 (callsign, then four dashes).
        s.push(Signal::new(
            14_100_000.0,
            -70.0,
            Kind::Keyed { units: morse::key_units("4U1UN TTTT", 30), unit_s: morse::dot_seconds(22.0), edge_s: 0.004 },
            &mut rng,
        ));
        // PSK31 around 14.0705–14.0712.
        for _ in 0..5 {
            let f = 14_070_500.0 + rng.range(0.0, 1_500.0);
            s.push(Signal::new(f, rng.range(-100.0, -70.0), Kind::Psk31 { seed: rng.next(), sign: 1.0, symbol: 0 }, &mut rng));
        }
        // FT8 at 14.074: 15 s slots, 79 symbols of 0.16 s, 8 tones 6.25 Hz apart.
        for i in 0..18 {
            let audio = rng.range(200.0, 2_900.0);
            let even = i % 2 == 0;
            let kind = Kind::Fsk {
                tones: 8,
                spacing: 6.25,
                baud: 6.25,
                period_s: 30.0,
                start_s: if even { 0.5 } else { 15.5 },
                length_s: 79.0 / 6.25,
                duty: rng.range(0.5, 1.0),
                seed: rng.next(),
                messages: None,
                clock: 0.0,
            };
            let mut sig = Signal::new(14_074_000.0 + audio, rng.range(-110.0, -70.0), kind, &mut rng);
            sig.qsb_depth = rng.range(0.0, 0.3);
            s.push(sig);
        }
        // RTTY: 170 Hz shift, 45.45 baud, sending in bursts.
        for _ in 0..3 {
            let kind = Kind::Fsk {
                tones: 2,
                spacing: 170.0,
                baud: 45.45,
                period_s: rng.range(20.0, 45.0),
                start_s: 0.0,
                length_s: rng.range(8.0, 18.0),
                duty: 1.0,
                seed: rng.next(),
                messages: None,
                clock: 0.0,
            };
            s.push(Signal::new(14_080_000.0 + rng.range(0.0, 9_000.0), rng.range(-90.0, -60.0), kind, &mut rng));
        }
        // WSPR: 4 tones 1.4648 Hz apart for 110.6 s of every two minutes.
        for _ in 0..6 {
            let kind = Kind::Fsk {
                tones: 4,
                spacing: 1.4648,
                baud: 1.4648,
                period_s: 120.0,
                start_s: 1.0,
                length_s: 162.0 / 1.4648,
                duty: rng.range(0.3, 0.8),
                seed: rng.next(),
                messages: None,
                clock: 0.0,
            };
            // Tone 0 here: the centre (as WSPR reports it) is 1.5 tones up, in the 1400–1600 Hz
            // sub-band above the 14.0956 MHz dial.
            s.push(Signal::new(14_095_600.0 + 1_400.0 + rng.range(5.0, 195.0) - 1.5 * 1.4648, rng.range(-115.0, -95.0), kind, &mut rng));
        }
        // SSB phone, 14.150–14.350.
        for _ in 0..12 {
            let f = ((14_150_000.0 + rng.range(0.0, 200_000.0)) / 1e3).round() * 1e3;
            let source = Complex48::Ssb { voice: Voice::new(rng.next(), rng.range(95.0, 230.0)), upper: true };
            s.push(Signal::new(f, rng.range(-95.0, -40.0), Kind::Baseband { source }, &mut rng));
        }
        // 17 m and 30 m, lightly.
        for _ in 0..6 {
            let f = 18_068_000.0 + rng.range(0.0, 100_000.0);
            let source = Complex48::Ssb { voice: Voice::new(rng.next(), rng.range(95.0, 230.0)), upper: true };
            s.push(Signal::new(f, rng.range(-100.0, -55.0), Kind::Baseband { source }, &mut rng));
        }
        for text in cw_texts.iter().take(6) {
            let f = 10_100_000.0 + rng.range(0.0, 40_000.0);
            let kind = Kind::Keyed { units: morse::key_units(text, 14), unit_s: morse::dot_seconds(rng.range(16.0, 28.0)), edge_s: 0.004 };
            s.push(Signal::new(f, rng.range(-100.0, -60.0), kind, &mut rng));
        }
        // A time-signal station: 100 ms pulses every second.
        let mut pulses = vec![true];
        pulses.extend(std::iter::repeat_n(false, 9));
        s.push(Signal::new(14_996_000.0, -45.0, Kind::Keyed { units: pulses, unit_s: 0.1, edge_s: 0.003 }, &mut rng));
        // Wide data signals (STANAG-like, 2.4 kHz QPSK) and a drifting carrier.
        for &f in &[13_178_000.0, 14_540_000.0, 16_090_000.0] {
            let source = Complex48::Data {
                baud: 2_400.0,
                symbols: (C32::new(0.0, 0.0), C32::new(0.0, 0.0)),
                next_symbol_k: 0,
                rng: Rng(rng.next() | 1),
            };
            let mut sig = Signal::new(f, rng.range(-75.0, -55.0), Kind::Baseband { source }, &mut rng);
            sig.qsb_depth = 0.1;
            s.push(sig);
        }
        let mut drifter = Signal::new(14_620_000.0, -62.0, Kind::Carrier, &mut rng);
        drifter.drift_hz_s = 60.0;
        drifter.qsb_depth = 0.0;
        s.push(drifter);
        // A few steady carriers (spurs and utilities).
        for &f in &[13_400_000.0, 14_850_000.0, 12_500_000.0, 16_250_000.0] {
            let mut c = Signal::new(f, rng.range(-90.0, -70.0), Kind::Carrier, &mut rng);
            c.qsb_depth = 0.05;
            s.push(c);
        }

        Self { signals: s, rng, crash: 0.0, next_crash_t: 3.0 }
    }

    /// One block of `count` samples starting at stream time `t0`.
    /// Has the FT8-like (8-tone) and WSPR-like (4-tone) signals send these real messages, their slots
    /// timed by stream time + `clock` (UTC).
    pub fn set_digital(&mut self, digital: Digital, clock: f64) {
        let ft8 = std::sync::Arc::new(digital.ft8);
        let wspr = std::sync::Arc::new(digital.wspr);
        for sig in self.signals.iter_mut() {
            if let Kind::Fsk { tones, messages, clock: c, .. } = &mut sig.kind {
                match *tones {
                    8 => *messages = Some(ft8.clone()),
                    4 => *messages = Some(wspr.clone()),
                    _ => continue,
                }
                *c = clock;
            }
        }
    }

    pub fn block(&mut self, t0: f64, count: usize, rate: f64, center: f64, gain_db: f64, if_bw: f64) -> IqBlock {
        let gain = 10f64.powf(gain_db / 20.0) as f32;
        let mut out = vec![C32::new(0.0, 0.0); count];

        // Signals: split across threads when the block is large (high sample rates).
        let active: Vec<usize> = (0..self.signals.len()).filter(|&i| (self.signals[i].frequency(t0) - center).abs() < rate / 2.0).collect();
        let work = active.len() * count;
        let threads = if work > 300_000 { std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(2, 6) } else { 1 };
        if threads == 1 {
            for &i in &active {
                self.signals[i].render(&mut out, t0, rate, center, gain, if_bw);
            }
        } else {
            let mut refs: Vec<&mut Signal> = Vec::new();
            for (i, sig) in self.signals.iter_mut().enumerate() {
                if active.binary_search(&i).is_ok() {
                    refs.push(sig);
                }
            }
            let per = refs.len().div_ceil(threads);
            let partials: Vec<Vec<C32>> = std::thread::scope(|scope| {
                let handles: Vec<_> = refs
                    .chunks_mut(per.max(1))
                    .map(|group| {
                        scope.spawn(move || {
                            let mut part = vec![C32::new(0.0, 0.0); count];
                            for sig in group.iter_mut() {
                                sig.render(&mut part, t0, rate, center, gain, if_bw);
                            }
                            part
                        })
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().expect("demo worker")).collect()
            });
            for part in partials {
                for (o, p) in out.iter_mut().zip(part.iter()) {
                    *o += *p;
                }
            }
        }

        // Noise: the antenna's (which the gain scales) and the receiver's own (which it does not),
        // with lightning crashes now and then.
        let antenna = 1.0e-3 * gain;
        let adc = 1.2e-4f32;
        let dt = 1.0 / rate;
        let decay = (-(dt / 0.012)).exp() as f32;
        let mut t = t0;
        for o in out.iter_mut() {
            if t >= self.next_crash_t {
                self.crash = self.rng.range(8.0, 60.0) as f32;
                self.next_crash_t = t + self.rng.range(2.0, 14.0);
            }
            let level = antenna * (1.0 + self.crash) + adc;
            o.re += level * self.rng.normal_f32();
            o.im += level * self.rng.normal_f32();
            self.crash *= decay;
            t += dt;
        }

        // The ADC: ±1 full scale.
        let mut overload = false;
        for o in out.iter_mut() {
            if o.re.abs() > 1.0 || o.im.abs() > 1.0 {
                overload = true;
                o.re = o.re.clamp(-1.0, 1.0);
                o.im = o.im.clamp(-1.0, 1.0);
            }
        }
        IqBlock { samples: std::sync::Arc::new(out), center_hz: center, rate_hz: rate, t0, overload, stream: 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_are_continuous_and_in_range() {
        let mut band = DemoBand::new(1);
        let a = band.block(0.0, 20_000, 2e6, 14.1e6, 0.0, 1.536e6);
        let b = band.block(0.01, 20_000, 2e6, 14.1e6, 0.0, 1.536e6);
        assert_eq!(a.samples.len(), 20_000);
        assert!(!a.overload && !b.overload);
        let rms = (a.samples.iter().map(|c| c.norm_sqr()).sum::<f32>() / 20_000.0).sqrt();
        assert!(rms > 1e-4 && rms < 0.5, "rms {rms}");
    }

    #[test]
    fn too_much_gain_clips() {
        let mut band = DemoBand::new(1);
        let a = band.block(0.0, 20_000, 2e6, 14.1e6, 40.0, 1.536e6);
        assert!(a.overload);
    }

    #[test]
    fn real_time_at_two_megasamples() {
        // The demo must comfortably keep up with the RSP's default rate (in an optimised build).
        if cfg!(debug_assertions) {
            return;
        }
        let mut band = DemoBand::new(1);
        let start = Instant::now();
        let mut t = 0.0;
        for _ in 0..100 {
            band.block(t, 20_000, 2e6, 14.1e6, 0.0, 1.536e6);
            t += 0.01;
        }
        let spent = start.elapsed().as_secs_f64();
        assert!(spent < 0.6, "one second of demo took {spent:.2} s");
    }
}

#[cfg(test)]
mod profile {
    use super::*;
    #[test]
    #[ignore]
    fn per_kind() {
        let mut band = DemoBand::new(1);
        let mut times: std::collections::BTreeMap<&str, f64> = Default::default();
        let mut out = vec![C32::new(0.0, 0.0); 20_000];
        let mut t = 0.0;
        for _ in 0..50 {
            for s in band.signals.iter_mut() {
                if (s.frequency(t) - 14.1e6).abs() > 1e6 {
                    continue;
                }
                let name = match s.kind {
                    Kind::Carrier => "carrier",
                    Kind::Keyed { .. } => "keyed",
                    Kind::Fsk { .. } => "fsk",
                    Kind::Psk31 { .. } => "psk",
                    Kind::Am { .. } => "am",
                    Kind::Baseband { .. } => "bb",
                };
                let st = Instant::now();
                s.render(&mut out, t, 2e6, 14.1e6, 1.0, 1.536e6);
                *times.entry(name).or_default() += st.elapsed().as_secs_f64();
            }
            t += 0.01;
        }
        let st = Instant::now();
        for _ in 0..50 {
            band.block(t, 20_000, 2e6, 14.1e6, 0.0, 1.536e6);
        }
        println!("{times:?} whole-blocks(0.5s) {:.3}", st.elapsed().as_secs_f64());
        let counts: Vec<_> = band
            .signals
            .iter()
            .filter(|s| (s.freq_hz - 14.1e6).abs() < 1e6)
            .map(|s| match s.kind {
                Kind::Carrier => "c",
                Kind::Keyed { .. } => "k",
                Kind::Fsk { .. } => "f",
                Kind::Psk31 { .. } => "p",
                Kind::Am { .. } => "a",
                Kind::Baseband { .. } => "b",
            })
            .collect();
        println!("{}", counts.join(""));
    }
}
