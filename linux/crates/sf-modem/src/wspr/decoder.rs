//! The WSPR demodulator (a port of the Mac app's). The slot is searched in windows at most 300 Hz
//! wide across the band, each decoded on its own; a message found in two is kept once.
//!
//! Per window and pass:
//! 1. **Downconvert** to a 375 Hz complex baseband (×8 then ×4 decimation): one symbol is 256
//!    samples and the tone spacing one bin of a 256-point DFT.
//! 2. **Spectrogram:** one-symbol frames at a quarter-symbol hop, zero-padded to 512-point FFTs. The
//!    noise floor is the median of the slot-averaged spectrum.
//! 3. **Candidates:** local maxima of a centre's four tone bins in the averaged spectrum, above an
//!    estimated −33 dB; at most 40.
//! 4. **Coarse sync** on the spectrogram (start −1…+3 s, centre ±1.5 Hz, drift ±2 Hz), maximising
//!    the normalised correlation of tone powers with the sync vector.
//! 5. **Fine sync** on the baseband: coordinate ascent over start, frequency and drift.
//! 6. **Soft bits:** the sync bit fixes which two tones a symbol can be; the metric is the
//!    non-coherent LLR between those two. Fano gets a metric table matched to the LLRs' spread. A
//!    failure with a convincing sync is retried at four nearby alignments.
//! 7. **Validate** (a plausible Type 1 message whose re-encoding agrees with the hard decisions).
//! 8. **SNR** in 2.5 kHz.
//! 9. **Subtract** each decoded signal and run another pass (up to three).

use super::codec::{self, SYMBOL_COUNT, SYNC};
use super::fano;
use rustfft::FftPlanner;
use rustfft::num_complex::Complex32;
use std::f64::consts::PI;

#[derive(Clone, Debug, PartialEq)]
pub struct Detection {
    pub call: String,
    pub grid: String,
    pub power_dbm: i32,
    /// Audio frequency of the centre at mid-transmission.
    pub frequency_hz: f64,
    pub drift_hz: f64,
    /// Start relative to the nominal 1 s.
    pub time_offset: f64,
    pub snr_db: f32,
    pub sync: f32,
    pub bit_errors: usize,
    pub pass: usize,
}

impl Detection {
    pub fn message(&self) -> String {
        format!("{} {} {}", self.call, self.grid, self.power_dbm)
    }
}

const INPUT_RATE: f64 = 12_000.0;
const BASEBAND_RATE: f64 = 375.0;
const SEARCH_HALF_WIDTH_HZ: f64 = 150.0;
const SYMBOL_LENGTH: usize = 256;
const HOP: usize = 64;
const FFT_LENGTH: usize = 512;
const TONE_SPACING: f64 = BASEBAND_RATE / SYMBOL_LENGTH as f64;
const BIN_HZ: f64 = BASEBAND_RATE / FFT_LENGTH as f64;
const SLOT_LENGTH: usize = (120.0 * BASEBAND_RATE) as usize;
const NOMINAL_START: f64 = 1.0;
const TIME_OFFSET_MIN: f64 = -1.0;
const TIME_OFFSET_MAX: f64 = 3.0;
const MAX_DRIFT_HZ: f64 = 2.0;
const DRIFT_STEP_HZ: f64 = 0.5;
const CANDIDATE_SNR_DB: f64 = -33.0;
const MAX_CANDIDATES: usize = 40;
const MAX_PASSES: usize = 3;
const MIN_SYNC: f32 = 0.2;
const MAX_BIT_ERRORS: usize = 44;
const FANO_CYCLES: usize = 30_000;
const RETRY_SYNC: f32 = 0.25;
const RETRY_START: isize = 8;
const RETRY_HZ: f64 = 0.08;

fn snr_bandwidth_db() -> f64 {
    10.0 * (2_500.0 / TONE_SPACING).log10()
}

type Baseband = Vec<Complex32>;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Alignment {
    start: isize,
    frequency: f64,
    drift: f64,
}

