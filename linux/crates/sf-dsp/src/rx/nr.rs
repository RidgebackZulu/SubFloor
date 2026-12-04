//! Spectral noise reduction, ported from SubFloor's Swift `SpectralNoiseReducer` and
//! `NoiseReducer`: Ephraim–Malah log-spectral amplitude (MMSE-LSA) gain with a decision-directed
//! a-priori SNR and a minimum-statistics noise floor (Martin 2001), on 1024-point frames with a
//! 256 hop at 48 kHz. It only attenuates, never below the strength's floor. The wrapper fades it in
//! and out, ramps the strength, and adds back the level it took off the voice (not the hiss).

// The E1 coefficients are the published ones; keep them as written.
#![allow(clippy::excessive_precision)]

use crate::C32;
use rustfft::{Fft, FftPlanner};
use std::sync::Arc;

pub const FRAME: usize = 1024;
pub const HOP: usize = 256;
const BINS: usize = FRAME / 2 + 1;

const SMOOTHING: f32 = 0.85;
const SUB_WINDOWS: usize = 8;
const SUB_WINDOW_FRAMES: usize = 35;
const BIAS: f32 = 1.8;
const NOISE_FLOOR: f32 = 1e-12;
const DD_WEIGHT: f32 = 0.98;
const XI_MIN: f32 = 0.003_162_277_7;
const SILENCE: f32 = 1e-8;
const OVERLOAD: f32 = 1e12;
const V_MAX: f32 = 1e15;
const SPEECH_GAMMA: f32 = 4.0;
const VOICE_BIN_GAMMA: f32 = 4.0;

/// Gain floor: −8, −14, −20 dB at strength 0, 0.5, 1.
pub fn floor_db(strength: f64) -> f32 {
    -(8.0 + 12.0 * strength.clamp(0.0, 1.0) as f32)
}

/// Noise over-estimate: 1, 1.5, 2 at strength 0, 0.5, 1.
fn over_estimate(strength: f64) -> f32 {
    1.0 + strength.clamp(0.0, 1.0) as f32
}

/// E1(v): Abramowitz & Stegun 5.1.53 below 1, 5.1.56 from 1.
fn e1(v: f32) -> f32 {
    if v < 1.0 {
        let p = [0.001_078_57f32, -0.009_760_04, 0.055_199_68, -0.249_910_55, 0.999_991_93, -0.577_215_66];
        let mut acc = 0.0;
        for c in p {
            acc = acc * v + c;
        }
        acc - v.ln()
    } else {
        let num = (v + 2.334_733) * v + 0.250_621;
        let den = (v + 3.330_657) * v + 1.681_534;
        (-v).exp() / v * num / den
    }
}

pub struct SpectralNoiseReducer {
    pub strength: f64,
    pub voice_loss_db: f32,
    fft: Arc<dyn Fft<f32>>,
    ifft: Arc<dyn Fft<f32>>,
    scratch: Vec<C32>,
    analysis: Vec<f32>,
    synthesis: Vec<f32>,
    pass_through: Vec<f32>,
    input: Vec<f32>,
    accumulator: Vec<f32>,
    ready: Vec<f32>,
    spectrum: Vec<C32>,
    power: Vec<f32>,
    smoothed: Vec<f32>,
    running_min: Vec<f32>,
    stored_mins: Vec<f32>,
    stored_min: Vec<f32>,
    noise: Vec<f32>,
    prev_clean: Vec<f32>,
    gamma: Vec<f32>,
    gain: Vec<f32>,
    speech: std::ops::Range<usize>,
    voice_keep: f32,
    filled: usize,
    silent_hops: u32,
    tracker_started: bool,
    sub_window_count: usize,
    next_stored: usize,
    stored_count: usize,
}

