//! CW: one decoder per signal, at its own audio frequency in 12 kHz audio (a port of the Mac app's
//! CWModem and CWEnvelopeDecoder).
//!
//! NCO mix to baseband, complex low-pass decimation to 1 kHz, two smoothed envelopes in 5 ms blocks
//! (a coarse one about a dot long drives the floor, peak and gate; a fine one drives the keying
//! segmentation), then the envelope decoder:
//! - The key state is a Viterbi segmentation of the fine envelope into on and off runs (Rician against
//!   Rayleigh likelihoods), decided 24 blocks late, with a duration prior once the speed is known.
//! - Speed comes from clustering recent run lengths (two-means on their logarithms).
//! - The gate opens while the tracked peak stands 4× above the floor; the peak restarts at the floor
//!   once nothing has reached it for 2.5 s, so the gate shuts when a transmission ends.
//! - A slow AFC follows the carrier from the phase slope of the smoothed baseband during key-down.
//!
//! Speed range about 5 to 40 WPM at +10 dB; 20 WPM decodes at −8 dB.

use crate::SignalDecoder;
use rustfft::num_complex::Complex32;
use sf_dsp::rx::fir::{Decimator, lowpass, tap_count};
use sf_dsp::rx::nco::Nco;

/// How far the AFC may pull, Hz.
pub const LOCK_RANGE_HZ: f64 = 25.0;
const BASEBAND_RATE: f64 = 1_000.0;
const CUTOFF_HZ: f64 = 40.0;
const SMOOTH_DOTS: f64 = 1.0;
const SMOOTH_MIN_MS: f64 = 24.0;
const SMOOTH_MAX_MS: f64 = 150.0;
const FINE_DOTS: f64 = 0.4;
const BLOCK_SAMPLES: usize = 5;
const SETTLE_SAMPLES: usize = 100;
const AFC_STEP_LIMIT_HZ: f64 = 2.0;
const AFC_GAIN: f64 = 0.3;
const AFC_LAG: usize = 30;
const AFC_SHORT_LAG: usize = 8;
const RING_SIZE: usize = 256;

/// A moving average of the complex baseband over `length` samples ending `delay` before the newest.
#[derive(Default, Clone, Copy)]
struct Window {
    length: usize,
    delay: usize,
    re: f64,
    im: f64,
}

impl Window {
    fn advance(&mut self, ring: &[Complex32], newest: usize, length: usize, delay: usize, rebuild: bool) {
        let size = ring.len();
        if rebuild || length != self.length || delay != self.delay {
            self.length = length;
            self.delay = delay;
            self.re = 0.0;
            self.im = 0.0;
            for back in 0..length {
                let v = ring[(newest + 2 * size - delay - back) % size];
                self.re += v.re as f64;
                self.im += v.im as f64;
            }
            return;
        }
        let entering = ring[(newest + 2 * size - delay) % size];
        let leaving = ring[(newest + 2 * size - delay - length) % size];
        self.re += entering.re as f64 - leaving.re as f64;
        self.im += entering.im as f64 - leaving.im as f64;
    }

    fn mean(&self) -> (f64, f64) {
        let n = self.length.max(1) as f64;
        (self.re / n, self.im / n)
    }

    fn magnitude(&self) -> f32 {
        ((self.re * self.re + self.im * self.im).sqrt() / self.length.max(1) as f64) as f32
    }
}

pub struct CwDecoder {
    sample_rate: f64,
    origin_hz: f64,
    tuned_hz: f64,
    nco: Nco,
    decimator: Decimator<Complex32>,
    decoder: EnvelopeDecoder,
    scratch: Vec<Complex32>,
    baseband: Vec<Complex32>,
    coarse_env: Vec<f32>,
    fine_env: Vec<f32>,
    coarse_sum: f32,
    fine_sum: f32,
    block_count: usize,
    settle: usize,
    ring: Vec<Complex32>,
    ring_head: usize,
    coarse: Window,
    fine: Window,
    since_recompute: usize,
    afc_history: Vec<(f64, f64)>,
    afc_head: usize,
    lag: (f64, f64, usize),
    short: (f64, f64, usize),
    window_samples: usize,
}

fn make_decimator(sample_rate: f64) -> Decimator<Complex32> {
    let factor = ((sample_rate / BASEBAND_RATE).round() as usize).max(1);
    let taps = tap_count(2.0 * CUTOFF_HZ / sample_rate, 1023);
    Decimator::new(lowpass(taps, CUTOFF_HZ / sample_rate), factor)
}

