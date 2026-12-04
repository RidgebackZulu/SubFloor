//! The receiver: IQ in, 48 kHz audio out. A port of SubFloor's Swift receiver, with synchronous
//! AM, a noise blanker, an automatic notch and FM de-emphasis added:
//!
//! noise blanker → NCO shift → decimating stages → channel filter → squelch level → demodulator →
//! audio filter → 48 kHz → notch → noise reduction → AGC → squelch gate.

pub mod agc;
pub mod blanker;
pub mod demod;
pub mod fir;
pub mod nco;
pub mod notch;
pub mod nr;
pub mod resample;

use crate::C32;
use agc::{Agc, AgcSpeed, MovingPower};
use blanker::Blanker;
use demod::{Am, Demod, Fm, Sam};
use fir::Decimator;
use nco::Nco;
use notch::AutoNotch;
use nr::NoiseReducer;
use resample::Resampler;

pub const AUDIO_RATE: f64 = 48_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    Am,
    Sam,
    Nfm,
    Wfm,
    Usb,
    Lsb,
    Cw,
}

impl Mode {
    fn minimum_channel_rate(self) -> f64 {
        if self == Mode::Wfm { 300_000.0 } else { 24_000.0 }
    }

    /// The passband relative to the VFO, Hz: SSB passbands start 100 Hz from the carrier.
    pub fn passband(self, bw: f64) -> (f64, f64) {
        match self {
            Mode::Usb => (100.0, 100.0 + bw),
            Mode::Lsb => (-100.0 - bw, -100.0),
            _ => (-bw / 2.0, bw / 2.0),
        }
    }

