//! PSK31 (BPSK31 and QPSK31): one decoder per signal at its own audio frequency, detecting which of
//! the two it is (a port of the Mac app's PSK31SignalDecoder).
//!
//! 1. NCO mix to baseband; 12 kHz → 1.5 kHz → 500 Hz (16 samples a symbol); the second stage is the
//!    channel filter (−6 dB at ±65 Hz).
//! 2. Matched filter: the transmit pulse, a raised cosine two symbols long.
//! 3. Gardner timing with interpolation, supervised by a feed-forward Oerder–Meyr estimate.
//! 4. A Costas loop (BPSK) and a fourth-power loop (QPSK) side by side; while the active mode's
//!    squelch is open its loop frequency feeds the NCO (AFC).
//! 5. Acquisition and presence: FFTs of z² and z⁴ over the last second find the carrier line.
//! 6. BPSK: a two-state maximum-likelihood sequence detector, then differential decoding. QPSK: the
//!    neighbours' interference cancelled, the differential phase into a K = 5 Viterbi decoder (both
//!    phase senses).
//! 7. Varicode: a character ends at "00".
//!
//! The squelch wants a carrier line, a good constellation fit, the 31.25 Hz symbol clock in the
//! envelope, few near-zero symbols and balanced points (which rejects CW and other keyed carriers).

use crate::SignalDecoder;
use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use sf_dsp::rx::fir::{Decimator, lowpass, tap_count};
use sf_dsp::rx::nco::Nco;
use std::f32::consts::PI as PI32;
use std::f64::consts::PI;
use std::sync::Arc;

pub const LOCK_RANGE_HZ: f64 = 15.0;
const SYMBOL_RATE: f64 = 31.25;
const STAGE1_RATE: f64 = 1_500.0;
const BASEBAND_TARGET: f64 = 500.0;
const CHANNEL_CUTOFF_HZ: f64 = 65.0;
const CHANNEL_TRANSITION_HZ: f64 = 50.0;
const PRESENCE_ON: f32 = 18.0;
const PRESENCE_OFF: f32 = 10.0;
const SIDELINE_PARENT_HEIGHT: f32 = 8.0;
const ABSENT_LINE: f32 = 4.0;
const MISPLACED_ESTIMATES: u32 = 3;
const FLICKER_SYMBOLS: i64 = 64;
const RETURN_AFTER_SECONDS: f64 = 5.0;
const JUMP_MIN_HZ: f64 = 1.0;
const TIMING_FAST_GAIN: f64 = 0.3;
const TIMING_SLOW_GAIN: f64 = 0.12;
const FAST_SYMBOLS: i32 = 64;
const LOOP_FAST_HZ: f64 = 4.0;
const LOOP_SLOW_HZ: f64 = 2.0;
const AFC_TRANSFER: f64 = 0.05;
const CLOCK_LINE_MIN: f32 = 0.012;
const CHAR_FIT_BPSK: f32 = 0.35;
const CHAR_FIT_QPSK: f32 = 0.35;
const RECOVERY_FIT: f32 = 0.6;
const RECOVERY_SETTLE: i64 = 8;
const START_MARGIN: i64 = 2;
const MODE_WINDOW: usize = 64;
const MODE_EVERY: i64 = 8;
const HISTORY_RING: usize = 256;

fn cis(a: f32) -> Complex32 {
    Complex32::new(a.cos(), a.sin())
}

fn wrap(a: f32) -> f32 {
    let mut x = a;
    while x > PI32 {
        x -= 2.0 * PI32;
    }
    while x < -PI32 {
        x += 2.0 * PI32;
    }
    x
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Bpsk,
    Qpsk,
}

#[derive(Clone, Copy, Debug)]
struct DecodedChar {
    ascii: u8,
    start: i64,
    end: i64,
    fit: f32,
    gated: bool,
    passed: bool,
}

pub struct Psk31Decoder {
    sample_rate: f64,
    origin_hz: f64,
    tuned_hz: f64,
    nco: Nco,
    stage1: Decimator<Complex32>,
    stage2: Decimator<Complex32>,
    baseband_rate: f64,
    samples_per_symbol: f64,
    matched: Vec<f32>,
    scratch: Vec<Complex32>,
    mid1: Vec<Complex32>,
    baseband: Vec<Complex32>,
    mf_in: Vec<Complex32>,
    mf_in_head: usize,
    mf_out: [Complex32; 64],
    mf_count: i64,
    next_strobe: f64,
    om_sum: Complex32,
    om_mean: f32,
    om_phasor: Complex32,
    om_step: Complex32,
    om_disagree: i32,
    y_prev: Complex32,
    fast_left: i32,
    power: f32,
    low_ring: [bool; 32],
    low_count: i32,
    clocked: bool,
    symbol_index: i64,
    theta2: f32,
    omega2: f32,
    theta4: f32,
    omega4: f32,
    lines: CarrierLineScanner,
    present: bool,
    line2_at_zero: f32,
    line4_at_zero: f32,
    inconsistent2: u32,
    inconsistent4: u32,
    candidate_hz: f64,
    absent_since: i64,
    absent_estimates: i64,
    acquired_at: i64,
    bpsk: BpskSequenceDetector,
    z_ring: [Complex32; 64],
    amp_a: f32,
    isi_c: f32,
    bpsk_varicode: VaricodeAssembler,
    bpsk_squelch: Squelch,
    bpsk_balance: Balance,
    bpsk_fit: Vec<f32>,
    viterbi: QpskViterbi,
    qpsk_varicode: VaricodeAssembler,
    qpsk_squelch: Squelch,
    qpsk_balance: Balance,
    viterbi_inverted: QpskViterbi,
    qpsk_varicode_inverted: VaricodeAssembler,
    sense_gain: f32,
    inverted_gain: f32,
    qpsk_fit: Vec<f32>,
    qpsk_odd: Vec<bool>,
    amp_a4: f32,
    isi_c4: f32,
    r4_history: [Complex32; 4],
    cleaned_prev: Complex32,
    mode: Mode,
    dist2: [f32; MODE_WINDOW],
    dist4: [f32; MODE_WINDOW],
    zero_shift: [bool; MODE_WINDOW],
    sum2: f32,
    sum4: f32,
    zeros: i32,
    mode_filled: usize,
    valid_run: usize,
    bpsk_history: Vec<DecodedChar>,
    qpsk_history: Vec<DecodedChar>,
    last_emitted_end: i64,
    last_was_cr: bool,
    output: String,
}

fn make_decimators(sample_rate: f64, f1: usize, f2: usize) -> (Decimator<Complex32>, Decimator<Complex32>) {
    let rate1 = sample_rate / f1 as f64;
    let taps1 = tap_count((rate1 - 240.0).max(100.0) / sample_rate, 1023);
    let s1 = Decimator::new(lowpass(taps1.max(f1), 0.5 * rate1 / sample_rate), f1);
    let taps2 = tap_count(CHANNEL_TRANSITION_HZ / rate1, 1023);
    let s2 = Decimator::new(lowpass(taps2.max(f2), CHANNEL_CUTOFF_HZ / rate1), f2);
    (s1, s2)
}

