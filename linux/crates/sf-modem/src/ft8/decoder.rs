//! The FT8 decoder (a port of the Mac app's FT8Decoder). ft8_lib finds the signals and does the
//! forward error correction; this adds a sharper demodulator in front of its LDPC decoder, and the
//! measurements.
//!
//! 1. **Candidates**: ft8_lib's monitor builds a waterfall of the slot (80 ms × 3.125 Hz) and ranks
//!    up to 300 Costas sync candidates.
//! 2. **Sync**, per candidate: the slot's spectrum (one 2^18-point FFT) is cut to ±70 Hz around the
//!    candidate and inverse-transformed to a 187.5 Hz complex baseband, 30 samples per symbol, so
//!    each tone is one bin of a 30-point DFT. Coarse: the 21 Costas symbols' energy over ±53 ms and
//!    ±1.5 Hz. Fine: FT8 is phase-continuous, so the Costas symbols' amplitudes add coherently once
//!    the residual offset is removed; their coherent sum is maximised over ±2 samples and ±0.6 Hz.
//! 3. **Decode**, trying in turn until one passes ft8_lib's LDPC, CRC and unpacker: ft8_lib's own soft
//!    bits; then, for candidates whose sync is not noise-like, soft bits from the baseband's symbol
//!    DFTs taking one, two or three consecutive symbols coherently. About 92 % decode at −20 dB.
//! 4. **Measure** each decode with its known tones: start and tone-0 frequency maximise the energy of
//!    all 79 sent tones. Candidates near a decoded signal are skipped, duplicates dropped.
//! 5. **Filter** to decodes whose tone 0 lies in the band asked for.
//! 6. **SNR** in 2.5 kHz, against the noise density (a low quantile of the slot-averaged spectrum).

use super::encoder::{self, START_SECONDS, SYMBOL_SECONDS, TONE_SPACING};
use super::ffi::{self, CODEWORD_BITS, SlotAnalysis};
use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use std::f64::consts::PI;
use std::sync::Arc;

/// Which demodulation decoded a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Ft8lib,
    Single,
    Pairs,
    Triples,
}

/// One decoded FT8 transmission.
#[derive(Clone, Debug)]
pub struct Detection {
    pub message: String,
    /// Audio frequency of tone 0.
    pub frequency_hz: f64,
    /// Start relative to the nominal 0.5 s into the slot.
    pub time_offset: f64,
    /// SNR in 2.5 kHz.
    pub snr_db: f32,
    pub score: i32,
    pub method: Method,
    pub tones: [u8; 79],
}

const RATE: f64 = 12_000.0;
const SAMPLES_PER_SYMBOL: usize = 1_920;
const SYMBOLS: usize = 79;
const COSTAS: [usize; 7] = [3, 1, 4, 0, 6, 5, 2];
/// Tone of each 3-bit value (FT8's Gray code).
const GRAY: [usize; 8] = [0, 1, 3, 2, 5, 6, 4, 7];
const MAX_DECODES: usize = 100;
const MAX_CANDIDATES: i32 = 300;
const MIN_SCORE: i32 = 5;
const LDPC_ITERATIONS: i32 = 30;
/// Candidates whose Costas symbols hold less of their energy in the sync tones than this are not
/// demodulated further (noise reads 0.20; signals at −22 dB 0.27 and more).
const MIN_SYNC_QUALITY: f32 = 0.25;
/// Soft-bit scale after normalising to unit spread (tuned in the Mac app: 4.0–6.5 best).
const SOFT_BIT_SCALE: f32 = 5.0;
/// The analysed band reaches this far above the band asked for, so tone 7 of a signal at its top is in it.
const TONE_WIDTH_HZ: f64 = 8.0 * TONE_SPACING;
const NEAR_DECODE_HZ: f64 = 2.0;
const NEAR_DECODE_SECONDS: f64 = 0.12;
const SNR_MIN: f32 = -40.0;
const SNR_MAX: f32 = 50.0;