    fn passband_offset(self, bw: f64) -> f64 {
        let (lo, hi) = self.passband(bw);
        (lo + hi) / 2.0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RxConfig {
    pub input_rate: f64,
    /// The VFO relative to the centre of the IQ, Hz.
    pub offset_hz: f64,
    pub mode: Mode,
    pub bandwidth_hz: f64,
    pub cw_pitch_hz: f64,
    /// FM de-emphasis time constant, µs (0: none).
    pub deemphasis_us: f64,
    pub squelch_db: Option<f32>,
    pub agc: AgcSpeed,
    /// Noise blanker level 0–1, or None.
    pub blanker: Option<f32>,
    /// Noise reduction strength 0–1, or None.
    pub noise_reduction: Option<f64>,
    pub notch: bool,
}

impl Default for RxConfig {
    fn default() -> Self {
        Self {
            input_rate: 2e6,
            offset_hz: 0.0,
            mode: Mode::Usb,
            bandwidth_hz: 2700.0,
            cw_pitch_hz: 700.0,
            deemphasis_us: 50.0,
            squelch_db: None,
            agc: AgcSpeed::Medium,
            blanker: None,
            noise_reduction: None,
            notch: false,
        }
    }
}

pub struct Receiver {
    config: RxConfig,
    channel_rate: f64,
    /// Channel power over the last 30 ms, dBFS: the S-meter and the squelch read it.
    pub signal_db: f32,
    squelch_open: bool,
    squelch_hang: f64,
    squelch_gain: f32,
    blanker: Option<Blanker>,
    nco: Nco,
    stages: Vec<Decimator<C32>>,
    channel: Decimator<C32>,
    demod: Demod,
    audio_filter: Decimator<f32>,
    resampler: Resampler,
    notch: AutoNotch,
    nr: NoiseReducer,
    agc: Agc,
    level: MovingPower,
    work: Vec<C32>,
    work2: Vec<C32>,
    demod_out: Vec<f32>,
    filtered: Vec<f32>,
}

const SQUELCH_LEVEL_S: f64 = 0.03;
const SQUELCH_HANG_S: f64 = 0.15;
const SQUELCH_FADE_S: f64 = 0.005;
const SQUELCH_HYSTERESIS_DB: f32 = 2.0;

impl Receiver {
    pub fn new(config: RxConfig) -> Self {
        let mut r = Self {
            channel_rate: 0.0,
            signal_db: -200.0,
            squelch_open: false,
            squelch_hang: 0.0,
            squelch_gain: 0.0,
            blanker: None,
            nco: Nco::default(),
            stages: Vec::new(),
            channel: Decimator::new(vec![1.0], 1),
            demod: Demod::Am(Am::default()),
            audio_filter: Decimator::new(vec![1.0], 1),
            resampler: Resampler::new(AUDIO_RATE, AUDIO_RATE, 32),
            notch: AutoNotch::new(AUDIO_RATE),
            nr: NoiseReducer::new(AUDIO_RATE),
            agc: Agc::new(config.agc, AUDIO_RATE),
            level: MovingPower::new(1),
            work: Vec::new(),
            work2: Vec::new(),
            demod_out: Vec::new(),
            filtered: Vec::new(),
            config: config.clone(),
        };
        r.rebuild();
        r
    }

    pub fn config(&self) -> &RxConfig {
        &self.config
    }

    pub fn squelch_open(&self) -> bool {
        self.squelch_open
    }

    /// Applies new settings: rebuilds the filters only when the rate, mode or bandwidth changed.
    pub fn update(&mut self, new: RxConfig) {
        let rebuild = new.input_rate != self.config.input_rate
            || new.mode != self.config.mode
            || new.bandwidth_hz != self.config.bandwidth_hz
            || new.cw_pitch_hz != self.config.cw_pitch_hz
            || new.deemphasis_us != self.config.deemphasis_us;
        let blanker_changed = new.blanker != self.config.blanker || new.input_rate != self.config.input_rate;
        self.config = new;
        if blanker_changed {
            self.blanker = self.config.blanker.map(|l| Blanker::new(self.config.input_rate, l));
        }
        self.nr.set(self.config.noise_reduction.is_some(), self.config.noise_reduction.unwrap_or(0.5));
        self.agc.set_speed(self.config.agc);
        if rebuild {
            self.rebuild();
        } else {
            self.retune();
        }
    }

    fn retune(&mut self) {
        let shift = self.config.offset_hz + self.config.mode.passband_offset(self.config.bandwidth_hz);
        self.nco.set(-shift, self.config.input_rate);
    }

    fn rebuild(&mut self) {
        let c = &self.config;
        let mode = c.mode;
        let bw = c.bandwidth_hz;
        let minimum = mode.minimum_channel_rate().max(bw * if mode == Mode::Wfm { 1.25 } else { 3.0 });
        let mut rate = c.input_rate;
        self.stages = fir::decimation_plan(rate, minimum)
            .into_iter()
            .map(|f| {
                let df = f as f64;
                rate /= df;
                let taps = fir::lowpass(fir::tap_count(0.38 / df, 255), 0.45 / df);
                Decimator::new(taps, f)
            })
            .collect();
        self.channel_rate = rate;
        let half = bw / 2.0;
        self.channel = Decimator::new(fir::lowpass(fir::tap_count((half * 0.25).max(200.0) / rate, 511), half / rate), 1);
        let deemph = (c.deemphasis_us > 0.0).then_some(c.deemphasis_us * 1e-6);
        let mut audio_cutoff = match mode {
            Mode::Am => {
                self.demod = Demod::Am(Am::default());
                half
            }
            Mode::Sam => {
                self.demod = Demod::Sam(Sam::new(rate));
                half
            }
            Mode::Nfm => {
                self.demod = Demod::Fm(Fm::new(rate, 5_000.0, None));
                4_000.0
            }
            Mode::Wfm => {
                self.demod = Demod::Fm(Fm::new(rate, 75_000.0, deemph));
                15_000.0
            }
            Mode::Usb | Mode::Lsb => {
                let shift = mode.passband_offset(bw);
                self.demod = Demod::Product(Nco::new(shift, rate));
                shift.abs() + half
            }
            Mode::Cw => {
                self.demod = Demod::Product(Nco::new(c.cw_pitch_hz, rate));
                c.cw_pitch_hz + half
            }
        };
        audio_cutoff = audio_cutoff.min(20_000.0);
        let factor = ((rate / AUDIO_RATE) as usize).max(1);
        let taps = fir::tap_count((audio_cutoff * 0.2).max(500.0) / rate, 511).max(factor | 1);
        self.audio_filter = Decimator::new(fir::lowpass(taps, audio_cutoff / rate), factor);
        self.resampler = Resampler::new(rate / factor as f64, AUDIO_RATE, 32);
        self.level = MovingPower::new((rate * SQUELCH_LEVEL_S) as usize);
        self.retune();
    }

    /// Demodulates `input`, appending 48 kHz audio to `audio`.
    pub fn process(&mut self, input: &[C32], audio: &mut Vec<f32>) {
        self.work.clear();
        self.work.extend_from_slice(input);
        if let Some(b) = &mut self.blanker {
            b.process(&mut self.work);
        }
        self.nco.mix(&mut self.work);
        for stage in self.stages.iter_mut() {
            self.work2.clear();
            stage.process(&self.work, &mut self.work2);
            std::mem::swap(&mut self.work, &mut self.work2);
        }
        self.work2.clear();
        self.channel.process(&self.work, &mut self.work2);
        if self.work2.is_empty() {
            return;
        }
        let seconds = input.len() as f64 / self.config.input_rate;
        self.level.add(&self.work2);
        self.signal_db = 10.0 * self.level.mean().max(1e-20).log10();
        match self.config.squelch_db {
            Some(t) => {
                if self.signal_db > t || (self.squelch_open && self.signal_db > t - SQUELCH_HYSTERESIS_DB) {
                    self.squelch_open = true;
                    self.squelch_hang = SQUELCH_HANG_S;
                } else if self.squelch_open {
                    self.squelch_hang -= seconds;
                    if self.squelch_hang <= 0.0 {
                        self.squelch_open = false;
                    }
                }
            }
            None => {
                self.squelch_open = true;
                self.squelch_hang = 0.0;
            }
        }
        self.demod_out.clear();
        self.demod.process(&self.work2, &mut self.demod_out);
        self.filtered.clear();
        self.audio_filter.process(&self.demod_out, &mut self.filtered);
        let start = audio.len();
        self.resampler.process(&self.filtered, audio);
        let out = &mut audio[start..];
        if self.config.notch && self.config.mode != Mode::Cw {
            self.notch.process(out);
        }
        if self.config.mode != Mode::Wfm {
            self.nr.process(out);
        }
        self.agc.process(out);
        // The squelch gate ramps rather than steps.
        let target = if self.squelch_open { 1.0 } else { 0.0 };
        let step = (1.0 / (SQUELCH_FADE_S * AUDIO_RATE)) as f32;
        let mut g = self.squelch_gain;
        if !(g == 1.0 && target == 1.0) {
            for v in out.iter_mut() {
                if g != target {
                    g = if target > g { (g + step).min(target) } else { (g - step).max(target) };
                }
                *v *= g;
            }
        }
        self.squelch_gain = g;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tone `offset` Hz from the centre, at `amp`, as IQ at `rate`.
    fn tone(rate: f64, offset: f64, amp: f32, n: usize) -> Vec<C32> {
        (0..n)
            .map(|k| {
                let p = 2.0 * std::f64::consts::PI * offset * k as f64 / rate;
                C32::new(amp * p.cos() as f32, amp * p.sin() as f32)
            })
            .collect()
    }

    /// The dominant audio frequency, by counting zero crossings over the settled part.
    fn audio_frequency(a: &[f32]) -> f64 {
        let tail = &a[a.len() / 2..];
        let crossings = tail.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        crossings as f64 / (tail.len() as f64 / AUDIO_RATE)
    }

    fn run(config: RxConfig, iq: &[C32]) -> Vec<f32> {
        let mut rx = Receiver::new(config);
        let mut audio = Vec::new();
        for c in iq.chunks(20_000) {
            rx.process(c, &mut audio);
        }
        audio
    }

    #[test]
    fn usb_lsb_and_cw_put_the_tone_where_it_belongs() {
        let rate = 2e6;
        // VFO at +100 kHz; a carrier 1 kHz above it.
        let iq = tone(rate, 101_000.0, 0.01, 2_000_000);
        let base = RxConfig { input_rate: rate, offset_hz: 100_000.0, ..Default::default() };
        let usb = run(RxConfig { mode: Mode::Usb, ..base.clone() }, &iq);
        assert!((usb.len() as f64 - 48_000.0).abs() < 2_000.0, "{} samples", usb.len());
        assert!((audio_frequency(&usb) - 1000.0).abs() < 15.0, "USB at {}", audio_frequency(&usb));
        // LSB: a carrier 1 kHz below the VFO.
        let iq_l = tone(rate, 99_000.0, 0.01, 2_000_000);
        let lsb = run(RxConfig { mode: Mode::Lsb, ..base.clone() }, &iq_l);
        assert!((audio_frequency(&lsb) - 1000.0).abs() < 15.0, "LSB at {}", audio_frequency(&lsb));
        // CW: a carrier on the VFO comes out at the pitch.
        let iq_c = tone(rate, 100_000.0, 0.01, 2_000_000);
        let cw = run(RxConfig { mode: Mode::Cw, bandwidth_hz: 500.0, ..base.clone() }, &iq_c);
        assert!((audio_frequency(&cw) - 700.0).abs() < 15.0, "CW at {}", audio_frequency(&cw));
    }

    #[test]
    fn the_passband_rejects_the_other_sideband() {
        let rate = 2e6;
        let base = RxConfig { input_rate: rate, offset_hz: 0.0, mode: Mode::Usb, agc: AgcSpeed::Off, ..Default::default() };
        let rms = |a: &[f32]| (a[a.len() / 2..].iter().map(|v| v * v).sum::<f32>() / (a.len() / 2) as f32).sqrt();
        let wanted = run(base.clone(), &tone(rate, 1_000.0, 0.01, 1_000_000));
        let unwanted = run(base, &tone(rate, -1_000.0, 0.01, 1_000_000));
        let rejection = 20.0 * (rms(&wanted) / rms(&unwanted).max(1e-12)).log10();
        assert!(rejection > 50.0, "opposite sideband only {rejection:.0} dB down");
    }

    #[test]
    fn am_and_fm_recover_their_modulation() {
        let rate = 2e6;
        let n = 2_000_000;
        // AM: 1 kHz tone, 50 % modulation, on a carrier at +50 kHz.
        let am: Vec<C32> = (0..n)
            .map(|k| {
                let t = k as f64 / rate;
                let m = 1.0 + 0.5 * (2.0 * std::f64::consts::PI * 1000.0 * t).sin();
                let p = 2.0 * std::f64::consts::PI * 50_000.0 * t;
                C32::new((0.01 * m * p.cos()) as f32, (0.01 * m * p.sin()) as f32)
            })
            .collect();
        for mode in [Mode::Am, Mode::Sam] {
            let a = run(RxConfig { input_rate: rate, offset_hz: 50_000.0, mode, bandwidth_hz: 8_000.0, ..Default::default() }, &am);
            assert!((audio_frequency(&a) - 1000.0).abs() < 15.0, "{mode:?} at {}", audio_frequency(&a));
        }
        // NFM: 800 Hz tone, 3 kHz deviation.
        let fm: Vec<C32> = (0..n)
            .map(|k| {
                let t = k as f64 / rate;
                let phase = 2.0 * std::f64::consts::PI * 50_000.0 * t + 3000.0 / 800.0 * (2.0 * std::f64::consts::PI * 800.0 * t).sin();
                C32::new((0.01 * phase.cos()) as f32, (0.01 * phase.sin()) as f32)
            })
            .collect();
        let a = run(RxConfig { input_rate: rate, offset_hz: 50_000.0, mode: Mode::Nfm, bandwidth_hz: 12_500.0, ..Default::default() }, &fm);
        assert!((audio_frequency(&a) - 800.0).abs() < 15.0, "NFM at {}", audio_frequency(&a));
    }

    #[test]
    fn squelch_shuts_on_noise_and_opens_on_a_signal() {
        let rate = 2e6;
        let mut rx = Receiver::new(RxConfig { input_rate: rate, squelch_db: Some(-60.0), ..Default::default() });
        let mut audio = Vec::new();
        rx.process(&tone(rate, 1e6 * 0.3, 1e-5, 200_000), &mut audio);
        assert!(!rx.squelch_open());
        rx.process(&tone(rate, 1_500.0, 0.05, 200_000), &mut audio);
        assert!(rx.squelch_open());
    }

    #[test]
    fn keeps_real_time_at_ten_megasamples() {
        if cfg!(debug_assertions) {
            return;
        }
        let rate = 10e6;
        let iq = tone(rate, 123_456.0, 0.01, 1_000_000);
        let mut rx = Receiver::new(RxConfig { input_rate: rate, offset_hz: 120_000.0, ..Default::default() });
        let mut audio = Vec::new();
        let t = std::time::Instant::now();
        for c in iq.chunks(100_000) {
            rx.process(c, &mut audio);
        }
        let spent = t.elapsed().as_secs_f64();
        assert!(spent < 0.1 * 0.6, "0.1 s of 10 MS/s took {spent:.3} s");
    }
}