impl CwDecoder {
    pub fn new(frequency_hz: f64, sample_rate: f64) -> Self {
        Self {
            sample_rate,
            origin_hz: frequency_hz,
            tuned_hz: frequency_hz,
            nco: Nco::new(-frequency_hz, sample_rate),
            decimator: make_decimator(sample_rate),
            decoder: EnvelopeDecoder::new(BLOCK_SAMPLES as f64 / BASEBAND_RATE * 1_000.0, 24),
            scratch: Vec::new(),
            baseband: Vec::new(),
            coarse_env: Vec::new(),
            fine_env: Vec::new(),
            coarse_sum: 0.0,
            fine_sum: 0.0,
            block_count: 0,
            settle: SETTLE_SAMPLES,
            ring: vec![Complex32::new(0.0, 0.0); RING_SIZE],
            ring_head: 0,
            coarse: Window::default(),
            fine: Window::default(),
            since_recompute: 0,
            afc_history: vec![(0.0, 0.0); 128],
            afc_head: 0,
            lag: (0.0, 0.0, 0),
            short: (0.0, 0.0, 0),
            window_samples: 0,
        }
    }

    pub fn wpm(&self) -> f64 {
        self.decoder.wpm()
    }

    /// Smooths the complex baseband before taking the magnitude (narrowing the noise bandwidth):
    /// coarse about a dot, fine a fraction of one, both centred on the same instant.
    fn smooth(&mut self, z: Complex32) -> (f32, f32) {
        let dot = (self.decoder.dot_ms * SMOOTH_DOTS).clamp(SMOOTH_MIN_MS, SMOOTH_MAX_MS);
        let mut coarse_len = (dot * BASEBAND_RATE / 1_000.0) as usize;
        let mut fine_len = ((dot * FINE_DOTS * BASEBAND_RATE / 1_000.0) as usize).max(1);
        if coarse_len.abs_diff(self.coarse.length) < 2 && self.coarse.length > 0 {
            coarse_len = self.coarse.length;
        }
        if fine_len.abs_diff(self.fine.length) < 2 && self.fine.length > 0 {
            fine_len = self.fine.length;
        }
        let newest = self.ring_head;
        self.ring[newest] = z;
        self.ring_head = (self.ring_head + 1) % RING_SIZE;
        self.since_recompute += 1;
        let rebuild = self.since_recompute >= 4_096;
        if rebuild {
            self.since_recompute = 0;
        }
        self.coarse.advance(&self.ring, newest, coarse_len, 0, rebuild);
        self.fine.advance(&self.ring, newest, fine_len, coarse_len.saturating_sub(fine_len) / 2, rebuild);
        (self.coarse.magnitude(), self.fine.magnitude())
    }

    /// The phase advance of the smoothed baseband over a long and a short lag during strong key-down;
    /// once a second it nudges the NCO.
    fn accumulate_afc(&mut self, c: (f64, f64)) {
        let slot = self.afc_head;
        let size = self.afc_history.len();
        self.afc_history[slot] = c;
        self.afc_head = (self.afc_head + 1) % size;
        let strong = 0.36 * self.decoder.peak * self.decoder.peak;
        if self.decoder.signal_present() && c.0 * c.0 + c.1 * c.1 > strong {
            let far = self.afc_history[(slot + size - AFC_LAG) % size];
            if far.0 * far.0 + far.1 * far.1 > strong {
                self.lag.0 += c.0 * far.0 + c.1 * far.1;
                self.lag.1 += c.1 * far.0 - c.0 * far.1;
                self.lag.2 += 1;
            }
            let near = self.afc_history[(slot + size - AFC_SHORT_LAG) % size];
            if near.0 * near.0 + near.1 * near.1 > strong {
                self.short.0 += c.0 * near.0 + c.1 * near.1;
                self.short.1 += c.1 * near.0 - c.0 * near.1;
                self.short.2 += 1;
            }
        }
        self.window_samples += 1;
        if self.window_samples < BASEBAND_RATE as usize {
            return;
        }
        if self.lag.2 >= 40 {
            let mut offset = self.lag.1.atan2(self.lag.0) / (2.0 * std::f64::consts::PI) * BASEBAND_RATE / AFC_LAG as f64;
            if self.short.2 >= 40 {
                let coarse = self.short.1.atan2(self.short.0) / (2.0 * std::f64::consts::PI) * BASEBAND_RATE / AFC_SHORT_LAG as f64;
                let ambiguity = BASEBAND_RATE / AFC_LAG as f64;
                offset += ((coarse - offset) / ambiguity).round() * ambiguity;
            }
            let step = (offset * AFC_GAIN).clamp(-AFC_STEP_LIMIT_HZ, AFC_STEP_LIMIT_HZ);
            self.tuned_hz = (self.tuned_hz + step).clamp(self.origin_hz - LOCK_RANGE_HZ, self.origin_hz + LOCK_RANGE_HZ);
            self.nco.set(-self.tuned_hz, self.sample_rate);
        }
        self.lag = (0.0, 0.0, 0);
        self.short = (0.0, 0.0, 0);
        self.window_samples = 0;
    }
}

impl SignalDecoder for CwDecoder {
    fn frequency_hz(&self) -> f64 {
        self.tuned_hz
    }