/// Every Type 1 message in a slot of 12 kHz audio whose centre lies in `band_lo..=band_hi`.
pub fn decode(samples: &[f32], band_lo: f64, band_hi: f64) -> Vec<Detection> {
    if samples.is_empty() {
        return Vec::new();
    }
    let mut planner = FftPlanner::<f32>::new();
    let mut found: Vec<Detection> = Vec::new();
    for (centre, half) in search_windows(band_lo, band_hi) {
        for d in decode_window(samples, centre, half, &mut planner) {
            if !found.iter().any(|f| f.message() == d.message()) {
                found.push(d);
            }
        }
    }
    found.sort_by(|a, b| a.frequency_hz.total_cmp(&b.frequency_hz));
    found
}

/// The band split into equal windows at most 300 Hz wide (the baseband is flat to ±160 Hz).
fn search_windows(band_lo: f64, band_hi: f64) -> Vec<(f64, f64)> {
    let lo = band_lo.max(0.0);
    let hi = band_hi.min(INPUT_RATE / 2.0 - 2.0 * SEARCH_HALF_WIDTH_HZ);
    if hi - lo < 12.0 {
        return Vec::new();
    }
    let count = ((hi - lo) / (2.0 * SEARCH_HALF_WIDTH_HZ)).ceil() as usize;
    let width = (hi - lo) / count as f64;
    (0..count).map(|i| (lo + width * (i as f64 + 0.5), width / 2.0)).collect()
}

fn decode_window(audio: &[f32], centre_hz: f64, half_width: f64, planner: &mut FftPlanner<f32>) -> Vec<Detection> {
    let mut baseband = downconvert(audio, centre_hz);
    let (band_lo, band_hi) = (-half_width, half_width);
    // Candidates a tone past the edges, so a signal on the edge between windows peaks in one.
    let (search_lo, search_hi) = (-half_width - TONE_SPACING, half_width + TONE_SPACING);
    let mut found: Vec<Detection> = Vec::new();
    for pass in 0..MAX_PASSES {
        let spectrogram = Spectrogram::new(&baseband, planner);
        let Some(floor) = spectrogram.noise_floor(band_lo, band_hi) else { break };
        let mut fresh: Vec<(Detection, Alignment)> = Vec::new();
        for bin in spectrogram.candidates(search_lo, search_hi, floor) {
            let fine = fine_sync(&baseband, coarse_sync(&spectrogram, bin));
            if fine.frequency.abs() > search_hi + TONE_SPACING {
                continue;
            }
            let Some((mut d, a)) = decode_near(&baseband, fine, floor) else { continue };
            d.pass = pass;
            d.frequency_hz += centre_hz;
            if found.iter().any(|f| f.message() == d.message()) || fresh.iter().any(|f| f.0.message() == d.message()) {
                continue;
            }
            fresh.push((d, a));
        }
        if fresh.is_empty() {
            break;
        }
        for (d, a) in fresh {
            subtract(&d, a, &mut baseband);
            found.push(d);
        }
    }
    found
}

fn decode_near(z: &Baseband, fine: Alignment, floor: f32) -> Option<(Detection, Alignment)> {
    let p = tone_powers(z, fine);
    let mut attempts = vec![fine];
    if sync_score(&p) >= RETRY_SYNC {
        attempts.extend([
            Alignment { start: fine.start - RETRY_START, ..fine },
            Alignment { start: fine.start + RETRY_START, ..fine },
            Alignment { frequency: fine.frequency - RETRY_HZ, ..fine },
            Alignment { frequency: fine.frequency + RETRY_HZ, ..fine },
        ]);
    }
    attempts.into_iter().find_map(|a| demodulate(z, a, floor).map(|d| (d, a)))
}

// MARK: Downconversion