impl SpectralNoiseReducer {
    pub fn new(rate: f64) -> Self {
        let mut planner = FftPlanner::new();
        let fft = planner.plan_fft_forward(FRAME);
        let ifft = planner.plan_fft_inverse(FRAME);
        let scratch = vec![C32::new(0.0, 0.0); fft.get_inplace_scratch_len().max(ifft.get_inplace_scratch_len())];
        let analysis: Vec<f32> = (0..FRAME).map(|i| (std::f64::consts::PI * i as f64 / FRAME as f64).sin() as f32).collect();
        let overlap: f32 = (0..FRAME).step_by(HOP).map(|i| analysis[i] * analysis[i]).sum();
        // The unnormalised FFT round trip scales by FRAME.
        let synthesis = analysis.iter().map(|a| a / (FRAME as f32 * overlap)).collect();
        let pass_through = analysis.iter().map(|a| a * a / overlap).collect();
        let bin_hz = rate / FRAME as f64;
        let speech = ((300.0 / bin_hz).ceil() as usize)..((3000.0 / bin_hz).floor() as usize + 1);
        let mut s = Self {
            strength: 0.5,
            voice_loss_db: 0.0,
            fft,
            ifft,
            scratch,
            analysis,
            synthesis,
            pass_through,
            input: vec![0.0; FRAME],
            accumulator: vec![0.0; FRAME],
            ready: vec![0.0; HOP],
            spectrum: vec![C32::new(0.0, 0.0); FRAME],
            power: vec![0.0; BINS],
            smoothed: vec![0.0; BINS],
            running_min: vec![0.0; BINS],
            stored_mins: vec![0.0; SUB_WINDOWS * BINS],
            stored_min: vec![0.0; BINS],
            noise: vec![0.0; BINS],
            prev_clean: vec![0.0; BINS],
            gamma: vec![0.0; BINS],
            gain: vec![0.0; BINS],
            speech,
            voice_keep: (-(HOP as f64) / rate).exp() as f32,
            filled: 0,
            silent_hops: 0,
            tracker_started: false,
            sub_window_count: 0,
            next_stored: 0,
            stored_count: 0,
        };
        s.reset();
        s
    }

    pub fn latency(&self) -> usize {
        FRAME
    }

    pub fn reset(&mut self) {
        self.flush_audio();
        self.smoothed.fill(0.0);
        self.noise.fill(0.0);
        self.running_min.fill(f32::MAX);
        self.stored_min.fill(f32::MAX);
        self.stored_mins.fill(f32::MAX);
        self.tracker_started = false;
        self.sub_window_count = 0;
        self.next_stored = 0;
        self.stored_count = 0;
        self.voice_loss_db = 0.0;
    }

    /// Clears the audio in flight but keeps the noise estimate.
    pub fn flush_audio(&mut self) {
        self.input.fill(0.0);
        self.accumulator.fill(0.0);
        self.ready.fill(0.0);
        self.prev_clean.fill(0.0);
        self.filled = 0;
        self.silent_hops = (1 << (FRAME / HOP)) - 1;
    }

    /// In place, any length; the output lags by `latency()`.
    pub fn process(&mut self, buf: &mut [f32]) {
        let mut i = 0;
        while i < buf.len() {
            let count = (buf.len() - i).min(HOP - self.filled);
            let at = FRAME - HOP + self.filled;
            self.input[at..at + count].copy_from_slice(&buf[i..i + count]);
            buf[i..i + count].copy_from_slice(&self.ready[self.filled..self.filled + count]);
            self.filled += count;
            i += count;
            if self.filled == HOP {
                self.filled = 0;
                self.frame();
            }
        }
    }

    fn settled(&self) -> bool {
        self.stored_count > SUB_WINDOWS
    }

    fn frame(&mut self) {
        let hop_power = self.input[FRAME - HOP..].iter().map(|v| v * v).sum::<f32>() / HOP as f32;
        let frame_power = self.input.iter().map(|v| v * v).sum::<f32>() / FRAME as f32;
        let mask = (1u32 << (FRAME / HOP)) - 1;
        self.silent_hops = ((self.silent_hops << 1) | (hop_power < SILENCE) as u32) & mask;
        let touches_silence = self.silent_hops != 0;
        if frame_power < SILENCE || frame_power.is_nan() || frame_power > OVERLOAD || (touches_silence && !self.tracker_started) {
            for k in 0..FRAME {
                self.accumulator[k] += self.input[k] * self.pass_through[k];
            }
        } else {
            self.reduce(!touches_silence);
        }
        self.ready.copy_from_slice(&self.accumulator[..HOP]);
        self.accumulator.copy_within(HOP.., 0);
        self.accumulator[FRAME - HOP..].fill(0.0);
        self.input.copy_within(HOP.., 0);
    }