/// Second-order loop gains for a noise bandwidth, damping 0.707, at the symbol rate.
fn loop_gains(bandwidth_hz: f64) -> (f32, f32) {
    let zeta = 0.707;
    let bt = bandwidth_hz / SYMBOL_RATE;
    let theta_n = bt / (zeta + 1.0 / (4.0 * zeta));
    let denom = 1.0 + 2.0 * zeta * theta_n + theta_n * theta_n;
    ((4.0 * zeta * theta_n / denom) as f32, (4.0 * theta_n * theta_n / denom) as f32)
}

impl Psk31Decoder {
    pub fn new(frequency_hz: f64, sample_rate: f64) -> Self {
        let f1 = ((sample_rate / STAGE1_RATE).round() as usize).max(1);
        let rate1 = sample_rate / f1 as f64;
        let f2 = ((rate1 / BASEBAND_TARGET).round() as usize).max(1);
        let baseband_rate = rate1 / f2 as f64;
        let samples_per_symbol = baseband_rate / SYMBOL_RATE;
        let (stage1, stage2) = make_decimators(sample_rate, f1, f2);
        let half = samples_per_symbol.round() as i32;
        let mut h: Vec<f32> = (-half..=half).map(|i| (0.5 * (1.0 + (PI * i as f64 / half as f64).cos())) as f32).collect();
        let sum: f32 = h.iter().sum();
        h.iter_mut().for_each(|v| *v /= sum);
        let w = -2.0 * PI / samples_per_symbol;
        Self {
            sample_rate,
            origin_hz: frequency_hz,
            tuned_hz: frequency_hz,
            nco: Nco::new(-frequency_hz, sample_rate),
            stage1,
            stage2,
            baseband_rate,
            samples_per_symbol,
            mf_in: vec![Complex32::new(0.0, 0.0); h.len()],
            matched: h,
            scratch: Vec::new(),
            mid1: Vec::new(),
            baseband: Vec::new(),
            mf_in_head: 0,
            mf_out: [Complex32::new(0.0, 0.0); 64],
            mf_count: 0,
            next_strobe: samples_per_symbol,
            om_sum: Complex32::new(0.0, 0.0),
            om_mean: 0.0,
            om_phasor: Complex32::new(1.0, 0.0),
            om_step: Complex32::new(w.cos() as f32, w.sin() as f32),
            om_disagree: 0,
            y_prev: Complex32::new(0.0, 0.0),
            fast_left: FAST_SYMBOLS,
            power: 1e-12,
            low_ring: [false; 32],
            low_count: 0,
            clocked: false,
            symbol_index: 0,
            theta2: 0.0,
            omega2: 0.0,
            theta4: 0.0,
            omega4: 0.0,
            lines: CarrierLineScanner::new(baseband_rate),
            present: false,
            line2_at_zero: 0.0,
            line4_at_zero: 0.0,
            inconsistent2: 0,
            inconsistent4: 0,
            candidate_hz: f64::NAN,
            absent_since: i64::MIN,
            absent_estimates: 0,
            acquired_at: i64::MIN,
            bpsk: BpskSequenceDetector::default(),
            z_ring: [Complex32::new(0.0, 0.0); 64],
            amp_a: 0.0,
            isi_c: 0.0,
            bpsk_varicode: VaricodeAssembler::default(),
            bpsk_squelch: Squelch::default(),
            bpsk_balance: Balance::new(64),
            bpsk_fit: vec![0.0; HISTORY_RING],
            viterbi: QpskViterbi::default(),
            qpsk_varicode: VaricodeAssembler::default(),
            qpsk_squelch: Squelch::default(),
            qpsk_balance: Balance::new(64),
            viterbi_inverted: QpskViterbi::default(),
            qpsk_varicode_inverted: VaricodeAssembler::default(),
            sense_gain: 0.0,
            inverted_gain: 0.0,
            qpsk_fit: vec![0.0; HISTORY_RING],
            qpsk_odd: vec![false; HISTORY_RING],
            amp_a4: 0.0,
            isi_c4: 0.0,
            r4_history: [Complex32::new(0.0, 0.0); 4],
            cleaned_prev: Complex32::new(0.0, 0.0),
            mode: Mode::Bpsk,
            dist2: [0.0; MODE_WINDOW],
            dist4: [0.0; MODE_WINDOW],
            zero_shift: [false; MODE_WINDOW],
            sum2: 0.0,
            sum4: 0.0,
            zeros: 0,
            mode_filled: 0,
            valid_run: 0,
            bpsk_history: Vec::new(),
            qpsk_history: Vec::new(),
            last_emitted_end: i64::MIN,
            last_was_cr: false,
            output: String::new(),
        }
    }

    fn active_squelch_open(&self) -> bool {
        match self.mode {
            Mode::Bpsk => self.bpsk_squelch.open,
            Mode::Qpsk => self.qpsk_squelch.open,
        }
    }

    fn baseband_sample(&mut self, z: Complex32) {
        if self.lines.push(z) {
            self.analyse_carrier_line();
        }
        // Matched filter.
        let n = self.mf_in.len();
        self.mf_in[self.mf_in_head] = z;
        self.mf_in_head = (self.mf_in_head + 1) % n;
        let mut acc = Complex32::new(0.0, 0.0);
        let mut idx = self.mf_in_head;
        for &h in &self.matched {
            acc += self.mf_in[idx] * h;
            idx += 1;
            if idx == n {
                idx = 0;
            }
        }
        self.mf_out[(self.mf_count & 63) as usize] = acc;
        // Oerder–Meyr: the symbol-rate line of |MF|², over about 64 symbols.
        let a = (1.0 / (64.0 * self.samples_per_symbol)) as f32;
        let p = acc.norm_sqr();
        self.om_sum += (self.om_phasor * p - self.om_sum) * a;
        self.om_mean += a * (p - self.om_mean);
        self.om_phasor *= self.om_step;
        if self.mf_count & 255 == 0 {
            self.om_phasor /= self.om_phasor.norm();
        }
        self.mf_count += 1;
        let newest = (self.mf_count - 1) as f64;
        while self.next_strobe <= newest {
            let y = self.interpolate(self.next_strobe);
            let mid = self.interpolate(self.next_strobe - self.samples_per_symbol / 2.0);
            self.symbol(y, mid);
        }
    }

    fn interpolate(&self, x: f64) -> Complex32 {
        let clamped = x.max((self.mf_count - 60) as f64);
        let i = clamped.floor() as i64;
        let f = (clamped - i as f64) as f32;
        let a = self.mf_out[(i & 63) as usize];
        let b = self.mf_out[((i + 1) & 63) as usize];
        a + (b - a) * f
    }