/// Mixes 12 kHz audio down by `centre_hz` and decimates to one slot of 375 Hz complex baseband.
/// Baseband sample m is centred on audio sample 32m; a real tone of amplitude A reads A/2.
fn downconvert(audio: &[f32], centre_hz: f64) -> Baseband {
    let taps1 = sf_dsp::rx::fir::lowpass(65, 720.0 / INPUT_RATE);
    let taps2 = sf_dsp::rx::fir::lowpass(181, 190.0 / (INPUT_RATE / 8.0));
    let (t1, t2) = (taps1.len(), taps2.len());
    let delay = (t1 - 1) / 2 + (t2 - 1) / 2 * 8;
    let m2 = SLOT_LENGTH;
    let m1 = (m2 - 1) * 4 + t2;
    let n = (m1 - 1) * 8 + t1;
    let copy = audio.len().min(n - delay);
    let mut x = vec![Complex32::new(0.0, 0.0); n];
    let w = -2.0 * PI * centre_hz / INPUT_RATE;
    let mut m = 0;
    while m < copy {
        let mut p = Complex32::new((w * m as f64).cos() as f32, (w * m as f64).sin() as f32);
        let step = Complex32::new(w.cos() as f32, w.sin() as f32);
        for j in m..(m + 64).min(copy) {
            x[delay + j] = p * audio[j];
            p *= step;
        }
        m += 64;
    }
    let desamp = |input: &[Complex32], factor: usize, taps: &[f32], count: usize| -> Vec<Complex32> {
        (0..count)
            .map(|i| {
                let base = i * factor;
                let mut acc = Complex32::new(0.0, 0.0);
                for (p, h) in taps.iter().enumerate() {
                    acc += input[base + p] * *h;
                }
                acc
            })
            .collect()
    };
    let y1 = desamp(&x, 8, &taps1, m1);
    desamp(&y1, 4, &taps2, m2)
}

// MARK: Spectrogram and candidates

struct Spectrogram {
    power: Vec<f32>,
    frames: usize,
}

impl Spectrogram {
    const BINS: usize = FFT_LENGTH;
    const CENTRE: isize = (FFT_LENGTH / 2) as isize;

    fn new(z: &Baseband, planner: &mut FftPlanner<f32>) -> Self {
        let fft = planner.plan_fft_forward(FFT_LENGTH);
        let frames = (z.len() - SYMBOL_LENGTH) / HOP + 1;
        let mut power = vec![0f32; frames * FFT_LENGTH];
        let mut buf = vec![Complex32::new(0.0, 0.0); FFT_LENGTH];
        let half = FFT_LENGTH / 2;
        for t in 0..frames {
            let start = t * HOP;
            buf[..SYMBOL_LENGTH].copy_from_slice(&z[start..start + SYMBOL_LENGTH]);
            buf[SYMBOL_LENGTH..].fill(Complex32::new(0.0, 0.0));
            fft.process(&mut buf);
            let row = t * FFT_LENGTH;
            for k in 0..half {
                power[row + half + k] = buf[k].norm_sqr();
                power[row + k] = buf[half + k].norm_sqr();
            }
        }
        Self { power, frames }
    }

    fn offset(bin: isize) -> f64 {
        (bin - Self::CENTRE) as f64 * BIN_HZ
    }

    fn average(&self) -> Vec<f32> {
        let mut avg = vec![0f32; Self::BINS];
        for t in 0..self.frames {
            for (a, p) in avg.iter_mut().zip(&self.power[t * Self::BINS..(t + 1) * Self::BINS]) {
                *a += p;
            }
        }
        let k = 1.0 / self.frames as f32;
        avg.iter().map(|v| v * k).collect()
    }

    fn bins(lo: f64, hi: f64) -> std::ops::RangeInclusive<isize> {
        ((lo / BIN_HZ).ceil() as isize + Self::CENTRE)..=((hi / BIN_HZ).floor() as isize + Self::CENTRE)
    }

    fn noise_floor(&self, lo: f64, hi: f64) -> Option<f32> {
        let range = Self::bins(lo, hi);
        if range.clone().count() < 16 || self.frames == 0 {
            return None;
        }
        let avg = self.average();
        let mut values: Vec<f32> = range.map(|b| avg[b as usize]).collect();
        values.sort_by(|a, b| a.total_cmp(b));
        let median = values[values.len() / 2];
        (median > 0.0 && median.is_finite()).then_some(median)
    }