fn sync_symbols() -> impl Iterator<Item = usize> {
    (0..7).chain(36..43).chain(72..79)
}

fn sync_tone(k: usize) -> usize {
    COSTAS[k % 36]
}

/// Every message in a slot of 12 kHz audio (`samples[0]` at the slot boundary) whose tone 0 lies in
/// `band_lo..=band_hi`, in order of frequency.
pub fn decode(samples: &[f32], band_lo: f64, band_hi: f64) -> Vec<Detection> {
    if samples.is_empty() || !band_lo.is_finite() || !band_hi.is_finite() {
        return Vec::new();
    }
    let mut audio: Vec<f32> = samples.iter().take(Spectrum::LENGTH).map(|v| if v.is_finite() { *v } else { 0.0 }).collect();
    audio.shrink_to_fit();
    // ft8_lib reads FFT bin (2·bin + 1) for its top bin: stay a tone below Nyquist.
    let lo = band_lo.max(0.0);
    let hi = (band_hi + TONE_WIDTH_HZ).min(RATE / 2.0 - 2.0 * TONE_SPACING);
    if lo > band_hi || hi - lo < TONE_WIDTH_HZ {
        return Vec::new();
    }
    let Some(slot) = SlotAnalysis::new(&audio, RATE as i32, lo as f32, hi as f32, MAX_CANDIDATES, MIN_SCORE) else { return Vec::new() };
    let count = slot.candidates();
    if count == 0 {
        return Vec::new();
    }
    let mut planner = FftPlanner::<f32>::new();
    let spectrum = Spectrum::new(&audio, &mut planner);
    let mut baseband = Baseband::new(&mut planner);
    let mut found: Vec<Detection> = Vec::new();
    for index in 0..count {
        if found.len() >= MAX_DECODES {
            break;
        }
        let c = slot.candidate(index);
        let (coarse_hz, coarse_start) = (c.frequency_hz as f64, c.start_seconds as f64);
        if found.iter().any(|d| {
            (d.frequency_hz - coarse_hz).abs() < NEAR_DECODE_HZ
                && (d.time_offset + START_SECONDS - coarse_start).abs() < NEAR_DECODE_SECONDS
        }) {
            continue;
        }
        if !baseband.covers(coarse_hz) {
            baseband.load(&spectrum, coarse_hz);
        }
        let sync = baseband.sync_search(coarse_start, coarse_hz);
        let mut decoded = slot.decode(index, LDPC_ITERATIONS).map(|m| (m, Method::Ft8lib));
        if decoded.is_none() && baseband.sync_quality(sync.0, sync.1) >= MIN_SYNC_QUALITY {
            let spectra = baseband.symbol_spectra(sync.0, sync.1);
            for (method, run) in [(Method::Single, 1), (Method::Pairs, 2), (Method::Triples, 3)] {
                let soft = soft_bits(&spectra, run);
                if let Some(m) = ffi::decode_soft_bits(&soft, LDPC_ITERATIONS) {
                    decoded = Some((m, method));
                    break;
                }
            }
        }
        let Some((message, method)) = decoded else { continue };
        let text = message.text();
        if text.is_empty() || found.iter().any(|d| d.message == text) {
            continue;
        }
        let (fit_start, tone_zero_hz) = baseband.fit(&message.tones, sync.0, sync.1);
        let start = (fit_start * Baseband::DECIMATION as f64).round();
        found.push(Detection {
            message: text,
            frequency_hz: tone_zero_hz,
            time_offset: start / RATE - START_SECONDS,
            snr_db: 0.0,
            score: c.score,
            method,
            tones: message.tones,
        });
    }
    found.retain(|d| d.frequency_hz >= band_lo && d.frequency_hz <= band_hi);
    if found.is_empty() {
        return found;
    }
    let noise = bin_noise(&audio, lo, hi, &mut planner);
    for d in found.iter_mut() {
        let start = ((d.time_offset + START_SECONDS) * RATE).round() as isize;
        d.snr_db = snr(&audio, &d.tones, start, d.frequency_hz, noise);
    }
    found.sort_by(|a, b| a.frequency_hz.total_cmp(&b.frequency_hz));
    found
}