    fn symbol(&mut self, y: Complex32, mid: Complex32) {
        let k = self.symbol_index;
        self.symbol_index += 1;
        let was_open = self.active_squelch_open();
        // PSK31 symbols never fall near zero; keyed carriers spend a quarter or more there.
        let low = y.norm_sqr() < 0.1 * self.power;
        let slot = (k & 31) as usize;
        if self.low_ring[slot] {
            self.low_count -= 1;
        }
        self.low_ring[slot] = low;
        if low {
            self.low_count += 1;
        }
        self.power += (y.norm_sqr() - self.power) / 32.0;
        self.clocked = self.om_sum.norm() >= CLOCK_LINE_MIN * self.om_mean;
        let p = self.power.max(1e-20);
        self.supervise_timing();
        // Gardner timing error, normalised by the symbol power.
        let diff = y - self.y_prev;
        let e = ((diff.re * mid.re + diff.im * mid.im) / p) as f64;
        let gain = if self.fast_left > 0 { TIMING_FAST_GAIN } else { TIMING_SLOW_GAIN };
        self.next_strobe += self.samples_per_symbol + (-gain * e).clamp(-1.5, 1.5);
        self.y_prev = y;
        if self.fast_left > 0 {
            self.fast_left -= 1;
        }
        // Carrier loops.
        let (alpha, beta) = loop_gains(if self.fast_left > 0 { LOOP_FAST_HZ } else { LOOP_SLOW_HZ });
        let r2 = y * cis(-self.theta2);
        let e2 = (r2.re * r2.im / p).clamp(-1.0, 1.0);
        self.theta2 = wrap(self.theta2 + self.omega2 + alpha * e2);
        self.omega2 += beta * e2;
        let r4 = y * cis(-self.theta4);
        let r4sq = r4 * r4;
        let e4 = ((r4sq * r4sq).im / (4.0 * p * p)).clamp(-1.0, 1.0);
        self.theta4 = wrap(self.theta4 + self.omega4 + alpha * e4);
        self.omega4 += beta * e4;
        if !self.present {
            self.omega2 *= 0.9;
            self.omega4 *= 0.9;
        }
        // BPSK fit: how tightly the symbol sits on the 0/180° axis.
        let m2 = r2.norm_sqr();
        let q2 = if m2 > 1e-20 { (r2.re * r2.re - r2.im * r2.im) / m2 } else { 0.0 };
        self.bpsk_fit[(k as usize) & (HISTORY_RING - 1)] = q2;
        let confident = r2.re * r2.re > 0.25 * p;
        self.bpsk_balance.push(confident.then_some(if r2.re > 0.0 { 0 } else { 2 }));
        let balanced = self.bpsk_balance.is_balanced();
        self.bpsk_squelch.update(q2, self.present, self.low_count, self.clocked, balanced, k);
        self.transfer_afc();
        self.bpsk_path(r2, k);
        self.qpsk_path(r4, k);
        if !was_open && self.active_squelch_open() {
            self.recover_on_open(k);
        }
        if k % MODE_EVERY == 0 {
            self.decide_mode(k);
        }
    }

    fn recover_on_open(&mut self, k: i64) {
        if self.acquired_at == i64::MIN {
            return;
        }
        let history = if self.mode == Mode::Bpsk { self.bpsk_history.clone() } else { self.qpsk_history.clone() };
        for ch in history {
            if ch.gated && self.recoverable(&ch) && ch.end > self.last_emitted_end && ch.end >= k - 3 * MODE_WINDOW as i64 / 2 {
                self.emit(&ch);
            }
        }
    }

    fn mark_acquired(&mut self, since: Option<i64>) {
        self.acquired_at = since.map(|s| s + START_MARGIN - RECOVERY_SETTLE).unwrap_or(self.symbol_index);
        self.fast_left = FAST_SYMBOLS;
        self.bpsk_balance.reset();
        self.qpsk_balance.reset();
    }

    fn signal_start(&self) -> Option<i64> {
        let k = self.symbol_index;
        let mut j = k;
        while j - 6 >= (k - 96).max(0) && mean_fit(&self.bpsk_fit, j - 6, j - 1) >= 0.45 {
            j -= 1;
        }
        (j < k - 8).then_some(j)
    }

    fn settled(&self, ch: &DecodedChar) -> bool {
        self.acquired_at != i64::MIN && ch.start >= self.acquired_at + RECOVERY_SETTLE
    }

    fn recoverable(&self, ch: &DecodedChar) -> bool {
        self.settled(ch) && ch.fit >= RECOVERY_FIT
    }

    fn supervise_timing(&mut self) {
        if !self.present || self.om_sum.norm_sqr() <= 0.0 {
            self.om_disagree = 0;
            return;
        }
        let sps = self.samples_per_symbol;
        let n0 = -(self.om_sum.im.atan2(self.om_sum.re) as f64) / (2.0 * PI) * sps;
        let mut diff = (n0 - self.next_strobe) % sps;
        if diff > sps / 2.0 {
            diff -= sps;
        } else if diff < -sps / 2.0 {
            diff += sps;
        }
        self.om_disagree = if diff.abs() > sps / 4.0 { self.om_disagree + 1 } else { 0 };
        if self.om_disagree >= 8 {
            self.next_strobe += diff;
            self.om_disagree = 0;
            self.fast_left = self.fast_left.max(FAST_SYMBOLS / 2);
        }
    }

    fn transfer_afc(&mut self) {
        if !self.active_squelch_open() {
            return;
        }
        let omega = if self.mode == Mode::Bpsk { self.omega2 } else { self.omega4 };
        let step = omega as f64 * AFC_TRANSFER * SYMBOL_RATE / (2.0 * PI);
        let target = (self.tuned_hz + step).clamp(self.origin_hz - LOCK_RANGE_HZ, self.origin_hz + LOCK_RANGE_HZ);
        if target != self.tuned_hz {
            self.tuned_hz = target;
            self.nco.set(-self.tuned_hz, self.sample_rate);
        }
    }

    fn bpsk_path(&mut self, r: Complex32, k: i64) {
        if self.amp_a <= 0.0 {
            self.amp_a = self.power.sqrt() * 0.75;
            self.isi_c = self.amp_a / 6.0;
        }
        self.z_ring[(k & 63) as usize] = r;
        let Some(d) = self.bpsk.push(r.re, self.isi_c) else { return };
        let j = k - BpskSequenceDetector::DEPTH as i64;
        let z = self.z_ring[(j & 63) as usize];
        let neighbours = d.previous + d.next;
        let err = z.re - (self.amp_a * d.current + self.isi_c * neighbours);
        self.amp_a = (self.amp_a + 0.02 * err * d.current).max(1e-12);
        self.isi_c = (self.isi_c + 0.01 * err * neighbours).clamp(0.0, 0.3 * self.amp_a);
        let bit = d.current == d.previous;
        if let Some((ascii, start, end)) = self.bpsk_varicode.push(bit, j) {
            let fit = mean_fit(&self.bpsk_fit, start - 1, end);
            let ch = DecodedChar { ascii, start, end, fit, gated: fit >= CHAR_FIT_BPSK, passed: false };
            self.record(ch, Mode::Bpsk);
        }
    }