    fn candidates(&self, lo: f64, hi: f64, floor: f32) -> Vec<isize> {
        let avg = self.average();
        let range = Self::bins(lo, hi);
        let mut tones = vec![0f32; Self::BINS];
        for b in range.start() - 2..=range.end() + 2 {
            if b >= 3 && (b as usize) + 3 < Self::BINS {
                let b = b as usize;
                tones[b] = avg[b - 3] + avg[b - 1] + avg[b + 1] + avg[b + 3];
            }
        }
        let min_excess = 10f64.powf((CANDIDATE_SNR_DB + snr_bandwidth_db()) / 10.0) as f32;
        let mut found: Vec<(isize, f32)> = Vec::new();
        for b in range {
            if b < 2 || b as usize + 2 >= Self::BINS {
                continue;
            }
            let p = tones[b as usize];
            if (p - 4.0 * floor) / floor < min_excess {
                continue;
            }
            if (1..=2).all(|d| p > tones[(b - d) as usize] && p >= tones[(b + d) as usize]) {
                found.push((b, p));
            }
        }
        found.sort_by(|a, b| b.1.total_cmp(&a.1));
        found.into_iter().take(MAX_CANDIDATES).map(|f| f.0).collect()
    }
}

fn coarse_sync(s: &Spectrogram, bin: isize) -> Alignment {
    let bins = Spectrogram::BINS as isize;
    let last_frame = s.frames as isize - 1 - 4 * (SYMBOL_COUNT as isize - 1);
    let first_start = ((NOMINAL_START + TIME_OFFSET_MIN) * BASEBAND_RATE / HOP as f64).floor() as isize;
    let last_start = last_frame.min(((NOMINAL_START + TIME_OFFSET_MAX) * BASEBAND_RATE / HOP as f64).ceil() as isize);
    let mut best = Alignment { start: first_start.max(0) * HOP as isize, frequency: Spectrogram::offset(bin), drift: 0.0 };
    if last_start < first_start.max(0) {
        return best;
    }
    let mut best_score = f32::NEG_INFINITY;
    let drift_steps = (MAX_DRIFT_HZ / DRIFT_STEP_HZ).round() as i32;
    let p = &s.power;
    for di in -drift_steps..=drift_steps {
        let drift = di as f64 * DRIFT_STEP_HZ;
        let shift: Vec<isize> = (0..SYMBOL_COUNT).map(|k| (drift * (k as f64 - 80.5) / 161.0 / BIN_HZ).round() as isize).collect();
        for b in bin - 2..=bin + 2 {
            for t in first_start.max(0)..=last_start {
                let (mut num, mut den) = (0f32, 0f32);
                let mut ok = true;
                for k in 0..SYMBOL_COUNT {
                    let col = b + shift[k];
                    if col < 3 || col + 3 >= bins {
                        ok = false;
                        break;
                    }
                    let at = ((t + 4 * k as isize) * bins + col) as usize;
                    let (p0, p1, p2, p3) = (p[at - 3], p[at - 1], p[at + 1], p[at + 3]);
                    let d = (p1 + p3) - (p0 + p2);
                    num += if SYNC[k] == 1 { d } else { -d };
                    den += p0 + p1 + p2 + p3;
                }
                if !ok {
                    continue;
                }
                let score = if den > 0.0 { num / den } else { 0.0 };
                if score > best_score {
                    best_score = score;
                    best = Alignment { start: t * HOP as isize, frequency: Spectrogram::offset(b), drift };
                }
            }
        }
    }
    best
}

// MARK: Fine sync and demodulation

fn centre(a: Alignment, k: usize) -> f64 {
    a.frequency + a.drift * (k as f64 - 80.5) / 161.0
}