    fn reduce(&mut self, update_tracker: bool) {
        for k in 0..FRAME {
            self.spectrum[k] = C32::new(self.input[k] * self.analysis[k], 0.0);
        }
        self.fft.process_with_scratch(&mut self.spectrum, &mut self.scratch);
        for k in 0..BINS {
            self.power[k] = self.spectrum[k].norm_sqr();
        }
        let settled = self.settled();
        if update_tracker {
            self.track_noise();
        }
        let beta = over_estimate(self.strength);
        let floor_gain = 10f32.powf(floor_db(self.strength) / 20.0);
        for k in 0..BINS {
            let nb = self.noise[k] * beta;
            let g = (self.power[k] / nb).max(1e-6);
            let xi = (DD_WEIGHT * self.prev_clean[k] / nb + (1.0 - DD_WEIGHT) * (g - 1.0).max(0.0)).max(XI_MIN);
            let r = xi / (1.0 + xi);
            let v = (r * g).clamp(1e-8, V_MAX);
            self.gamma[k] = g;
            self.gain[k] = (r * (0.5 * e1(v)).exp()).clamp(floor_gain, 1.0);
            self.prev_clean[k] = self.gain[k] * self.gain[k] * self.power[k];
        }
        let speech = self.speech.clone();
        let mean_gamma = self.gamma[speech.clone()].iter().sum::<f32>() / speech.len() as f32;
        if settled && mean_gamma > SPEECH_GAMMA {
            let (mut pin, mut pout) = (0f32, 0f32);
            for k in speech {
                if self.gamma[k] > VOICE_BIN_GAMMA {
                    pin += self.power[k];
                    pout += self.prev_clean[k];
                }
            }
            if pin > 0.0 {
                let loss = (10.0 * (pin / pout.max(f32::MIN_POSITIVE)).log10()).max(0.0);
                self.voice_loss_db = self.voice_keep * self.voice_loss_db + (1.0 - self.voice_keep) * loss;
            }
        }
        // Apply the gain to both halves of the (Hermitian) spectrum, then back to time.
        for k in 0..BINS {
            self.spectrum[k] *= self.gain[k];
            if k > 0 && k < FRAME / 2 {
                self.spectrum[FRAME - k] *= self.gain[k];
            }
        }
        self.ifft.process_with_scratch(&mut self.spectrum, &mut self.scratch);
        for k in 0..FRAME {
            self.accumulator[k] += self.spectrum[k].re * self.synthesis[k];
        }
    }

    fn track_noise(&mut self) {
        if self.tracker_started {
            for k in 0..BINS {
                self.smoothed[k] = SMOOTHING * self.smoothed[k] + (1.0 - SMOOTHING) * self.power[k];
            }
        } else {
            self.smoothed.copy_from_slice(&self.power);
            self.tracker_started = true;
        }
        for k in 0..BINS {
            self.running_min[k] = self.running_min[k].min(self.smoothed[k]);
            self.noise[k] = (self.running_min[k].min(self.stored_min[k]) * BIAS).max(NOISE_FLOOR);
        }
        self.sub_window_count += 1;
        if self.sub_window_count == SUB_WINDOW_FRAMES {
            let at = self.next_stored * BINS;
            self.stored_mins[at..at + BINS].copy_from_slice(&self.running_min);
            self.next_stored = (self.next_stored + 1) % SUB_WINDOWS;
            self.stored_count = (self.stored_count + 1).min(SUB_WINDOWS + 1);
            for k in 0..BINS {
                let mut m = f32::MAX;
                for s in 0..SUB_WINDOWS {
                    m = m.min(self.stored_mins[s * BINS + k]);
                }
                self.stored_min[k] = m;
            }
            self.running_min.fill(f32::MAX);
            self.sub_window_count = 0;
        }
    }
}

/// Noise reduction as the receiver uses it: on/off with a 30 ms crossfade, strength ramps, and
/// make-up gain for the voice level the reduction took off.
pub struct NoiseReducer {
    reducer: SpectralNoiseReducer,
    ramp: usize,
    enabled: bool,
    strength: f64,
    wet: f32,
    makeup: f32,
    makeup_k: f32,
    priming: isize,
    dry: Vec<f32>,
}

impl NoiseReducer {
    pub fn new(rate: f64) -> Self {
        Self {
            reducer: SpectralNoiseReducer::new(rate),
            ramp: ((0.03 * rate) as usize).max(1),
            enabled: false,
            strength: 0.5,
            wet: 0.0,
            makeup: 1.0,
            makeup_k: (1.0 - (-1.0 / (0.2 * rate)).exp()) as f32,
            priming: 0,
            dry: vec![0.0; HOP],
        }
    }