    fn qpsk_path(&mut self, r: Complex32, k: i64) {
        self.r4_history[(k & 3) as usize] = r;
        if k < 2 {
            return;
        }
        if self.amp_a4 <= 0.0 {
            self.amp_a4 = self.power.sqrt() * 0.75;
            self.isi_c4 = self.amp_a4 / 6.0;
        }
        let j = k - 1;
        let raw = self.r4_history[(j & 3) as usize];
        let mine = nearest_axis(raw);
        let around = nearest_axis(self.r4_history[((j - 1) & 3) as usize]) + nearest_axis(r);
        let cleaned = raw - around * self.isi_c4;
        let err = raw - (mine * self.amp_a4 + around * self.isi_c4);
        self.amp_a4 = (self.amp_a4 + 0.02 * (err.re * mine.re + err.im * mine.im)).max(1e-12);
        self.isi_c4 = (self.isi_c4 + 0.01 * (err.re * around.re + err.im * around.im)).clamp(0.0, 0.3 * self.amp_a4);
        let m = cleaned.norm_sqr();
        let sq = cleaned * cleaned;
        let q4 = if m > 1e-20 { (sq * sq).re / (m * m) } else { 0.0 };
        let slot = (j as usize) & (HISTORY_RING - 1);
        self.qpsk_fit[slot] = q4;
        self.qpsk_balance.push((m > 0.25 * self.power).then(|| axis_index(cleaned)));
        let balanced = self.qpsk_balance.is_balanced();
        self.qpsk_squelch.update(q4, self.present, self.low_count, self.clocked, balanced, j);
        let d = cleaned * self.cleaned_prev.conj() / self.power.max(1e-20);
        self.cleaned_prev = cleaned;
        self.update_mode_statistics(d.im.atan2(d.re), j);
        self.valid_run = if (self.qpsk_squelch.open || self.bpsk_squelch.open) && self.present { self.valid_run + 1 } else { 0 };
        self.qpsk_odd[slot] = d.im.abs() > d.re.abs();
        let bit = self.viterbi.push(d);
        let bit_inverted = self.viterbi_inverted.push(d.conj());
        self.sense_gain += (self.viterbi.last_gain - self.sense_gain) / 32.0;
        self.inverted_gain += (self.viterbi_inverted.last_gain - self.inverted_gain) / 32.0;
        let b = j - QpskViterbi::DELAY as i64;
        let use_inverted = self.inverted_gain > self.sense_gain;
        let normal = bit.and_then(|x| self.qpsk_varicode.push(x, b));
        let inverted = bit_inverted.and_then(|x| self.qpsk_varicode_inverted.push(x, b));
        if let Some((ascii, start, end)) = if use_inverted { inverted } else { normal } {
            let fit = mean_fit(&self.qpsk_fit, start, end + 4);
            let odd = (start..=end + 4).filter(|i| self.qpsk_odd[(*i as usize) & (HISTORY_RING - 1)]).count();
            let span = end + 5 - start;
            let gated = fit >= CHAR_FIT_QPSK && odd as f32 >= 0.1 * span as f32;
            self.record(DecodedChar { ascii, start, end, fit, gated, passed: false }, Mode::Qpsk);
        }
    }

    fn update_mode_statistics(&mut self, psi: f32, k: i64) {
        let slot = (k as usize) % MODE_WINDOW;
        let half = PI32 / 2.0;
        let a2 = psi - (psi / PI32).round() * PI32;
        let a4 = psi - (psi / half).round() * half;
        let z = psi.abs() < PI32 / 4.0;
        if self.mode_filled >= MODE_WINDOW {
            self.sum2 -= self.dist2[slot];
            self.sum4 -= self.dist4[slot];
            if self.zero_shift[slot] {
                self.zeros -= 1;
            }
        } else {
            self.mode_filled += 1;
        }
        self.dist2[slot] = a2 * a2;
        self.dist4[slot] = a4 * a4;
        self.zero_shift[slot] = z;
        self.sum2 += a2 * a2;
        self.sum4 += a4 * a4;
        if z {
            self.zeros += 1;
        }
    }

    fn decide_mode(&mut self, k: i64) {
        if !self.present || self.valid_run < MODE_WINDOW {
            return;
        }
        let n = MODE_WINDOW as f32;
        let (s2, s4) = (self.sum2 / n, self.sum4 / n);
        match self.mode {
            Mode::Bpsk
                if s2 > 0.5 && s4 < 0.06 && s4 < s2 / 8.0 && self.line4_at_zero >= PRESENCE_ON && self.line2_at_zero < PRESENCE_ON =>
            {
                self.switch_mode(Mode::Qpsk, k)
            }
            Mode::Qpsk if s2 < 0.25 && self.zeros as f32 > 0.1 * n => self.switch_mode(Mode::Bpsk, k),
            _ => {}
        }
    }

    fn switch_mode(&mut self, mode: Mode, k: i64) {
        self.mode = mode;
        let history = if mode == Mode::Bpsk { self.bpsk_history.clone() } else { self.qpsk_history.clone() };
        for ch in history {
            if ch.passed && ch.end > self.last_emitted_end && ch.end >= k - 3 * MODE_WINDOW as i64 / 2 {
                self.emit(&ch);
            }
        }
    }

    fn record(&mut self, mut c: DecodedChar, path: Mode) {
        let squelch = if path == Mode::Bpsk { &self.bpsk_squelch } else { &self.qpsk_squelch };
        c.passed = c.gated && squelch.open && (c.start >= squelch.opened_at || self.settled(&c));
        let history = if path == Mode::Bpsk { &mut self.bpsk_history } else { &mut self.qpsk_history };
        history.push(c);
        if history.len() > 16 {
            history.remove(0);
        }
        if path == self.mode && c.passed && c.end > self.last_emitted_end {
            self.emit(&c);
        }
    }

    fn emit(&mut self, ch: &DecodedChar) {
        self.last_emitted_end = ch.end;
        let a = ch.ascii;
        if a == 13 || a == 10 {
            if !(a == 10 && self.last_was_cr) {
                self.output.push('\n');
            }
            self.last_was_cr = a == 13;
            return;
        }
        self.last_was_cr = false;
        if (32..127).contains(&a) {
            self.output.push(a as char);
        }
    }

    // MARK: Carrier line (acquisition and presence)