/// The four tones' DFTs of every symbol at `a`: `[k·4 + s]`.
fn tone_spectra(z: &Baseband, a: Alignment) -> Vec<Complex32> {
    let n = SYMBOL_LENGTH as isize;
    let count = z.len() as isize;
    let mut out = vec![Complex32::new(0.0, 0.0); 4 * SYMBOL_COUNT];
    // Tone s relative to tone 0: e^(−2πi·s·j/256).
    for k in 0..SYMBOL_COUNT {
        let f0 = centre(a, k) - 1.5 * TONE_SPACING;
        let w = -2.0 * PI * f0 / BASEBAND_RATE;
        let base = a.start + k as isize * n;
        let lo = (-base).max(0);
        let hi = n.min(count - base);
        if lo >= hi {
            continue;
        }
        let step = Complex32::new(w.cos() as f32, w.sin() as f32);
        let mut p = Complex32::new((w * lo as f64).cos() as f32, (w * lo as f64).sin() as f32);
        let mut x = [Complex32::new(0.0, 0.0); 4];
        // Tone steps: e^(−2πi·s/256), advanced per sample.
        let ts = [Complex32::new(1.0, 0.0), cis(-2.0 * PI / 256.0), cis(-4.0 * PI / 256.0), cis(-6.0 * PI / 256.0)];
        let mut tp = [
            Complex32::new(1.0, 0.0),
            cis(-2.0 * PI * lo as f64 / 256.0),
            cis(-4.0 * PI * lo as f64 / 256.0),
            cis(-6.0 * PI * lo as f64 / 256.0),
        ];
        for j in lo..hi {
            let y = z[(base + j) as usize] * p;
            for s in 0..4 {
                x[s] += y * tp[s];
                tp[s] *= ts[s];
            }
            p *= step;
        }
        out[4 * k..4 * k + 4].copy_from_slice(&x);
    }
    out
}

fn cis(a: f64) -> Complex32 {
    Complex32::new(a.cos() as f32, a.sin() as f32)
}

fn tone_powers(z: &Baseband, a: Alignment) -> Vec<f32> {
    tone_spectra(z, a).iter().map(|c| c.norm_sqr()).collect()
}

fn sync_score(p: &[f32]) -> f32 {
    let (mut num, mut den) = (0f32, 0f32);
    for k in 0..SYMBOL_COUNT {
        let (p0, p1, p2, p3) = (p[4 * k], p[4 * k + 1], p[4 * k + 2], p[4 * k + 3]);
        let d = (p1 + p3) - (p0 + p2);
        num += if SYNC[k] == 1 { d } else { -d };
        den += p0 + p1 + p2 + p3;
    }
    if den > 0.0 { num / den } else { 0.0 }
}

fn fine_sync(z: &Baseband, coarse: Alignment) -> Alignment {
    let mut best = coarse;
    let mut best_score = sync_score(&tone_powers(z, coarse));
    let consider = |a: Alignment, best: &mut Alignment, best_score: &mut f32| {
        let s = sync_score(&tone_powers(z, a));
        if s > *best_score {
            *best_score = s;
            *best = a;
        }
    };
    for step in [-0.3, -0.2, -0.1, 0.1, 0.2, 0.3] {
        consider(Alignment { frequency: coarse.frequency + step, ..coarse }, &mut best, &mut best_score);
    }
    let (mut dt, mut df, mut dd) = (16isize, 0.1f64, 0.25f64);
    for _ in 0..3 {
        let mut rounds = 0;
        loop {
            rounds += 1;
            let before = best;
            for a in [
                Alignment { start: before.start - dt, ..before },
                Alignment { start: before.start + dt, ..before },
                Alignment { frequency: before.frequency - df, ..before },
                Alignment { frequency: before.frequency + df, ..before },
                Alignment { drift: before.drift - dd, ..before },
                Alignment { drift: before.drift + dd, ..before },
            ] {
                consider(a, &mut best, &mut best_score);
            }
            if best == before || rounds >= 4 {
                break;
            }
        }
        dt = (dt / 4).max(2);
        df /= 2.0;
        dd /= 2.0;
    }
    best
}