    fn submode(&self) -> String {
        format!("CW {}WPM", self.decoder.wpm().round() as i32)
    }

    fn process(&mut self, audio: &[f32]) -> String {
        if audio.is_empty() {
            return String::new();
        }
        self.scratch.clear();
        self.scratch.extend(audio.iter().map(|v| Complex32::new(*v, 0.0)));
        self.nco.mix(&mut self.scratch);
        self.baseband.clear();
        self.decimator.process(&self.scratch, &mut self.baseband);
        self.coarse_env.clear();
        self.fine_env.clear();
        let baseband = std::mem::take(&mut self.baseband);
        for &z in &baseband {
            let (c, f) = self.smooth(z);
            // The filter and the smoothing ring start empty; their ramp would corrupt the floor.
            if self.settle > 0 {
                self.settle -= 1;
                continue;
            }
            self.coarse_sum += c;
            self.fine_sum += f;
            self.block_count += 1;
            if self.block_count == BLOCK_SAMPLES {
                self.coarse_env.push(self.coarse_sum / BLOCK_SAMPLES as f32);
                self.fine_env.push(self.fine_sum / BLOCK_SAMPLES as f32);
                self.coarse_sum = 0.0;
                self.fine_sum = 0.0;
                self.block_count = 0;
            }
            let m = self.coarse.mean();
            self.accumulate_afc(m);
        }
        self.baseband = baseband;
        let (coarse, fine) = (std::mem::take(&mut self.coarse_env), std::mem::take(&mut self.fine_env));
        let out = self.decoder.process(&coarse, &fine);
        self.coarse_env = coarse;
        self.fine_env = fine;
        out
    }

    fn reset(&mut self) {
        *self = Self::new(self.origin_hz, self.sample_rate);
    }
}

// MARK: The envelope decoder

const WARMUP_BLOCKS: usize = 20;
const PEAK_ATTACK: f64 = 0.15;
const RELEASE_MS: f64 = 2_500.0;
const RELEASE_SLOTS: usize = 10;
const FLOOR_RATE: f64 = 0.005;
const MIN_MARK_FRACTION: f64 = 0.55;
const MIN_MARK_PEAK: f32 = 0.5;
const SWITCH_PENALTY: f64 = 2.5;
const EVIDENCE_SCALE: f64 = 0.3;
const MAX_ELEMENT_MS: f64 = 1_500.0;
const LOW_SNR_DWELL_DOTS: f64 = 0.85;
const FIXED_DWELL_MS: f64 = 10.0;
const MIN_PEAK_TO_FLOOR: f64 = 4.0;
const DURATION_WEIGHT: f64 = 1.0;
const DURATION_SIGMA: f64 = 0.25;
const DURATION_MAX: f64 = 8.0;
const RUN_WINDOW: usize = 14;
const MIN_RUNS_FOR_SPEED: usize = 6;

/// Morse from a narrow-band envelope that may be only a few dB above the noise.
pub struct EnvelopeDecoder {
    block_ms: f64,
    lookahead: usize,
    pub dot_ms: f64,
    pub level: f32,
    pending: std::collections::VecDeque<(f64, f64)>,
    warmup_count: usize,
    warmup_values: Vec<f64>,
    noise_floor: f64,
    pub peak: f64,
    floor_updates: usize,
    input_count: usize,
    fine_warm: f64,
    fine_variance: f64,
    release_max: [f64; RELEASE_SLOTS],
    release_head: usize,
    release_fill: usize,
    release_slot_blocks: usize,
    viterbi: KeyingViterbi,
    decided: std::collections::VecDeque<bool>,
    exit_cost: [[f64; KeyingViterbi::CAP]; 2],
    exit_cost_dot: f64,
    key_down: bool,
    run_blocks: usize,
    gap_before: usize,
    mark_peak: f32,
    marks: Vec<f64>,
    mark_gaps: Vec<f64>,
    char_pending: bool,
    word_pending: bool,
    runs: std::collections::VecDeque<f64>,
    speed_known: bool,
    held: Vec<(f64, f64)>,
    had_mark: bool,
}

impl EnvelopeDecoder {
    pub fn new(block_ms: f64, lookahead: usize) -> Self {
        Self {
            block_ms,
            lookahead,
            dot_ms: 60.0,
            level: 0.0,
            pending: Default::default(),
            warmup_count: 0,
            warmup_values: Vec::new(),
            noise_floor: 0.0,
            peak: 0.0,
            floor_updates: 0,
            input_count: 0,
            fine_warm: 0.0,
            fine_variance: 0.0,
            release_max: [0.0; RELEASE_SLOTS],
            release_head: 0,
            release_fill: 0,
            release_slot_blocks: ((RELEASE_MS / RELEASE_SLOTS as f64 / block_ms).round() as usize).max(1),
            viterbi: KeyingViterbi::new(lookahead),
            decided: Default::default(),
            exit_cost: [[0.0; KeyingViterbi::CAP]; 2],
            exit_cost_dot: 0.0,
            key_down: false,
            run_blocks: 0,
            gap_before: 0,
            mark_peak: 0.0,
            marks: Vec::new(),
            mark_gaps: Vec::new(),
            char_pending: false,
            word_pending: false,
            runs: Default::default(),
            speed_known: false,
            held: Vec::new(),
            had_mark: false,
        }
    }