    fn analyse_carrier_line(&mut self) {
        let mean_power = self.lines.mean_power();
        let was_present = self.present;
        if mean_power <= 1e-24 {
            self.present = false;
            if was_present {
                self.absent_since = self.symbol_index;
            }
            return;
        }
        let scale = 1.0 / mean_power;
        let range = LOCK_RANGE_HZ + 3.0;
        let s2 = self.lines.scan(2, scale, 2.0 * range, SYMBOL_RATE, SIDELINE_PARENT_HEIGHT);
        let s4 = self.lines.scan(4, scale * scale, 4.0 * range, SYMBOL_RATE, SIDELINE_PARENT_HEIGHT);
        self.line2_at_zero = s2.near_zero;
        self.line4_at_zero = s4.near_zero;
        let on2 = s2.height >= PRESENCE_ON;
        let on4 = s4.height >= PRESENCE_ON;
        let agree = (s2.offset_hz / 2.0 - s4.offset_hz / 4.0).abs() < 0.5;
        let use_fourth = on4 && (!on2 || (!agree && s4.height > 4.0 * s2.height));
        let offset = if use_fourth { s4.offset_hz / 4.0 } else { s2.offset_hz / 2.0 };
        let carrier_here = s2.near_zero >= PRESENCE_ON || s4.near_zero >= PRESENCE_ON;
        let out_of_range = (use_fourth || on2) && (self.tuned_hz + offset - self.origin_hz).abs() > LOCK_RANGE_HZ + 1.0 && !carrier_here;
        if out_of_range {
            if self.present {
                self.bpsk_squelch.force_close();
                self.qpsk_squelch.force_close();
            }
            self.present = false;
        } else if !self.present && (on2 || on4) {
            self.present = true;
            let brief = self.absent_since != i64::MIN && self.symbol_index - self.absent_since < FLICKER_SYMBOLS;
            if !self.bpsk_squelch.open && !self.qpsk_squelch.open && !brief {
                let start = self.signal_start();
                self.mark_acquired(start);
            }
        } else if self.present && s2.height < PRESENCE_OFF && s4.height < PRESENCE_OFF {
            self.present = false;
        }
        if was_present && !self.present {
            self.absent_since = self.symbol_index;
        }
        if !self.present {
            self.inconsistent2 = 0;
            self.inconsistent4 = 0;
            self.candidate_hz = f64::NAN;
            self.absent_estimates += 1;
            if self.absent_estimates == (RETURN_AFTER_SECONDS * self.baseband_rate) as i64 / CarrierLineScanner::HOP as i64
                && self.tuned_hz != self.origin_hz
            {
                self.tuned_hz = self.origin_hz;
                self.nco.set(-self.tuned_hz, self.sample_rate);
                self.omega2 = 0.0;
                self.omega4 = 0.0;
            }
            return;
        }
        self.absent_estimates = 0;
        let misplaced = |s: &LineScan| s.near_zero < ABSENT_LINE && s.global >= PRESENCE_ON;
        let quad_misplaced = misplaced(&s4) || (on2 && (s2.offset_hz / 2.0).abs() >= 1.5 && s2.height >= s4.height);
        self.inconsistent2 = if self.bpsk_squelch.open && misplaced(&s2) { self.inconsistent2 + 1 } else { 0 };
        self.inconsistent4 = if self.qpsk_squelch.open && quad_misplaced { self.inconsistent4 + 1 } else { 0 };
        if self.inconsistent2 >= MISPLACED_ESTIMATES {
            self.bpsk_squelch.force_close();
            self.omega2 = 0.0;
            self.inconsistent2 = 0;
        }
        if self.inconsistent4 >= MISPLACED_ESTIMATES {
            self.qpsk_squelch.force_close();
            self.omega4 = 0.0;
            self.inconsistent4 = 0;
        }
        let bpsk_holds = self.bpsk_squelch.open && !misplaced(&s2);
        let qpsk_holds = self.qpsk_squelch.open && !quad_misplaced;
        if bpsk_holds || qpsk_holds || !(use_fourth || on2) {
            return;
        }
        let residual = (offset * 2.0 * PI / SYMBOL_RATE) as f32;
        if offset.abs() < JUMP_MIN_HZ {
            self.omega2 = residual;
            self.omega4 = residual;
            return;
        }
        let target = (self.tuned_hz + offset).clamp(self.origin_hz - LOCK_RANGE_HZ, self.origin_hz + LOCK_RANGE_HZ);
        if target == self.tuned_hz {
            return;
        }
        let agrees = (target - self.candidate_hz).abs() < 1.0;
        self.candidate_hz = target;
        if !agrees {
            return;
        }
        self.tuned_hz = target;
        self.nco.set(-self.tuned_hz, self.sample_rate);
        self.omega2 = 0.0;
        self.omega4 = 0.0;
        self.mark_acquired(None);
        self.lines.invalidate((self.baseband_rate * 0.1) as i64);
    }
}

fn axis_index(r: Complex32) -> u8 {
    if r.re.abs() >= r.im.abs() {
        if r.re >= 0.0 { 0 } else { 2 }
    } else if r.im >= 0.0 {
        1
    } else {
        3
    }
}

fn nearest_axis(r: Complex32) -> Complex32 {
    if r.re.abs() >= r.im.abs() {
        Complex32::new(if r.re >= 0.0 { 1.0 } else { -1.0 }, 0.0)
    } else {
        Complex32::new(0.0, if r.im >= 0.0 { 1.0 } else { -1.0 })
    }
}

fn mean_fit(ring: &[f32], from: i64, to: i64) -> f32 {
    if to < from || to - from >= HISTORY_RING as i64 {
        return 0.0;
    }
    let sum: f32 = (from..=to).map(|i| ring[(i as usize) & (HISTORY_RING - 1)]).sum();
    sum / (to - from + 1) as f32
}

impl SignalDecoder for Psk31Decoder {
    fn frequency_hz(&self) -> f64 {
        if !self.active_squelch_open() {
            return self.tuned_hz;
        }
        let omega = if self.mode == Mode::Bpsk { self.omega2 } else { self.omega4 };
        self.tuned_hz + omega as f64 * SYMBOL_RATE / (2.0 * PI)
    }

    fn submode(&self) -> String {
        if self.mode == Mode::Qpsk { "QPSK31".into() } else { "BPSK31".into() }
    }

    fn process(&mut self, audio: &[f32]) -> String {
        if audio.is_empty() {
            return String::new();
        }
        self.output.clear();
        self.scratch.clear();
        self.scratch.extend(audio.iter().map(|v| Complex32::new(*v, 0.0)));
        self.nco.mix(&mut self.scratch);
        self.mid1.clear();
        self.stage1.process(&self.scratch, &mut self.mid1);
        self.baseband.clear();
        self.stage2.process(&self.mid1, &mut self.baseband);
        let bb = std::mem::take(&mut self.baseband);
        for &z in &bb {
            self.baseband_sample(z);
        }
        self.baseband = bb;
        std::mem::take(&mut self.output)
    }

    fn reset(&mut self) {
        *self = Self::new(self.origin_hz, self.sample_rate);
    }
}

// MARK: The squelch and balance

#[derive(Default)]
struct Squelch {
    open: bool,
    opened_at: i64,
    average: f32,
    good_run: u32,
}

impl Squelch {
    fn force_close(&mut self) {
        self.open = false;
        self.average = self.average.min(0.0);
        self.good_run = 0;
    }

    fn update(&mut self, q: f32, present: bool, low_symbols: i32, clocked: bool, balanced: bool, symbol: i64) {
        self.average += (q - self.average) / 12.0;
        self.good_run = if q > 0.5 { self.good_run + 1 } else { 0 };
        if self.open {
            let line_lost = !present && self.average < 0.7;
            if line_lost || !clocked || !balanced || self.average < 0.3 || low_symbols > 8 {
                self.open = false;
            }
        } else if present && clocked && balanced && self.average > 0.5 && self.good_run >= 8 && low_symbols <= 4 {
            self.open = true;
            self.opened_at = symbol;
        }
    }
}

/// Which constellation point each recent confident symbol sat on, over a sliding window.
struct Balance {
    ring: Vec<i8>,
    head: usize,
    counts: [i32; 4],
}

impl Balance {
    fn new(window: usize) -> Self {
        Self { ring: vec![-1; window], head: 0, counts: [0; 4] }
    }