// MARK: Soft bits

/// The 79 × 8 tone amplitudes of a transmission: `[k·8 + t]` is the 30-point DFT of symbol k at tone
/// t, phase-referenced to the start.
struct SymbolSpectra {
    z: Vec<Complex32>,
}

/// 174 soft bits from the symbol spectra, taking `run` consecutive data symbols (within each half)
/// coherently.
fn soft_bits(s: &SymbolSpectra, run: usize) -> [f32; CODEWORD_BITS] {
    let mut bits = [0f32; CODEWORD_BITS];
    let mut bit = 0;
    for half in [7..36usize, 43..72] {
        let symbols: Vec<usize> = half.collect();
        let mut i = 0;
        while i < symbols.len() {
            let group = &symbols[i..(i + run).min(symbols.len())];
            let n = group.len();
            let combos = 1usize << (3 * n);
            let mut magnitude = vec![0f32; combos];
            for (v, m) in magnitude.iter_mut().enumerate() {
                let mut z = Complex32::new(0.0, 0.0);
                for (j, &k) in group.iter().enumerate() {
                    let value = (v >> (3 * (n - 1 - j))) & 7;
                    z += s.z[k * 8 + GRAY[value]];
                }
                *m = z.norm();
            }
            for b in 0..3 * n {
                let mask = 1usize << (3 * n - 1 - b);
                let (mut one, mut zero) = (0f32, 0f32);
                for (v, &m) in magnitude.iter().enumerate() {
                    if v & mask != 0 {
                        one = one.max(m);
                    } else {
                        zero = zero.max(m);
                    }
                }
                bits[bit + b] = one - zero;
            }
            bit += 3 * n;
            i += n;
        }
    }
    // Unit spread, then the decoder's scale.
    let n = bits.len() as f32;
    let mean = bits.iter().sum::<f32>() / n;
    let spread = (bits.iter().map(|b| (b - mean) * (b - mean)).sum::<f32>() / n).sqrt();
    if !(spread > 0.0 && spread.is_finite()) {
        return [0.0; CODEWORD_BITS];
    }
    let scale = SOFT_BIT_SCALE / spread;
    bits.map(|b| b * scale)
}

// MARK: Slot spectrum and baseband

/// The slot's spectrum, zero-padded to 2^18 points (0.046 Hz bins): the DFT for bins 1 ..< 2^17, bin 0
/// zeroed.
struct Spectrum {
    z: Vec<Complex32>,
}

impl Spectrum {
    const LENGTH: usize = 1 << 18;
    const BIN_HZ: f64 = RATE / Self::LENGTH as f64;

    fn new(audio: &[f32], planner: &mut FftPlanner<f32>) -> Self {
        let mut buf: Vec<Complex32> = (0..Self::LENGTH).map(|i| Complex32::new(*audio.get(i).unwrap_or(&0.0), 0.0)).collect();
        planner.plan_fft_forward(Self::LENGTH).process(&mut buf);
        buf.truncate(Self::LENGTH / 2);
        buf[0] = Complex32::new(0.0, 0.0);
        Self { z: buf }
    }
}

/// 187.5 Hz complex baseband of the slot around one candidate: sample m is audio sample 64·m,
/// shifted down by `centre_hz` (a spectrum bin, near the candidate's tone 3.5). Reused across
/// candidates.
struct Baseband {
    centre_hz: f64,
    z: Vec<Complex32>,
    shifted: Vec<Complex32>,
    /// e^(−2πi·t·j/30): `[t·30 + j]`.
    dft: Vec<Complex32>,
    inverse: Arc<dyn Fft<f32>>,
}