    pub fn wpm(&self) -> f64 {
        1_200.0 / self.dot_ms
    }

    pub fn signal_present(&self) -> bool {
        self.warmup_count >= WARMUP_BLOCKS && self.peak > self.noise_floor * MIN_PEAK_TO_FLOOR
    }

    /// One coarse and one fine magnitude per block; returns any newly decoded text.
    pub fn process(&mut self, coarse: &[f32], fine: &[f32]) -> String {
        let mut out = String::new();
        for (&m, &f) in coarse.iter().zip(fine) {
            let (m, f) = (m as f64, f as f64);
            self.pending.push_back((m, f));
            if self.warmup_count >= WARMUP_BLOCKS && m > self.peak {
                self.peak += (m - self.peak) * PEAK_ATTACK;
            }
            self.release_peak(m);
            self.push_segmentation(f);
            if self.pending.len() > self.lookahead {
                let (c, fi) = self.pending.pop_front().expect("pending");
                let keyed = self.decided.pop_front().unwrap_or(false);
                self.step(c, fi, keyed, &mut out);
            }
        }
        out
    }

    fn release_peak(&mut self, m: f64) {
        if self.release_fill == self.release_slot_blocks {
            self.release_head = (self.release_head + 1) % RELEASE_SLOTS;
            self.release_max[self.release_head] = 0.0;
            self.release_fill = 0;
        }
        self.release_max[self.release_head] = self.release_max[self.release_head].max(m);
        self.release_fill += 1;
        if self.warmup_count < WARMUP_BLOCKS || self.peak <= self.noise_floor {
            return;
        }
        if self.release_max.iter().copied().fold(0.0, f64::max) < self.peak {
            self.peak = self.noise_floor;
        }
    }

    fn push_segmentation(&mut self, f: f64) {
        self.input_count += 1;
        if self.input_count <= WARMUP_BLOCKS {
            self.fine_warm += f * f;
            self.fine_variance = self.fine_warm / (2.0 * self.input_count as f64);
        }
        let sigma2 = self.fine_variance.max(1e-12);
        let amplitude = self.peak.max((if self.signal_present() { 1.8 } else { 3.0 }) * sigma2.sqrt());
        let llr = EVIDENCE_SCALE * (log_i0(f * amplitude / sigma2) - amplitude * amplitude / (2.0 * sigma2));
        self.update_exit_costs();
        let dwell = self.min_dwell_blocks();
        let cost = (self.speed_known && DURATION_WEIGHT > 0.0).then_some(&self.exit_cost);
        if let Some(state) = self.viterbi.push(llr, dwell, SWITCH_PENALTY, cost) {
            self.decided.push_back(state);
        }
    }

    fn update_exit_costs(&mut self) {
        if !self.speed_known {
            return;
        }
        let dot = self.dot_ms / self.block_ms;
        if (dot - self.exit_cost_dot).abs() <= 0.5 {
            return;
        }
        self.exit_cost_dot = dot;
        let sigma = (DURATION_SIGMA * dot).max(1.0);
        for k in 1..=KeyingViterbi::CAP {
            let cost = |units: &[f64]| {
                let best = units.iter().map(|u| ((k as f64 - u * dot) / sigma).powi(2) / 2.0).fold(f64::INFINITY, f64::min);
                best.min(DURATION_MAX) * DURATION_WEIGHT
            };
            self.exit_cost[1][k - 1] = cost(&[1.0, 3.0]);
            self.exit_cost[0][k - 1] = if k as f64 >= 6.0 * dot { 0.0 } else { cost(&[1.0, 3.0, 7.0]) };
        }
    }

    fn min_dwell_blocks(&self) -> usize {
        let fixed = FIXED_DWELL_MS / self.block_ms;
        let dot = if self.speed_known { self.dot_ms.clamp(20.0, 150.0) } else { self.dot_ms.min(30.0) };
        let low = LOW_SNR_DWELL_DOTS * dot / self.block_ms;
        ((low + (fixed - low) * self.strength()).round() as usize).max(2)
    }

    /// 0 within a few dB of the noise (peak/floor ≤ 8), 1 when strong (≥ 32), on a log scale.
    fn strength(&self) -> f64 {
        let ratio = if self.noise_floor > 0.0 { (self.peak / self.noise_floor).max(1.0) } else { 1.0 };
        ((ratio.ln() - 8f64.ln()) / (32f64.ln() - 8f64.ln())).clamp(0.0, 1.0)
    }