    fn push(&mut self, point: Option<u8>) {
        let old = self.ring[self.head];
        if old >= 0 {
            self.counts[old as usize] -= 1;
        }
        let new = point.map(|p| p as i8).unwrap_or(-1);
        self.ring[self.head] = new;
        if new >= 0 {
            self.counts[new as usize] += 1;
        }
        self.head = (self.head + 1) % self.ring.len();
    }

    /// At least 8 confident symbols, a tenth of them off the busiest point.
    fn is_balanced(&self) -> bool {
        let total: i32 = self.counts.iter().sum();
        total >= 8 && (total - self.counts.iter().max().copied().unwrap_or(0)) as f64 >= 0.1 * total as f64
    }

    fn reset(&mut self) {
        self.ring.fill(-1);
        self.counts = [0; 4];
        self.head = 0;
    }
}

// MARK: BPSK sequence detection

#[derive(Default)]
struct BpskSequenceDetector {
    metric: (f32, f32),
    survivor: (u32, u32),
    pushed: usize,
}

struct Decision {
    previous: f32,
    current: f32,
    next: f32,
}

impl BpskSequenceDetector {
    const DEPTH: usize = 12;

    fn push(&mut self, z: f32, c: f32) -> Option<Decision> {
        let (pp, pm) = (self.metric.0 + z - c, self.metric.1 + z + c);
        let (mp, mm) = (self.metric.0 - z + c, self.metric.1 - z - c);
        let (new_plus, surv_plus) = if pp >= pm { (pp, self.survivor.0 << 1) } else { (pm, self.survivor.1 << 1) };
        let (new_minus, surv_minus) = if mp >= mm { (mp, self.survivor.0 << 1 | 1) } else { (mm, self.survivor.1 << 1 | 1) };
        let top = new_plus.max(new_minus);
        self.metric = (new_plus - top, new_minus - top);
        self.survivor = (surv_plus, surv_minus);
        self.pushed += 1;
        if self.pushed <= Self::DEPTH + 1 {
            return None;
        }
        let best = if new_plus >= new_minus { surv_plus } else { surv_minus };
        let symbol = |age: usize| if (best >> age) & 1 == 1 { -1.0 } else { 1.0 };
        Some(Decision { previous: symbol(Self::DEPTH + 1), current: symbol(Self::DEPTH), next: symbol(Self::DEPTH - 1) })
    }
}

// MARK: QPSK31's convolutional code

/// Phase shift (quarter turns) for a 5-bit window, newest bit in bit 0 (G3PLX's code, polynomials
/// 0x19 and 0x17).
pub fn phase_shift(window: usize) -> usize {
    let a = (window & 0x19).count_ones() as usize & 1;
    let b = (window & 0x17).count_ones() as usize & 1;
    [2, 3, 0, 1][2 * a + b]
}

struct QpskViterbi {
    metric: [f32; 16],
    survivor: [u32; 16],
    pushed: usize,
    last_gain: f32,
}

impl Default for QpskViterbi {
    fn default() -> Self {
        Self { metric: [0.0; 16], survivor: [0; 16], pushed: 0, last_gain: 0.0 }
    }
}

impl QpskViterbi {
    const DELAY: usize = 20;

    #[allow(clippy::needless_range_loop)]
    fn push(&mut self, d: Complex32) -> Option<bool> {
        let branch = |shift: usize| match shift {
            0 => d.re,
            1 => d.im,
            2 => -d.re,
            _ => -d.im,
        };
        let mut next = [0f32; 16];
        let mut next_survivor = [0u32; 16];
        for s in 0..16 {
            let bit = (s & 1) as u32;
            let (p0, p1) = (s >> 1, (s >> 1) | 8);
            let m0 = self.metric[p0] + branch(phase_shift((p0 << 1) | (s & 1)));
            let m1 = self.metric[p1] + branch(phase_shift((p1 << 1) | (s & 1)));
            if m0 >= m1 {
                next[s] = m0;
                next_survivor[s] = self.survivor[p0] << 1 | bit;
            } else {
                next[s] = m1;
                next_survivor[s] = self.survivor[p1] << 1 | bit;
            }
        }
        let mut best = 0;
        for s in 1..16 {
            if next[s] > next[best] {
                best = s;
            }
        }
        let top = next[best];
        self.last_gain = top;
        for s in 0..16 {
            self.metric[s] = next[s] - top;
        }
        self.survivor = next_survivor;
        self.pushed += 1;
        (self.pushed > Self::DELAY).then(|| (self.survivor[best] >> Self::DELAY) & 1 == 1)
    }
}

// MARK: Varicode

/// The G3PLX PSK31 Varicode for ASCII 0…127 (QEX July/Aug 1999), sent left bit first.
pub const VARICODE: [&str; 128] = [
    "1010101011",
    "1011011011",
    "1011101101",
    "1101110111",
    "1011101011",
    "1101011111",
    "1011101111",
    "1011111101",
    "1011111111",
    "11101111",
    "11101",
    "1101101111",
    "1011011101",
    "11111",
    "1101110101",
    "1110101011",
    "1011110111",
    "1011110101",
    "1110101101",
    "1110101111",
    "1101011011",
    "1101101011",
    "1101101101",
    "1101010111",
    "1101111011",
    "1101111101",
    "1110110111",
    "1101010101",
    "1101011101",
    "1110111011",
    "1011111011",
    "1101111111",
    "1",
    "111111111",
    "101011111",
    "111110101",
    "111011011",
    "1011010101",
    "1010111011",
    "101111111",
    "11111011",
    "11110111",
    "101101111",
    "111011111",
    "1110101",
    "110101",
    "1010111",
    "110101111",
    "10110111",
    "10111101",
    "11101101",
    "11111111",
    "101110111",
    "101011011",
    "101101011",
    "110101101",
    "110101011",
    "110110111",
    "11110101",
    "110111101",
    "111101101",
    "1010101",
    "111010111",
    "1010101111",
    "1010111101",
    "1111101",
    "11101011",
    "10101101",
    "10110101",
    "1110111",
    "11011011",
    "11111101",
    "101010101",
    "1111111",
    "111111101",
    "101111101",
    "11010111",
    "10111011",
    "11011101",
    "10101011",
    "11010101",
    "111011101",
    "10101111",
    "1101111",
    "1101101",
    "101010111",
    "110110101",
    "101011101",
    "101110101",
    "101111011",
    "1010101101",
    "111110111",
    "111101111",
    "111111011",
    "1010111111",
    "101101101",
    "1011011111",
    "1011",
    "1011111",
    "101111",
    "101101",
    "11",
    "111101",
    "1011011",
    "101011",
    "1101",
    "111101011",
    "10111111",
    "11011",
    "111011",
    "1111",
    "111",
    "111111",
    "110111111",
    "10101",
    "10111",
    "101",
    "110111",
    "1111011",
    "1101011",
    "11011111",
    "1011101",
    "111010101",
    "1010110111",
    "110111011",
    "1010110101",
    "1011010111",
    "1110110101",
];

fn varicode_ascii(value: u32) -> Option<u8> {
    VARICODE.iter().position(|code| u32::from_str_radix(code, 2).ok() == Some(value)).map(|i| i as u8)
}