impl Baseband {
    const LENGTH: usize = 1 << 12;
    const DECIMATION: usize = Spectrum::LENGTH / Self::LENGTH;
    const RATE: f64 = RATE / Self::DECIMATION as f64;
    const SYMBOL_LENGTH: usize = 30;
    const FLAT_HZ: f64 = 40.0;
    const EDGE_HZ: f64 = 70.0;
    const REUSE_HZ: f64 = 6.0;
    const COARSE_STARTS: isize = 10;
    const COARSE_STEPS: i32 = 3;
    const COARSE_STEP_HZ: f64 = 0.5;
    const FINE_STARTS: isize = 2;
    const FINE_STEPS: i32 = 30;
    const FINE_STEP_HZ: f64 = 0.02;

    fn new(planner: &mut FftPlanner<f32>) -> Self {
        let len = Self::SYMBOL_LENGTH;
        let mut dft = vec![Complex32::new(0.0, 0.0); 8 * len];
        for t in 0..8 {
            for j in 0..len {
                let a = -2.0 * PI * (t * j) as f64 / len as f64;
                dft[t * len + j] = Complex32::new(a.cos() as f32, a.sin() as f32);
            }
        }
        Self {
            centre_hz: f64::NEG_INFINITY,
            z: vec![Complex32::new(0.0, 0.0); Self::LENGTH],
            shifted: vec![Complex32::new(0.0, 0.0); Self::LENGTH],
            dft,
            inverse: planner.plan_fft_inverse(Self::LENGTH),
        }
    }

    fn covers(&self, tone_zero_hz: f64) -> bool {
        (tone_zero_hz + 3.5 * TONE_SPACING - self.centre_hz).abs() <= Self::REUSE_HZ
    }

    /// Cuts the spectrum to ±70 Hz (raised-cosine edges from ±40 Hz) around tone 3.5 and
    /// inverse-transforms it.
    fn load(&mut self, s: &Spectrum, tone_zero_hz: f64) {
        let n = Self::LENGTH as isize;
        let centre_bin = ((tone_zero_hz + 3.5 * TONE_SPACING) / Spectrum::BIN_HZ).round() as isize;
        self.centre_hz = centre_bin as f64 * Spectrum::BIN_HZ;
        let edge = (Self::EDGE_HZ / Spectrum::BIN_HZ) as isize;
        let flat = Self::FLAT_HZ / Spectrum::BIN_HZ;
        self.z.fill(Complex32::new(0.0, 0.0));
        for j in -edge..=edge {
            let k = centre_bin + j;
            if k <= 0 || k as usize >= s.z.len() {
                continue;
            }
            let d = j.unsigned_abs() as f64;
            let w = if d <= flat { 1.0 } else { (0.5 * (1.0 + (PI * (d - flat) / (edge as f64 - flat)).cos())) as f32 };
            self.z[((j + n) % n) as usize] = s.z[k as usize] * w;
        }
        self.inverse.process(&mut self.z);
    }

    /// The DFTs of symbol k (samples `start + 30k …`) at `tones`, after shifting the baseband by
    /// −`offset_hz`, phase-referenced to `start`. Samples outside the baseband count as zero.
    fn symbol(&self, k: usize, start: isize, offset_hz: f64, tones: std::ops::Range<usize>, out: &mut [Complex32]) {
        let len = Self::SYMBOL_LENGTH as isize;
        let w = -2.0 * PI * offset_hz / Self::RATE;
        let base = start + k as isize * len;
        for t in tones.clone() {
            out[t] = Complex32::new(0.0, 0.0);
        }
        let lo = (-base).max(0);
        let hi = len.min(Self::LENGTH as isize - base);
        if lo >= hi {
            return;
        }
        let step = Complex32::new(w.cos() as f32, w.sin() as f32);
        let p0 = w * (k as isize * len + lo) as f64;
        let mut p = Complex32::new(p0.cos() as f32, p0.sin() as f32);
        for j in lo..hi {
            let y = self.z[(base + j) as usize] * p;
            for t in tones.clone() {
                out[t] += y * self.dft[t * Self::SYMBOL_LENGTH + j as usize];
            }
            p *= step;
        }
    }