    fn step(&mut self, m: f64, fine: f64, keyed: bool, out: &mut String) {
        if self.warmup_count < WARMUP_BLOCKS {
            self.warmup_count += 1;
            self.warmup_values.push(m);
            if self.warmup_count == WARMUP_BLOCKS {
                let mut v = std::mem::take(&mut self.warmup_values);
                v.sort_by(|a, b| a.total_cmp(b));
                self.noise_floor = v[WARMUP_BLOCKS / 2] * 1.5;
                self.peak = self.noise_floor;
            }
            return;
        }
        self.peak += (self.noise_floor.max(0.0) - self.peak) * 0.002;
        if !self.key_down {
            let clear = self.run_blocks as f64 * self.block_ms >= self.dot_ms && !self.pending.iter().any(|p| p.0 > self.noise_floor * 2.5);
            if clear {
                self.floor_updates += 1;
                let rate = FLOOR_RATE.max(1.0 / (self.floor_updates + 10) as f64);
                self.noise_floor += (m.min(self.noise_floor * 2.5) - self.noise_floor) * rate;
                self.fine_variance += ((fine * fine / 2.0).min(self.fine_variance * 6.0) - self.fine_variance) * rate;
            }
        }
        let span = self.peak - self.noise_floor;
        self.level = ((m - self.noise_floor) / span.max(1e-12)).clamp(0.0, 1.0) as f32;
        let down = keyed && self.peak > self.noise_floor * MIN_PEAK_TO_FLOOR;
        if down == self.key_down {
            self.run_blocks += 1;
            if self.key_down {
                self.mark_peak = self.mark_peak.max(self.level);
            } else {
                self.check_gap(out);
            }
            return;
        }
        if self.key_down {
            let ms = self.run_blocks as f64 * self.block_ms;
            if ms > MAX_ELEMENT_MS {
                // A carrier, not Morse.
                self.clear_character();
                self.had_mark = false;
                self.run_blocks = 1;
            } else if self.mark_peak >= MIN_MARK_PEAK && ms >= self.min_mark_ms() {
                let gap_ms = self.gap_before as f64 * self.block_ms;
                if self.speed_known && ms > self.dot_ms * 5.0 {
                    // Too long for a dah: the speed dropped. Re-read the character at the new speed.
                    for (g, mk) in self.mark_gaps.iter().zip(&self.marks) {
                        self.held.push((*g, *mk));
                    }
                    self.clear_character();
                    self.speed_known = false;
                    self.had_mark = false;
                    self.runs.clear();
                }
                let was_known = self.speed_known;
                if self.had_mark {
                    self.note_run(gap_ms, true);
                }
                self.note_run(ms, false);
                self.had_mark = true;
                if !was_known && self.speed_known {
                    self.flush_held(out);
                }
                self.place(gap_ms, ms, out);
                self.run_blocks = 1;
            } else {
                // Never rose clear of the noise: rejoin the gaps either side.
                self.run_blocks += self.gap_before + 1;
            }
        } else {
            self.gap_before = self.run_blocks;
            self.mark_peak = self.level;
            self.run_blocks = 1;
        }
        self.key_down = down;
    }

    fn clear_character(&mut self) {
        self.marks.clear();
        self.mark_gaps.clear();
        self.char_pending = false;
        self.word_pending = false;
    }

    fn min_mark_ms(&self) -> f64 {
        FIXED_DWELL_MS + (self.dot_ms * MIN_MARK_FRACTION - FIXED_DWELL_MS) * (1.0 - self.strength())
    }

    fn check_gap(&mut self, out: &mut String) {
        let ms = self.run_blocks as f64 * self.block_ms;
        if !self.speed_known {
            if ms > MAX_ELEMENT_MS {
                if !self.held.is_empty() {
                    self.flush_held(out);
                }
                if self.char_pending {
                    self.end_character(out);
                }
                if self.word_pending {
                    self.end_word(out);
                }
            }
            return;
        }
        if self.char_pending && ms > self.dot_ms * 2.0 {
            self.end_character(out);
        }
        if self.word_pending && ms > self.dot_ms * 5.0 {
            self.end_word(out);
        }
    }

    fn place(&mut self, gap: f64, mark: f64, out: &mut String) {
        if !self.speed_known {
            self.held.push((gap, mark));
            return;
        }
        if mark > self.dot_ms * 5.0 {
            self.clear_character();
            return;
        }
        if self.char_pending && gap > self.dot_ms * 2.0 {
            self.end_character(out);
        }
        if self.word_pending && gap > self.dot_ms * 5.0 {
            self.end_word(out);
        }
        self.marks.push(mark);
        self.mark_gaps.push(gap);
        self.char_pending = true;
        self.word_pending = true;
    }