/// Collects Varicode bits into characters: a character ends at "00". Returns (ascii, start, end).
#[derive(Default)]
struct VaricodeAssembler {
    code: u32,
    length: usize,
    zeros: usize,
    start: i64,
}

impl VaricodeAssembler {
    fn push(&mut self, bit: bool, symbol: i64) -> Option<(u8, i64, i64)> {
        if bit {
            if self.length == 0 {
                self.start = symbol;
            }
            if self.zeros == 1 && self.length > 0 {
                self.append(0);
            }
            self.zeros = 0;
            self.append(1);
            return None;
        }
        self.zeros += 1;
        if self.zeros != 2 || self.length == 0 {
            return None;
        }
        let (code, length) = (self.code, self.length);
        self.code = 0;
        self.length = 0;
        if length > 10 {
            return None;
        }
        varicode_ascii(code).map(|a| (a, self.start, symbol))
    }

    fn append(&mut self, b: u32) {
        self.length += 1;
        if self.length <= 10 {
            self.code = self.code << 1 | b;
        }
    }
}

// MARK: The carrier-line scanner

struct LineScan {
    height: f32,
    offset_hz: f64,
    global: f32,
    near_zero: f32,
}

/// A ring of the last 512 baseband samples and the spectrum of their square or fourth power,
/// searched for carrier lines.
struct CarrierLineScanner {
    baseband_rate: f64,
    fft: Arc<dyn Fft<f32>>,
    ring: Vec<Complex32>,
    head: usize,
    since_scan: usize,
    fresh: i64,
    window: Vec<f32>,
    buf: Vec<Complex32>,
    power: Vec<f32>,
}

impl CarrierLineScanner {
    const FFT_SIZE: usize = 512;
    const HOP: usize = 128;
    const BACKGROUND_BINS: isize = 12;

    fn new(baseband_rate: f64) -> Self {
        let n = Self::FFT_SIZE;
        Self {
            baseband_rate,
            fft: FftPlanner::new().plan_fft_forward(n),
            ring: vec![Complex32::new(0.0, 0.0); n],
            head: 0,
            since_scan: 0,
            fresh: 0,
            window: (0..n).map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / n as f64).cos()) as f32).collect(),
            buf: vec![Complex32::new(0.0, 0.0); n],
            power: vec![0.0; n],
        }
    }

    fn push(&mut self, z: Complex32) -> bool {
        self.ring[self.head] = z;
        self.head = (self.head + 1) & (Self::FFT_SIZE - 1);
        self.fresh += 1;
        self.since_scan += 1;
        if self.since_scan < Self::HOP {
            return false;
        }
        self.since_scan = 0;
        self.fresh >= Self::FFT_SIZE as i64
    }

    fn invalidate(&mut self, settle: i64) {
        self.fresh = -settle;
    }

    fn mean_power(&self) -> f32 {
        self.ring.iter().map(|z| z.norm_sqr()).sum::<f32>() / self.ring.len() as f32
    }

    fn scan(&mut self, m: u32, scale: f32, in_range_hz: f64, sideline_hz: f64, line_height: f32) -> LineScan {
        let n = Self::FFT_SIZE;
        let bin_hz = self.baseband_rate / n as f64;
        for i in 0..n {
            let z = self.ring[(self.head + i) & (n - 1)];
            let mut w = z;
            for _ in 1..m {
                w *= z;
            }
            self.buf[i] = w * (scale * self.window[i]);
        }
        self.fft.process(&mut self.buf);
        for i in 0..n {
            self.power[i] = self.buf[i].norm_sqr();
        }
        let ni = n as isize;
        let pw = |b: isize| self.power[(((b % ni) + ni) % ni) as usize];
        let in_range = (in_range_hz / bin_hz) as isize;
        let side_bins = (sideline_hz / bin_hz).round() as isize;
        let extended = (in_range + (m as isize / 2) * side_bins + 3).min(ni / 2 - 1 - Self::BACKGROUND_BINS);
        let reach = extended + Self::BACKGROUND_BINS;
        let mut prefix = vec![0.0f64];
        for b in -reach..=reach {
            prefix.push(prefix[prefix.len() - 1] + pw(b) as f64);
        }
        let sum = |lo: isize, hi: isize| prefix[(hi + reach + 1) as usize] - prefix[(lo + reach) as usize];
        let height = |b: isize| {
            let w = Self::BACKGROUND_BINS;
            let total = sum(b - w, b + w) - sum(b - 3, b + 3);
            let mean = total / (2 * w - 6) as f64;
            (pw(b) as f64 / (mean * 0.693).max(1e-30)) as f32
        };
        let mut global = 0f32;
        for b in -extended..=extended {
            global = global.max(height(b));
        }
        let mut masked: Vec<isize> = Vec::new();
        let mut best = 0isize;
        let mut best_height = 0f32;
        for _ in 0..3 {
            best = 0;
            best_height = -1.0;
            for b in -in_range..=in_range {
                if masked.iter().any(|x| (x - b).abs() <= 3) {
                    continue;
                }
                let h = height(b);
                if h > best_height {
                    best_height = h;
                    best = b;
                }
            }
            let mut is_sideline = false;
            for k in 1..=(m as isize / 2).max(1) {
                for sign in [-1isize, 1] {
                    let c = best + sign * k * side_bins;
                    let parent = pw(c - 1).max(pw(c)).max(pw(c + 1));
                    let narrow = height(c - 1).max(height(c)).max(height(c + 1)) >= line_height;
                    if parent >= 2.0 * pw(best) && narrow {
                        is_sideline = true;
                    }
                }
            }
            if !is_sideline {
                break;
            }
            masked.push(best);
            best_height = 0.0;
        }
        let inner = best.abs() - 4;
        if inner >= 0 {
            let (mut closer, mut closer_height) = (0isize, -1f32);
            for b in -inner..=inner {
                if masked.iter().any(|x| (x - b).abs() <= 3) {
                    continue;
                }
                let h = height(b);
                if h > closer_height {
                    closer_height = h;
                    closer = b;
                }
            }
            if closer_height >= 0.5 * best_height {
                let flanks = |b: isize| {
                    let lo = pw(b - side_bins - 1).max(pw(b - side_bins)).max(pw(b - side_bins + 1));
                    let hi = pw(b + side_bins - 1).max(pw(b + side_bins)).max(pw(b + side_bins + 1));
                    lo.min(hi)
                };
                let related = ((best - closer).abs() - side_bins).abs() <= 3;
                if !related || flanks(closer) >= flanks(best) {
                    best = closer;
                    best_height = closer_height;
                }
            }
        }
        let mut near_zero = 0f32;
        let zero_bins = ((m as f64 * 1.5 / bin_hz) as isize).max(2);
        for b in -zero_bins..=zero_bins {
            near_zero = near_zero.max(height(b));
        }
        let (l, c, r) = (pw(best - 1).sqrt(), pw(best).sqrt(), pw(best + 1).sqrt());
        let denom = l - 2.0 * c + r;
        let delta = if denom < 0.0 { (0.5 * (l - r) / denom) as f64 } else { 0.0 };
        LineScan { height: best_height.max(0.0), offset_hz: (best as f64 + delta.clamp(-0.5, 0.5)) * bin_hz, global, near_zero }
    }
}