    fn tone(&self, k: usize, t: usize, start: isize, offset_hz: f64) -> Complex32 {
        let mut out = [Complex32::new(0.0, 0.0); 8];
        self.symbol(k, start, offset_hz, t..t + 1, &mut out);
        out[t]
    }

    fn energy(&self, start: isize, offset_hz: f64, tones: &[u8]) -> f32 {
        tones.iter().enumerate().map(|(k, &t)| self.tone(k, t as usize, start, offset_hz).norm_sqr()).sum()
    }

    /// Fills `shifted` with the baseband times e^(−2πi·offset·m/rate) (exact phasor every 64 samples).
    fn shift(&mut self, offset_hz: f64) {
        let w = -2.0 * PI * offset_hz / Self::RATE;
        let step = Complex32::new(w.cos() as f32, w.sin() as f32);
        let mut m = 0;
        while m < Self::LENGTH {
            let mut p = Complex32::new((w * m as f64).cos() as f32, (w * m as f64).sin() as f32);
            for j in m..(m + 64).min(Self::LENGTH) {
                self.shifted[j] = self.z[j] * p;
                p *= step;
            }
            m += 64;
        }
    }

    /// The best Costas sync near a candidate: (start in baseband samples, tone-0 offset from the centre).
    fn sync_search(&mut self, start: f64, tone_zero_hz: f64) -> (isize, f64) {
        let origin = (start * Self::RATE).round() as isize;
        let coarse_offset = tone_zero_hz - self.centre_hz;
        let mut best = (origin, coarse_offset);
        let mut best_energy = -1.0f32;
        let len = Self::SYMBOL_LENGTH as isize;
        let n = Self::LENGTH as isize;
        for step in -Self::COARSE_STEPS..=Self::COARSE_STEPS {
            let offset = coarse_offset + Self::COARSE_STEP_HZ * step as f64;
            self.shift(offset);
            for s in origin - Self::COARSE_STARTS..=origin + Self::COARSE_STARTS {
                let mut e = 0.0f32;
                for k in sync_symbols() {
                    let t = sync_tone(k);
                    let base = s + k as isize * len;
                    let lo = (-base).max(0);
                    let hi = len.min(n - base);
                    if lo >= hi {
                        continue;
                    }
                    let mut acc = Complex32::new(0.0, 0.0);
                    for j in lo..hi {
                        acc += self.shifted[(base + j) as usize] * self.dft[t * Self::SYMBOL_LENGTH + j as usize];
                    }
                    e += acc.norm_sqr();
                }
                if e > best_energy {
                    best_energy = e;
                    best = (s, offset);
                }
            }
        }
        // Coherent fine search.
        let coarse = best;
        let mut best_coherent = -1.0f32;
        let syms: Vec<usize> = sync_symbols().collect();
        let mut c = vec![Complex32::new(0.0, 0.0); syms.len()];
        for s in coarse.0 - Self::FINE_STARTS..=coarse.0 + Self::FINE_STARTS {
            for (i, &k) in syms.iter().enumerate() {
                c[i] = self.tone(k, sync_tone(k), s, coarse.1);
            }
            for step in -Self::FINE_STEPS..=Self::FINE_STEPS {
                let d = Self::FINE_STEP_HZ * step as f64;
                let mut acc = Complex32::new(0.0, 0.0);
                for (i, &k) in syms.iter().enumerate() {
                    let a = -2.0 * PI * d * SYMBOL_SECONDS * k as f64;
                    acc += c[i] * Complex32::new(a.cos() as f32, a.sin() as f32);
                }
                let e = acc.norm_sqr();
                if e > best_coherent {
                    best_coherent = e;
                    best = (s, coarse.1 + d);
                }
            }
        }
        best
    }

    /// The share of the Costas symbols' energy (over all eight tones) in their sync tones.
    fn sync_quality(&self, start: isize, offset_hz: f64) -> f32 {
        let mut out = [Complex32::new(0.0, 0.0); 8];
        let (mut sync, mut total) = (0.0f32, 0.0f32);
        for k in sync_symbols() {
            self.symbol(k, start, offset_hz, 0..8, &mut out);
            total += out.iter().map(|z| z.norm_sqr()).sum::<f32>();
            sync += out[sync_tone(k)].norm_sqr();
        }
        if total > 0.0 { sync / total } else { 0.0 }
    }