    fn flush_held(&mut self, out: &mut String) {
        let pairs = std::mem::take(&mut self.held);
        let known = self.speed_known;
        self.speed_known = true;
        for (g, m) in pairs {
            self.place(g, m, out);
        }
        self.speed_known = known;
    }

    fn end_character(&mut self, out: &mut String) {
        let symbol: String = self.marks.iter().map(|m| if *m < self.dot_ms * 2.0 { '.' } else { '-' }).collect();
        if !symbol.is_empty() {
            out.push(sf_dsp::morse::decode(&symbol).unwrap_or('*'));
        }
        self.marks.clear();
        self.mark_gaps.clear();
        self.char_pending = false;
    }

    fn end_word(&mut self, out: &mut String) {
        if self.word_pending {
            out.push(' ');
            self.word_pending = false;
        }
    }

    fn note_run(&mut self, ms: f64, is_gap: bool) {
        if ms < self.block_ms || ms > MAX_ELEMENT_MS || (is_gap && ms > self.dot_ms * 9.0) {
            return;
        }
        self.runs.push_back(ms);
        if self.runs.len() > RUN_WINDOW {
            self.runs.pop_front();
        }
        if self.runs.len() < MIN_RUNS_FOR_SPEED {
            return;
        }
        let Some(estimate) = short_cluster(&self.runs.iter().copied().collect::<Vec<_>>()) else { return };
        let jump = !self.speed_known || (estimate / self.dot_ms).ln().abs() > 0.3;
        self.speed_known = true;
        self.dot_ms += (estimate - self.dot_ms) * if jump { 0.7 } else { 0.25 };
        self.dot_ms = self.dot_ms.clamp(20.0, 240.0);
    }
}

/// The median of the short cluster of run lengths (two-means on the logarithm): the dot. None
/// without a clear short/long structure (clusters less than 2× apart).
pub fn short_cluster(runs: &[f64]) -> Option<f64> {
    if runs.len() < 4 {
        return None;
    }
    let mut sorted = runs.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let logs: Vec<f64> = sorted.iter().map(|v| v.ln()).collect();
    let ss = |v: &[f64]| {
        let mean = v.iter().sum::<f64>() / v.len() as f64;
        v.iter().map(|x| (x - mean).powi(2)).sum::<f64>()
    };
    let split =
        (2..=sorted.len() - 2).min_by(|a, b| (ss(&logs[..*a]) + ss(&logs[*a..])).total_cmp(&(ss(&logs[..*b]) + ss(&logs[*b..]))))?;
    let (low, high) = (&sorted[..split], &sorted[split..]);
    let low_median = low[(low.len() - 1) / 2];
    let high_median = high[high.len() / 2];
    (high_median / low_median >= 2.0).then_some(low_median)
}

/// log I₀(z) (Abramowitz & Stegun 9.8.1, 9.8.2).
fn log_i0(z: f64) -> f64 {
    let a = z.abs();
    if a < 3.75 {
        let t = (a / 3.75).powi(2);
        let i0 = 1.0 + t * (3.5156229 + t * (3.0899424 + t * (1.2067492 + t * (0.2659732 + t * (0.0360768 + t * 0.0045813)))));
        return i0.ln();
    }
    let t = 3.75 / a;
    let poly = 0.39894228
        + t * (0.01328592
            + t * (0.00225319
                + t * (-0.00157565 + t * (0.00916281 + t * (-0.02057706 + t * (0.02635537 + t * (-0.01647633 + t * 0.00392377)))))));
    a - 0.5 * a.ln() + poly.ln()
}

/// Online two-state Viterbi segmentation of a keyed envelope into off and on runs. State (v, k):
/// keyed state v, k blocks into the run (k saturates at CAP). A run may end only after the minimum
/// dwell; every change costs a fixed penalty. `push` returns the state of the block `lag` ago.
struct KeyingViterbi {
    lag: usize,
    score: Vec<f64>,
    next: Vec<f64>,
    back: Vec<u8>,
    head: usize,
    filled: usize,
}

impl KeyingViterbi {
    const CAP: usize = 80;

    fn new(lag: usize) -> Self {
        let mut score = vec![-1e9; 2 * Self::CAP];
        score[Self::CAP - 1] = 0.0;
        Self { lag, next: score.clone(), score, back: vec![0; (lag + 1) * 2 * Self::CAP], head: 0, filled: 0 }
    }