// MARK: The encoder (tests and the demo band)

/// PSK31 audio: `lead_in` seconds of silence, 32 symbols of reversals, the text (each character
/// followed by "00"), 32 symbols of steady carrier. Raised-cosine shaping between symbols.
pub fn encode(text: &str, frequency_hz: f64, qpsk: bool, sample_rate: f64, lead_in: f64, amplitude: f32, inverted: bool) -> Vec<f32> {
    let mut bits = vec![false; 32];
    for c in text.chars() {
        if let Some(code) = (c as u32).try_into().ok().filter(|v: &u8| *v < 128).map(|v| VARICODE[v as usize]) {
            bits.extend(code.chars().map(|b| b == '1'));
            bits.extend([false, false]);
        }
    }
    bits.extend([true; 32]);
    let sense = if inverted { -1.0 } else { 1.0 };
    let mut phase = 0.0f64;
    let mut window = 0usize;
    let phases: Vec<f64> = bits
        .iter()
        .map(|&bit| {
            if qpsk {
                window = ((window << 1) | bit as usize) & 31;
                phase += phase_shift(window) as f64 * PI / 2.0;
            } else if !bit {
                phase += PI;
            }
            phase * sense
        })
        .collect();
    let sps = sample_rate / SYMBOL_RATE;
    let lead = (lead_in * sample_rate) as usize;
    let body = ((phases.len() + 1) as f64 * sps).round() as usize;
    let mut out = vec![0f32; lead + body];
    let mut carrier = 0.0f64;
    for (n, o) in out.iter_mut().enumerate() {
        carrier += 2.0 * PI * frequency_hz / sample_rate;
        if carrier > 2.0 * PI {
            carrier -= 2.0 * PI;
        }
        if n < lead {
            continue;
        }
        let pos = (n - lead) as f64 / sps;
        let k = pos as usize;
        let w = 0.5 * (1.0 - (PI * (pos - k as f64)).cos());
        let (mut re, mut im) = (0.0, 0.0);
        if k >= 1 && k - 1 < phases.len() {
            re += (1.0 - w) * phases[k - 1].cos();
            im += (1.0 - w) * phases[k - 1].sin();
        }
        if k < phases.len() {
            re += w * phases[k].cos();
            im += w * phases[k].sin();
        }
        *o = amplitude * (re * carrier.cos() - im * carrier.sin()) as f32;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cw::tests::{accuracy, cw_audio, run};
    use crate::signals::{awgn, noise};

    const TEXT: &str = "the quick brown fox JUMPS over the lazy dog 0123456789 CQ CQ DE W1AW PSE K";

    fn burst_power(audio: &[f32]) -> f64 {
        let tail = &audio[12_000..];
        tail.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / tail.len() as f64
    }

    fn par<T: Send>(n: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
        std::thread::scope(|s| {
            let f = &f;
            let hs: Vec<_> = (0..n).map(|i| s.spawn(move || f(i))).collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        })
    }

    #[test]
    fn varicode_and_code_tables() {
        for code in VARICODE {
            assert!(code.starts_with('1') && code.ends_with('1') && !code.contains("00"));
        }
        // The G3PLX worked example: the code is a full table of 32 windows, each shift in 0…3.
        let shifts: Vec<usize> = (0..32).map(phase_shift).collect();
        assert_eq!(shifts.iter().filter(|s| **s == 0).count(), 8);
    }

    #[test]
    fn bpsk_clean() {
        let clear = encode(TEXT, 1_500.0, false, 12_000.0, 1.0, 0.5, false);
        let power = burst_power(&clear);
        for (i, (out, sub)) in par(10, |i| {
            let mut d = Psk31Decoder::new(1_500.0, 12_000.0);
            let out = run(&mut d, &awgn(&clear, 10.0, 12_000.0, 4_001 + i as u64, Some(power)), 1_024);
            (out, d.submode())
        })
        .into_iter()
        .enumerate()
        {
            assert_eq!(accuracy(TEXT, out.trim()), 1.0, "seed {}: '{out}'", 4_001 + i);
            assert_eq!(sub, "BPSK31");
        }
    }

    #[test]
    fn bpsk_minus_10_db() {
        let clear = encode(TEXT, 1_500.0, false, 12_000.0, 1.0, 0.5, false);
        let power = burst_power(&clear);
        let total: f64 = par(20, |i| {
            let audio = awgn(&clear, -10.0, 12_000.0, 1_001 + i as u64, Some(power));
            accuracy(TEXT, run(&mut Psk31Decoder::new(1_500.0, 12_000.0), &audio, 1_024).trim())
        })
        .iter()
        .sum();
        assert!(total / 20.0 >= 0.95, "mean accuracy {}", total / 20.0);
    }

    #[test]
    fn qpsk_clean_both_senses() {
        for inverted in [false, true] {
            let clear = encode(TEXT, 1_200.0, true, 12_000.0, 1.0, 0.5, inverted);
            let power = burst_power(&clear);
            for (out, sub) in par(6, |i| {
                let mut d = Psk31Decoder::new(1_200.0, 12_000.0);
                let out = run(&mut d, &awgn(&clear, 10.0, 12_000.0, 4_101 + i as u64, Some(power)), 1_024);
                (out, d.submode())
            }) {
                assert_eq!(accuracy(TEXT, out.trim()), 1.0, "inverted {inverted}: '{out}'");
                assert_eq!(sub, "QPSK31");
            }
        }
    }

    #[test]
    fn pulls_in_an_offset_carrier() {
        for offset in [-12.0, 12.0] {
            let clear = encode(TEXT, 1_000.0 + offset, false, 12_000.0, 1.0, 0.5, false);
            let power = burst_power(&clear);
            let mut d = Psk31Decoder::new(1_000.0, 12_000.0);
            let out = run(&mut d, &awgn(&clear, 10.0, 12_000.0, 5_201, Some(power)), 1_024);
            assert!(accuracy(TEXT, out.trim()) >= 0.9, "{offset} Hz: '{out}'");
        }
    }

    #[test]
    fn silent_on_noise_and_cw() {
        for seed in 1..=4u64 {
            let out = run(&mut Psk31Decoder::new(1_500.0, 12_000.0), &noise(30.0, 0.05, seed, 12_000.0), 1_024);
            assert!(out.trim().is_empty(), "noise seed {seed}: '{out}'");
        }
        let total: usize = par(6, |i| {
            let wpm = [15.0, 25.0, 40.0][i % 3];
            let snr = [10.0, 0.0][i / 3];
            let mut cw = Vec::new();
            while cw.len() < 20 * 12_000 {
                cw.extend(cw_audio("CQ CQ DE W1AW W1AW K TEST 5NN", wpm, 1_500.0, 0.5, 0.2));
            }
            run(&mut Psk31Decoder::new(1_500.0, 12_000.0), &awgn(&cw, snr, 12_000.0, 7_001 + i as u64, Some(0.125)), 1_024).len()
        })
        .iter()
        .sum();
        assert!(total <= 2, "{total} characters from CW");
    }
}