fn demodulate(z: &Baseband, a: Alignment, floor: f32) -> Option<Detection> {
    let p = tone_powers(z, a);
    let sync = sync_score(&p);
    if sync < MIN_SYNC {
        return None;
    }
    let mut energy = 0f32;
    for k in 0..SYMBOL_COUNT {
        let s = SYNC[k] as usize;
        energy += p[4 * k + s] + p[4 * k + s + 2] - p[4 * k + 1 - s] - p[4 * k + 3 - s];
    }
    let energy = (energy / SYMBOL_COUNT as f32).max(floor * 0.05);
    let gain = 2.0 * energy.sqrt() / floor;
    let mut soft = [0f32; SYMBOL_COUNT];
    for k in 0..SYMBOL_COUNT {
        let s = SYNC[k] as usize;
        soft[k] = (log_i0((gain * p[4 * k + s + 2].sqrt()) as f64) - log_i0((gain * p[4 * k + s].sqrt()) as f64)) as f32;
    }
    // Fano reads unit-RMS input as BPSK at its table's Eb/N0: choose that Eb/N0 so the table is the
    // exact Fano metric of these LLRs.
    let rms = (soft.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / SYMBOL_COUNT as f64).sqrt();
    let es_n0 = (-1.0 + (1.0 + rms * rms).sqrt()) / 4.0;
    let table = fano::metric_table(10.0 * (2.0 * es_n0).max(1e-3).log10(), fano::METRIC_SCALE);
    let decoded = fano::decode(&codec::deinterleave(&soft), FANO_CYCLES, &table)?;
    let (call, grid, power) = codec::unpack(&decoded.bytes)?;
    let symbols = codec::channel_symbols(&call, &grid, power)?;
    let mut errors = 0;
    let mut signal = 0f32;
    for k in 0..SYMBOL_COUNT {
        let sent = symbols[k] as usize;
        if (soft[k] > 0.0) != (sent >= 2) {
            errors += 1;
        }
        signal += p[4 * k + sent];
    }
    if errors > MAX_BIT_ERRORS {
        return None;
    }
    let excess = (signal / SYMBOL_COUNT as f32 - floor).max(floor * 1e-4);
    let snr = 10.0 * ((excess / floor) as f64).log10() - snr_bandwidth_db();
    Some(Detection {
        call,
        grid,
        power_dbm: power,
        frequency_hz: a.frequency,
        drift_hz: a.drift,
        time_offset: a.start as f64 / BASEBAND_RATE - NOMINAL_START,
        snr_db: snr as f32,
        sync,
        bit_errors: errors,
        pass: 0,
    })
}

/// ln I0(x), x ≥ 0.
fn log_i0(x: f64) -> f64 {
    if x < 15.0 {
        let q = x * x / 4.0;
        let (mut term, mut sum) = (1.0f64, 1.0f64);
        for k in 1..60 {
            term *= q / (k * k) as f64;
            sum += term;
            if term < sum * 1e-12 {
                break;
            }
        }
        return sum.ln();
    }
    x - 0.5 * (2.0 * PI * x).ln() + (1.0 / (8.0 * x) + 9.0 / (128.0 * x * x)).ln_1p()
}