    fn symbol_spectra(&self, start: isize, offset_hz: f64) -> SymbolSpectra {
        let mut z = vec![Complex32::new(0.0, 0.0); SYMBOLS * 8];
        for k in 0..SYMBOLS {
            self.symbol(k, start, offset_hz, 0..8, &mut z[8 * k..8 * k + 8]);
        }
        SymbolSpectra { z }
    }

    /// The alignment of a decoded transmission: start (fractional baseband samples) and tone-0 frequency.
    fn fit(&self, tones: &[u8; 79], start: isize, offset_hz: f64) -> (f64, f64) {
        let mut best = (start, offset_hz);
        let mut best_energy = self.energy(start, offset_hz, tones);
        for s in start - 2..=start + 2 {
            for step in -12..=12 {
                let f = offset_hz + 0.025 * step as f64;
                let v = self.energy(s, f, tones);
                if v > best_energy {
                    best_energy = v;
                    best = (s, f);
                }
            }
        }
        let before = self.energy(best.0 - 1, best.1, tones);
        let after = self.energy(best.0 + 1, best.1, tones);
        let curvature = before - 2.0 * best_energy + after;
        let shift = if curvature < 0.0 { (0.5 * (before - after) / curvature).clamp(-0.5, 0.5) as f64 } else { 0.0 };
        (best.0 as f64 + shift, self.centre_hz + best.1)
    }
}

// MARK: SNR

/// Σ over the symbols of |DFT|² of each 1920-sample symbol at its tone (samples outside count as zero).
fn tone_energy(x: &[f32], tones: &[u8], start: isize, hz: f64) -> f64 {
    let n = SAMPLES_PER_SYMBOL as isize;
    let mut total = 0.0;
    for (k, &tone) in tones.iter().enumerate() {
        let base = start + k as isize * n;
        let lo = (-base).max(0);
        let hi = n.min(x.len() as isize - base);
        if lo >= hi {
            continue;
        }
        let w = -2.0 * PI * (hz + TONE_SPACING * tone as f64) / RATE;
        let step = Complex32::new(w.cos() as f32, w.sin() as f32);
        let mut p = Complex32::new((w * lo as f64).cos() as f32, (w * lo as f64).sin() as f32);
        let mut acc = Complex32::new(0.0, 0.0);
        for j in lo..hi {
            acc += p * x[(base + j) as usize];
            p *= step;
        }
        total += acc.norm_sqr() as f64;
    }
    total
}

/// Expected |DFT|² of the noise in a 1920-sample symbol DFT, from the 25 % quantile of the slot-averaged
/// 2048-point Hann spectrum over the band (at least 16 bins), scaled to the mean.
fn bin_noise(audio: &[f32], lo_hz: f64, hi_hz: f64, planner: &mut FftPlanner<f32>) -> f64 {
    let size = 2048;
    let half = size / 2;
    let frames = audio.len() / size;
    if frames == 0 {
        return 0.0;
    }
    let fft = planner.plan_fft_forward(size);
    let window: Vec<f32> = (0..size).map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / size as f64).cos()) as f32).collect();
    let window_power: f64 = window.iter().map(|w| (*w as f64).powi(2)).sum();
    let mut average = vec![0.0f64; half];
    let mut buf = vec![Complex32::new(0.0, 0.0); size];
    for f in 0..frames {
        for j in 0..size {
            buf[j] = Complex32::new(audio[f * size + j] * window[j], 0.0);
        }
        fft.process(&mut buf);
        for k in 1..half {
            average[k] += buf[k].norm_sqr() as f64;
        }
    }
    let bin_hz = RATE / size as f64;
    let mut lo = ((lo_hz / bin_hz).ceil() as usize).max(1);
    let mut hi = ((hi_hz / bin_hz).floor() as usize).min(half - 1);
    while hi + 1 < lo + 16 && (lo > 1 || hi < half - 1) {
        lo = (lo - 1).max(1);
        hi = (hi + 1).min(half - 1);
    }
    if lo > hi {
        return 0.0;
    }
    let mut values: Vec<f64> = average[lo..=hi].iter().map(|v| v / frames as f64).collect();
    values.sort_by(|a, b| a.total_cmp(b));
    let quantile = values[values.len() / 4];
    // The 25 % point of a mean of `frames` unit exponentials ≈ 1 − 0.674/√frames.
    let mean = quantile / (1.0 - 0.674 / (frames as f64).sqrt()).max(0.1);
    SAMPLES_PER_SYMBOL as f64 * mean / window_power
}

