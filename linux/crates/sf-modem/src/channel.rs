//! The modem channel: 12 kHz USB audio of a dial frequency, taken from the IQ on its own (so the
//! decoders hear the whole 300–3300 Hz passband whatever the speakers are tuned to).
//!
//! Shift the box centre (dial + 1800 Hz) to DC, decimate, low-pass to ±1900 Hz (a complex channel:
//! the opposite sideband is rejected), shift back up by 1800 Hz, take the real part, resample to 12 kHz.

use rustfft::num_complex::Complex32;
use sf_dsp::rx::fir::{Decimator, decimation_plan, lowpass, tap_count};
use sf_dsp::rx::nco::Nco;
use sf_dsp::rx::resample::Resampler;

const CENTER_HZ: f64 = 1_800.0;
const CUTOFF_HZ: f64 = 1_900.0;
const TRANSITION_HZ: f64 = 400.0;
/// The complex rate before the real part is taken: room for audio to 3.7 kHz.
const MIN_RATE: f64 = 16_000.0;

pub struct ModemChannel {
    input_rate: f64,
    dial_offset_hz: f64,
    down: Nco,
    stages: Vec<Decimator<Complex32>>,
    channel: Decimator<Complex32>,
    up: Nco,
    resampler: Resampler,
    work: Vec<Complex32>,
    work2: Vec<Complex32>,
    real: Vec<f32>,
}

impl ModemChannel {
    /// `dial_offset_hz`: the dial (the USB carrier) less the capture's centre.
    pub fn new(input_rate: f64, dial_offset_hz: f64) -> Self {
        let mut rate = input_rate;
        let stages = decimation_plan(input_rate, MIN_RATE)
            .into_iter()
            .map(|f| {
                let df = f as f64;
                rate /= df;
                Decimator::new(lowpass(tap_count(0.38 / df, 255), 0.45 / df), f)
            })
            .collect();
        let channel = Decimator::new(lowpass(tap_count(TRANSITION_HZ / rate, 511), CUTOFF_HZ / rate), 1);
        Self {
            input_rate,
            dial_offset_hz,
            down: Nco::new(-(dial_offset_hz + CENTER_HZ), input_rate),
            stages,
            channel,
            up: Nco::new(CENTER_HZ, rate),
            resampler: Resampler::new(rate, crate::RATE, 32),
            work: Vec::new(),
            work2: Vec::new(),
            real: Vec::new(),
        }
    }

    pub fn input_rate(&self) -> f64 {
        self.input_rate
    }

    pub fn dial_offset_hz(&self) -> f64 {
        self.dial_offset_hz
    }

    /// Appends the 12 kHz audio of `iq` to `out`.
    pub fn process(&mut self, iq: &[Complex32], out: &mut Vec<f32>) {
        self.work.clear();
        self.work.extend_from_slice(iq);
        self.down.mix(&mut self.work);
        for stage in self.stages.iter_mut() {
            self.work2.clear();
            stage.process(&self.work, &mut self.work2);
            std::mem::swap(&mut self.work, &mut self.work2);
        }
        self.work2.clear();
        self.channel.process(&self.work, &mut self.work2);
        self.real.clear();
        self.up.mix_real(&self.work2, &mut self.real);
        self.resampler.process(&self.real, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A carrier `audio_hz` above the dial comes out at `audio_hz`; one below it (the other
    /// sideband) does not.
    #[test]
    fn upper_sideband_at_the_right_audio_frequency() {
        let rate = 750_000.0;
        let dial_offset = -120_000.0;
        let tone = |offset: f64| -> Vec<Complex32> {
            (0..(rate as usize))
                .map(|n| {
                    let p = 2.0 * std::f64::consts::PI * offset * n as f64 / rate;
                    Complex32::new(p.cos() as f32 * 0.1, p.sin() as f32 * 0.1)
                })
                .collect()
        };
        for (above, expect) in [(1_000.0, true), (-1_000.0, false), (2_900.0, true)] {
            let mut ch = ModemChannel::new(rate, dial_offset);
            let mut out = Vec::new();
            for block in tone(dial_offset + above).chunks(7_500) {
                ch.process(block, &mut out);
            }
            assert!((out.len() as f64 - 12_000.0).abs() < 50.0, "{} samples", out.len());
            let tail = &out[6_000..];
            let rms = (tail.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / tail.len() as f64).sqrt();
            let crossings = tail.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f64 / (tail.len() as f64 / 12_000.0);
            if expect {
                assert!(rms > 0.05, "{above}: rms {rms}");
                assert!((crossings - above).abs() < 20.0, "{above}: {crossings} Hz");
            } else {
                assert!(rms < 0.002, "{above}: leaked {rms}");
            }
        }
    }
}