/// Removes a decoded transmission: in each symbol, the sent tone with its measured amplitude.
fn subtract(d: &Detection, a: Alignment, z: &mut Baseband) {
    let Some(symbols) = codec::channel_symbols(&d.call, &d.grid, d.power_dbm) else { return };
    let spectra = tone_spectra(z, a);
    let n = SYMBOL_LENGTH as isize;
    let count = z.len() as isize;
    for k in 0..SYMBOL_COUNT {
        let s = symbols[k] as usize;
        let c = spectra[4 * k + s] / n as f32;
        let f = centre(a, k) + (s as f64 - 1.5) * TONE_SPACING;
        let w = 2.0 * PI * f / BASEBAND_RATE;
        let base = a.start + k as isize * n;
        let lo = (-base).max(0);
        let hi = n.min(count - base);
        for j in lo..hi {
            z[(base + j) as usize] -= c * cis(w * j as f64);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::encoder;
    use super::*;
    use crate::signals::{awgn, noise};

    const AMPLITUDE: f32 = 0.5;
    const POWER: f64 = (AMPLITUDE * AMPLITUDE) as f64 / 2.0;
    const MESSAGES: [(&str, &str, i32); 4] = [("K1ABC", "FN42", 37), ("G4JNT", "IO90", 30), ("W1AW", "FN31", 23), ("LZ0DLS", "KN12", 10)];

    fn wspr(m: (&str, &str, i32), hz: f64, start: f64) -> Vec<f32> {
        let symbols = codec::channel_symbols(m.0, m.1, m.2).unwrap();
        encoder::audio_from(&symbols, hz, INPUT_RATE, AMPLITUDE, start)
    }

    fn text(m: (&str, &str, i32)) -> String {
        format!("{} {} {}", m.0, m.1, m.2)
    }

    #[test]
    fn clean_decode() {
        let audio = awgn(&encoder::audio("K1ABC", "FN42", 37, 1_500.0, INPUT_RATE, AMPLITUDE).unwrap(), 0.0, INPUT_RATE, 1, Some(POWER));
        let d = decode(&audio, 200.0, 3_300.0);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].message(), "K1ABC FN42 37");
        assert!((d[0].frequency_hz - 1_500.0).abs() <= 2.0, "{} Hz", d[0].frequency_hz);
        assert!(d[0].time_offset.abs() < 0.1, "dt {}", d[0].time_offset);
    }

    #[test]
    fn two_signals() {
        let mut audio = wspr(MESSAGES[0], 1_450.0, 1.0);
        for (a, b) in audio.iter_mut().zip(wspr(MESSAGES[1], 1_550.0, 1.0)) {
            *a += b;
        }
        let d = decode(&awgn(&audio, -15.0, INPUT_RATE, 2, Some(POWER)), 200.0, 3_300.0);
        let names: Vec<String> = d.iter().map(|x| x.message()).collect();
        assert_eq!(names.len(), 2, "{names:?}");
        assert!(names.contains(&text(MESSAGES[0])) && names.contains(&text(MESSAGES[1])));
    }

    /// Most of 20 decode at −26 dB, and none wrongly.
    #[test]
    fn minus_26_db() {
        let results: Vec<i32> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..20)
                .map(|i| {
                    scope.spawn(move || {
                        let m = MESSAGES[i % 4];
                        let hz = 1_420.0 + ((i * 37) % 160) as f64 + 0.3;
                        let start = 0.5 + ((i * 7) % 10) as f64 / 10.0;
                        let audio = awgn(&wspr(m, hz, start), -26.0, INPUT_RATE, 26_000 + i as u64, Some(POWER));
                        let d = decode(&audio, 200.0, 3_300.0);
                        if d.iter().any(|x| x.message() != text(m) || (x.frequency_hz - hz).abs() > 2.0) {
                            -1
                        } else {
                            d.len().min(1) as i32
                        }
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let decoded = results.iter().filter(|r| **r == 1).count();
        assert!(!results.contains(&-1), "{results:?}");
        assert!(decoded >= 16, "{decoded}/20 at −26 dB");
    }

    #[test]
    fn noise_and_band_filter() {
        assert!(decode(&noise(120.0, 0.05, 4, INPUT_RATE), 200.0, 3_300.0).is_empty());
        let mut audio = wspr(MESSAGES[0], 1_450.0, 1.0);
        for (a, b) in audio.iter_mut().zip(wspr(MESSAGES[1], 1_550.0, 1.0)) {
            *a += b;
        }
        let audio = awgn(&audio, -10.0, INPUT_RATE, 8, Some(POWER));
        assert_eq!(decode(&audio, 1_500.0, 3_000.0).iter().map(|d| d.message()).collect::<Vec<_>>(), [text(MESSAGES[1])]);
        assert_eq!(decode(&audio, 300.0, 1_500.0).iter().map(|d| d.message()).collect::<Vec<_>>(), [text(MESSAGES[0])]);
    }
}