/// SNR in 2.5 kHz of the transmission at `start`, `hz`.
fn snr(audio: &[f32], tones: &[u8; 79], start: isize, hz: f64, bin_noise: f64) -> f32 {
    let n = SAMPLES_PER_SYMBOL as f64;
    let measured = tone_energy(audio, tones, start, hz);
    // The share of a unit sine's energy that the symbol DFTs capture of clean GFSK.
    let clean = encoder::waveform(tones, hz, RATE);
    let captured = tone_energy(&clean, tones, 0, hz);
    let share = captured / (tones.len() as f64 * n * n / 4.0);
    if bin_noise <= 0.0 || share <= 0.0 {
        return SNR_MAX;
    }
    let per_symbol = measured / tones.len() as f64;
    let excess = (per_symbol - bin_noise).max(bin_noise * 1e-4);
    let signal_power = 2.0 * excess / (n * n) / share;
    let noise_in_2500 = bin_noise / n / (RATE / 2.0) * 2_500.0;
    ((10.0 * (signal_power / noise_in_2500).log10()) as f32).clamp(SNR_MIN, SNR_MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signals::awgn;

    const AMPLITUDE: f32 = 0.5;
    const POWER: f64 = (AMPLITUDE * AMPLITUDE) as f64 / 2.0;

    fn ft8(message: &str, hz: f64) -> Vec<f32> {
        encoder::audio(message, hz, RATE, AMPLITUDE).unwrap()
    }

    fn sum(signals: &[Vec<f32>]) -> Vec<f32> {
        let mut out = signals[0].clone();
        for s in &signals[1..] {
            for (o, v) in out.iter_mut().zip(s) {
                *o += v;
            }
        }
        out
    }

    fn shifted(x: &[f32], seconds: f64) -> Vec<f32> {
        let d = (seconds * RATE).round() as isize;
        (0..x.len() as isize).map(|i| if i - d >= 0 && ((i - d) as usize) < x.len() { x[(i - d) as usize] } else { 0.0 }).collect()
    }

    const MESSAGES: [&str; 8] = [
        "CQ W1AW FN31",
        "CQ K1ABC FN42",
        "G3PLX W1AW -12",
        "W1AW G3PLX R-08",
        "OH2XX K1ABC RR73",
        "CQ DX JA1XYZ PM95",
        "K1ABC OH2XX KP20",
        "VK2ABC ZL1XY 73",
    ];

    #[test]
    fn encoder_layout_and_tones() {
        let audio = ft8("CQ W1AW FN31", 1_000.0);
        assert_eq!(audio.len(), 15 * 12_000);
        assert!(audio[..6_000].iter().all(|v| *v == 0.0));
        assert!(audio[6_000 + 79 * 1_920..].iter().all(|v| *v == 0.0));
        let body = &audio[6_000 + 1_920..6_000 + 78 * 1_920];
        let power: f64 = body.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / body.len() as f64;
        assert!((power - POWER).abs() < 0.002, "constant envelope: {power}");
        assert!(encoder::audio("THIS IS NOT A VALID FT8 MESSAGE AT ALL", 1_000.0, RATE, 0.5).is_none());
        let tones = encoder::tones("cq w1aw fn31").unwrap();
        assert_eq!(Some(tones), encoder::tones("CQ W1AW FN31"));
        let costas: Vec<u8> = COSTAS.iter().map(|t| *t as u8).collect();
        assert_eq!(&tones[0..7], &costas[..]);
        assert_eq!(&tones[36..43], &costas[..]);
        assert_eq!(&tones[72..79], &costas[..]);
    }

    #[test]
    fn round_trip_clean() {
        let d = decode(&ft8("CQ W1AW FN31", 1_200.0), 200.0, 3_300.0);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].message, "CQ W1AW FN31");
        assert!((d[0].frequency_hz - 1_200.0).abs() <= 3.0, "{} Hz", d[0].frequency_hz);
        assert!(d[0].time_offset.abs() < 0.02, "dt {}", d[0].time_offset);
    }

    #[test]
    fn six_signals_in_one_slot() {
        let sent: Vec<(&str, f64)> = MESSAGES[..6].iter().enumerate().map(|(i, m)| (*m, 500.0 + 400.0 * i as f64 + 13.0)).collect();
        let audio = sum(&sent.iter().map(|(m, hz)| ft8(m, *hz)).collect::<Vec<_>>());
        let d = decode(&audio, 200.0, 3_300.0);
        assert_eq!(d.len(), 6);
        for (m, hz) in &sent {
            assert!(d.iter().any(|x| x.message == *m && (x.frequency_hz - hz).abs() <= 3.0), "{m}");
        }
    }

    #[test]
    fn snr_reads_true() {
        for snr_db in [-10.0, -15.0] {
            let audio = awgn(&ft8("CQ W1AW FN31", 1_000.0), snr_db, RATE, 42, Some(POWER));
            let d = decode(&audio, 200.0, 3_300.0);
            assert_eq!(d.len(), 1, "{snr_db} dB");
            assert!((d[0].snr_db as f64 - snr_db).abs() < 1.5, "reads {} at {snr_db}", d[0].snr_db);
        }
    }

    /// The Mac app's weak-signal trial: most of 20 decode at −20 dB, and nothing wrong ever does.
    #[test]
    fn minus_20_db() {
        let results: Vec<i32> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..20)
                .map(|i| {
                    scope.spawn(move || {
                        let message = MESSAGES[i % MESSAGES.len()];
                        let hz = 400.0 + ((i * 383) % 2_500) as f64 + 0.7;
                        let dt = -0.3 + ((i * 7) % 8) as f64 / 10.0;
                        let audio = awgn(&shifted(&ft8(message, hz), dt), -20.0, RATE, 9_000 + i as u64, Some(POWER));
                        let d = decode(&audio, 200.0, 3_300.0);
                        if d.iter().any(|x| x.message != message || (x.frequency_hz - hz).abs() > 3.0) { -1 } else { d.len().min(1) as i32 }
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let decoded = results.iter().filter(|r| **r == 1).count();
        assert!(!results.contains(&-1), "a wrong decode: {results:?}");
        assert!(decoded >= 16, "{decoded}/20 at −20 dB");
    }

    #[test]
    fn band_filter() {
        let audio = sum(&[ft8("CQ W1AW FN31", 800.0), ft8("CQ K1ABC FN42", 2_000.0)]);
        let names = |lo: f64, hi: f64| decode(&audio, lo, hi).into_iter().map(|d| d.message).collect::<Vec<_>>();
        assert_eq!(names(300.0, 1_500.0), ["CQ W1AW FN31"]);
        assert_eq!(names(1_500.0, 3_300.0), ["CQ K1ABC FN42"]);
        assert!(names(900.0, 1_900.0).is_empty());
        assert_eq!(names(790.0, 810.0), ["CQ W1AW FN31"]);
    }

    #[test]
    fn noise_decodes_nothing() {
        let n = crate::signals::noise(15.0, 0.05, 7, RATE);
        assert!(decode(&n, 200.0, 3_300.0).is_empty());
    }
}