    pub fn set(&mut self, enabled: bool, strength: f64) {
        let idle = !self.enabled && self.wet == 0.0;
        if enabled && idle {
            // Starting from idle: drop the stale audio (keep the noise estimate) and stay dry until
            // the reducer's output is real audio again.
            self.reducer.flush_audio();
            self.priming = self.reducer.latency() as isize;
        }
        self.enabled = enabled;
        self.strength = strength.clamp(0.0, 1.0);
        self.reducer.strength = self.strength;
    }

    pub fn process(&mut self, buf: &mut [f32]) {
        if !self.enabled && self.wet == 0.0 {
            return;
        }
        for chunk in buf.chunks_mut(HOP) {
            let n = chunk.len();
            self.dry[..n].copy_from_slice(chunk);
            self.reducer.process(chunk);
            let limit = (-floor_db(self.strength) - 6.0).max(0.0);
            let target = 10f32.powf(self.reducer.voice_loss_db.clamp(0.0, limit) / 20.0);
            let mix_target = if self.enabled && self.priming <= 0 { 1.0 } else { 0.0 };
            let step = 1.0 / self.ramp as f32;
            for (y, &dry) in chunk.iter_mut().zip(&self.dry[..n]) {
                self.makeup += self.makeup_k * (target - self.makeup);
                self.wet = if self.wet < mix_target { (self.wet + step).min(mix_target) } else { (self.wet - step).max(mix_target) };
                *y = dry + self.wet * (*y * self.makeup - dry);
            }
            if self.priming > 0 {
                self.priming -= n as isize;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize, seed: u64, amp: f32) -> Vec<f32> {
        let mut s = seed;
        (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                ((s >> 11) as f32 / (1u64 << 53) as f32 - 0.5) * 2.0 * amp
            })
            .collect()
    }

    #[test]
    fn passes_through_until_the_noise_is_learned_and_then_reduces_hiss() {
        let mut nr = SpectralNoiseReducer::new(48_000.0);
        let mut x = noise(48_000 * 4, 7, 0.1);
        let before: f32 = x[48_000 * 3..].iter().map(|v| v * v).sum();
        nr.process(&mut x);
        let after: f32 = x[48_000 * 3..].iter().map(|v| v * v).sum();
        let drop_db = 10.0 * (before / after).log10();
        assert!(drop_db > 6.0, "hiss reduced by only {drop_db:.1} dB");
        assert!(x.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn keeps_a_keyed_tone_and_cuts_the_hiss_between() {
        // Like CW or syllables: 150 ms on, 150 ms off. The noise floor is learned in the gaps, so the
        // tone stays; a tone that never stops is (rightly) taken for noise, as heterodynes are.
        let mut nr = SpectralNoiseReducer::new(48_000.0);
        let n = 48_000 * 5;
        let hiss = noise(n, 3, 0.02);
        let on = |i: usize| (i / 7_200).is_multiple_of(2);
        let mut x: Vec<f32> = (0..n)
            .map(|i| if on(i) { 0.5 * (2.0 * std::f64::consts::PI * 800.0 * i as f64 / 48_000.0).sin() as f32 } else { 0.0 } + hiss[i])
            .collect();
        nr.process(&mut x);
        let lag = FRAME;
        let (mut on_p, mut on_n, mut off_p, mut off_n) = (0f32, 0usize, 0f32, 0usize);
        for i in 48_000 * 3..n - lag {
            // Skip the edges of each burst.
            let phase = i % 7_200;
            if !(1_500..5_700).contains(&phase) {
                continue;
            }
            let y = x[i + lag];
            if on(i) {
                on_p += y * y;
                on_n += 1;
            } else {
                off_p += y * y;
                off_n += 1;
            }
        }
        let on_rms = (on_p / on_n as f32).sqrt();
        let off_rms = (off_p / off_n as f32).sqrt();
        assert!(on_rms > 0.3, "tone lost: rms {on_rms}");
        let hiss_rms = 0.02 / 3f32.sqrt();
        assert!(off_rms < hiss_rms * 0.5, "hiss between bursts {off_rms} (was {hiss_rms})");
    }
}