    fn push(&mut self, llr: f64, min_dwell: usize, switch_penalty: f64, exit_cost: Option<&[[f64; Self::CAP]; 2]>) -> Option<bool> {
        let cap = Self::CAP;
        let width = 2 * cap;
        let dwell = min_dwell.clamp(1, cap);
        let base = self.head * width;
        for v in 0..2 {
            let emission = if v == 1 { llr } else { 0.0 };
            for k in 1..=cap {
                let s = v * cap + k - 1;
                let mut best = f64::NEG_INFINITY;
                let mut source = s;
                if k == 1 {
                    for kk in dwell..=cap {
                        let c = self.score[(1 - v) * cap + kk - 1] - switch_penalty - exit_cost.map_or(0.0, |e| e[1 - v][kk - 1]);
                        if c > best {
                            best = c;
                            source = (1 - v) * cap + kk - 1;
                        }
                    }
                } else {
                    best = self.score[s - 1];
                    source = s - 1;
                    if k == cap && self.score[s] > best {
                        best = self.score[s];
                        source = s;
                    }
                }
                self.next[s] = best + emission;
                self.back[base + s] = source as u8;
            }
        }
        let (mut top, mut top_index) = (f64::NEG_INFINITY, 0);
        for i in 0..width {
            if self.next[i] > top {
                top = self.next[i];
                top_index = i;
            }
        }
        for i in 0..width {
            self.score[i] = (self.next[i] - top).max(-1e9);
        }
        let newest = self.head;
        self.head = (self.head + 1) % (self.lag + 1);
        self.filled = (self.filled + 1).min(self.lag + 1);
        if self.filled != self.lag + 1 {
            return None;
        }
        let mut state = top_index;
        let mut row = newest;
        for _ in 0..self.lag {
            state = self.back[row * width + state] as usize;
            row = (row + self.lag) % (self.lag + 1);
        }
        Some(state >= cap)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::signals::{awgn, noise, tone};

    /// Keyed CW at 12 kHz: `lead_in` s of silence, the text, then 1.5 s of silence.
    pub fn cw_audio(text: &str, wpm: f64, hz: f64, amplitude: f32, lead_in: f64) -> Vec<f32> {
        let rate = 12_000.0;
        let unit = (1.2 / wpm * rate) as usize;
        let mut keyed = vec![false; (lead_in * rate) as usize];
        for (wi, word) in text.split(' ').enumerate() {
            if wi > 0 {
                keyed.extend(std::iter::repeat_n(false, 7 * unit));
            }
            for (ci, ch) in word.chars().enumerate() {
                let Some(code) = sf_dsp::morse::code(ch) else { continue };
                if ci > 0 {
                    keyed.extend(std::iter::repeat_n(false, 3 * unit));
                }
                for (ei, e) in code.chars().enumerate() {
                    if ei > 0 {
                        keyed.extend(std::iter::repeat_n(false, unit));
                    }
                    keyed.extend(std::iter::repeat_n(true, if e == '.' { unit } else { 3 * unit }));
                }
            }
        }
        keyed.extend(std::iter::repeat_n(false, (1.5 * rate) as usize));
        keyed
            .iter()
            .enumerate()
            .map(|(i, on)| if *on { amplitude * (2.0 * std::f64::consts::PI * hz * i as f64 / rate).sin() as f32 } else { 0.0 })
            .collect()
    }

    pub fn run(d: &mut dyn SignalDecoder, audio: &[f32], chunk: usize) -> String {
        audio.chunks(chunk).map(|c| d.process(c)).collect()
    }

    pub fn clean(s: &str) -> String {
        s.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// 1 − edit distance / length.
    pub fn accuracy(sent: &str, received: &str) -> f64 {
        let a: Vec<char> = sent.chars().collect();
        let b: Vec<char> = received.chars().collect();
        if a.is_empty() {
            return if b.is_empty() { 1.0 } else { 0.0 };
        }
        if b.is_empty() {
            return 0.0;
        }
        let mut prev: Vec<usize> = (0..=b.len()).collect();
        for i in 1..=a.len() {
            let mut cur = vec![i; b.len() + 1];
            for j in 1..=b.len() {
                cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + usize::from(a[i - 1] != b[j - 1]));
            }
            prev = cur;
        }
        (1.0 - prev[b.len()] as f64 / a.len() as f64).max(0.0)
    }

    const POWER: f64 = 0.5 * 0.5 / 2.0;

    #[test]
    fn decodes_at_minus_8_db() {
        let sent = "CQ TEST DE W1AW K";
        let clear = cw_audio(sent, 20.0, 800.0, 0.5, 1.0);
        let total: f64 = std::thread::scope(|s| {
            let hs: Vec<_> = (1001..1041u64)
                .map(|seed| {
                    let clear = &clear;
                    s.spawn(move || {
                        let audio = awgn(clear, -8.0, 12_000.0, seed, Some(POWER));
                        accuracy(sent, &clean(&run(&mut CwDecoder::new(800.0, 12_000.0), &audio, 1_024)))
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).sum()
        });
        assert!(total / 40.0 >= 0.95, "mean accuracy {}", total / 40.0);
    }

    #[test]
    fn decodes_across_speeds() {
        let sent = "CQ TEST DE W1AW K";
        for wpm in [8.0, 12.0, 35.0, 40.0] {
            let audio = awgn(&cw_audio(sent, wpm, 800.0, 0.5, 1.0), 10.0, 12_000.0, 11, Some(POWER));
            let text = clean(&run(&mut CwDecoder::new(800.0, 12_000.0), &audio, 1_024));
            assert!(accuracy(sent, &text) >= 0.95, "{wpm} WPM: '{text}'");
        }
    }

    #[test]
    fn recovers_after_a_long_carrier_and_follows_a_speed_change() {
        let sent = "CQ TEST DE W1AW K";
        let mut audio = vec![0.0; 12_000];
        audio.extend(tone(800.0, 3.0, 0.5, 12_000.0));
        audio.extend(cw_audio(sent, 20.0, 800.0, 0.5, 0.5));
        let text = clean(&run(&mut CwDecoder::new(800.0, 12_000.0), &awgn(&audio, 10.0, 12_000.0, 12, Some(POWER)), 1_024));
        assert!(accuracy(sent, &text) >= 0.95, "'{text}'");
        let (first, second) = ("CQ TEST DE W1AW K", "PARIS PARIS 73");
        let a = awgn(&cw_audio(first, 20.0, 800.0, 0.5, 1.0), 10.0, 12_000.0, 13, Some(POWER));
        let b = awgn(&cw_audio(second, 30.0, 800.0, 0.5, 0.3), 10.0, 12_000.0, 14, Some(POWER));
        let mut d = CwDecoder::new(800.0, 12_000.0);
        let ta = clean(&run(&mut d, &a, 1_024));
        let tb = clean(&run(&mut d, &b, 1_024));
        assert!(accuracy(first, &ta) >= 0.95, "'{ta}'");
        assert!(accuracy(second, &tb) >= 0.95, "'{tb}'");
    }

    #[test]
    fn two_signals_150_hz_apart_and_afc() {
        let mut mixed = cw_audio("PARIS PARIS", 20.0, 700.0, 0.5, 1.0);
        let b = cw_audio("TEST TEST", 18.0, 850.0, 0.5, 1.3);
        mixed.resize(mixed.len().max(b.len()), 0.0);
        for (m, v) in mixed.iter_mut().zip(&b) {
            *m += v;
        }
        let audio = awgn(&mixed, 10.0, 12_000.0, 2, Some(POWER));
        let ta = clean(&run(&mut CwDecoder::new(700.0, 12_000.0), &audio, 1_024));
        let tb = clean(&run(&mut CwDecoder::new(850.0, 12_000.0), &audio, 1_024));
        assert!(accuracy("PARIS PARIS", &ta) >= 0.95 && !ta.contains("TEST"), "'{ta}'");
        assert!(accuracy("TEST TEST", &tb) >= 0.95 && !tb.contains("PARIS"), "'{tb}'");
        // The AFC pulls a decoder started 6 Hz off onto the signal.
        let sent = "CQ CQ CQ DE W1AW W1AW K CQ CQ CQ DE W1AW K";
        let audio = awgn(&cw_audio(sent, 20.0, 806.0, 0.5, 1.0), 10.0, 12_000.0, 21, Some(POWER));
        let mut d = CwDecoder::new(800.0, 12_000.0);
        let text = clean(&run(&mut d, &audio, 1_024));
        assert!((d.frequency_hz() - 806.0).abs() < 2.0, "{} Hz", d.frequency_hz());
        assert!(accuracy(sent, &text) >= 0.95, "'{text}'");
    }

    #[test]
    fn noise_gives_no_text_and_chunking_does_not_matter() {
        let text = run(&mut CwDecoder::new(800.0, 12_000.0), &noise(60.0, 0.05, 3, 12_000.0), 1_024);
        assert!(text.is_empty(), "{} characters: '{text}'", text.len());
        let sent = "CQ TEST DE W1AW K";
        let audio = awgn(&cw_audio(sent, 25.0, 800.0, 0.5, 1.0), 12.0, 12_000.0, 31, Some(POWER));
        let a = clean(&run(&mut CwDecoder::new(800.0, 12_000.0), &audio, 1_024));
        let b = clean(&run(&mut CwDecoder::new(800.0, 12_000.0), &audio, 333));
        assert_eq!(a, sent);
        assert_eq!(b, sent);
        let mut d = CwDecoder::new(800.0, 12_000.0);
        run(&mut d, &audio, 1_024);
        assert!(["CW 24WPM", "CW 25WPM", "CW 26WPM"].contains(&d.submode().as_str()), "{}", d.submode());
        assert!(short_cluster(&[60.0, 62.0, 58.0, 61.0, 59.0, 63.0, 60.0, 62.0]).is_none());
        assert!((short_cluster(&[60.0, 180.0, 62.0, 175.0, 58.0, 185.0, 61.0, 420.0]).unwrap() - 60.0).abs() < 8.0);
    }
}
