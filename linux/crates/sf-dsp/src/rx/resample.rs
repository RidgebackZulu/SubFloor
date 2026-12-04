//! An arbitrary-ratio resampler (port of SubFloor's Swift FractionalResampler): polyphase
//! windowed sinc, 256 phases with linear interpolation between them, cutoff 0.45 × the lower rate.

#[derive(Clone, Debug)]
pub struct Resampler {
    step: f64,
    span: usize,
    table: Vec<f32>,
    buffer: Vec<f32>,
    position: f64,
}

const PHASES: usize = 256;

impl Resampler {
    pub fn new(input_rate: f64, output_rate: f64, taps: usize) -> Self {
        let step = input_rate / output_rate;
        let scale = (input_rate / output_rate).max(1.0);
        let span = ((taps as f64 * scale).ceil() as usize & !1).max(4);
        let cutoff = 0.45 * input_rate.min(output_rate) / input_rate;
        let mut table = vec![0f32; (PHASES + 1) * span];
        for p in 0..=PHASES {
            let frac = p as f64 / PHASES as f64;
            let mut row = vec![0f64; span];
            for (j, r) in row.iter_mut().enumerate() {
                let t = (j as f64 - (span / 2) as f64 + 1.0) - frac;
                let sinc =
                    if t == 0.0 { 2.0 * cutoff } else { (2.0 * std::f64::consts::PI * cutoff * t).sin() / (std::f64::consts::PI * t) };
                let u = (t + span as f64 / 2.0) / span as f64;
                let w = 0.35875 - 0.48829 * (2.0 * std::f64::consts::PI * u).cos() + 0.14128 * (4.0 * std::f64::consts::PI * u).cos()
                    - 0.01168 * (6.0 * std::f64::consts::PI * u).cos();
                *r = sinc * w.max(0.0);
            }
            let sum: f64 = row.iter().sum();
            for j in 0..span {
                table[p * span + j] = (row[j] / sum) as f32;
            }
        }
        Self { step, span, table, buffer: vec![0.0; span], position: (span / 2) as f64 }
    }

    pub fn process(&mut self, x: &[f32], out: &mut Vec<f32>) {
        if x.is_empty() {
            return;
        }
        self.buffer.extend_from_slice(x);
        let span = self.span;
        let half = span / 2;
        let mut pos = self.position;
        let count = self.buffer.len();
        while (pos as usize) + half < count {
            let base = pos as usize;
            let scaled = (pos - base as f64) * PHASES as f64;
            let p = scaled as usize;
            let mix = (scaled - p as f64) as f32;
            let src = &self.buffer[base + 1 - half..base + 1 - half + span];
            let ta = &self.table[p * span..(p + 1) * span];
            let tb = &self.table[(p + 1) * span..(p + 2) * span];
            let (mut a, mut c) = (0f32, 0f32);
            for k in 0..span {
                a += src[k] * ta[k];
                c += src[k] * tb[k];
            }
            out.push(a + (c - a) * mix);
            pos += self.step;
        }
        let drop = ((pos as isize) - half as isize + 1).clamp(0, self.buffer.len() as isize) as usize;
        if drop > 0 {
            self.buffer.drain(..drop);
            pos -= drop as f64;
        }
        self.position = pos;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_a_tone_and_the_rate() {
        let mut r = Resampler::new(62_500.0, 48_000.0, 32);
        let x: Vec<f32> = (0..62_500).map(|i| (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / 62_500.0).sin() as f32).collect();
        let mut out = Vec::new();
        for c in x.chunks(1000) {
            r.process(c, &mut out);
        }
        assert!((out.len() as i64 - 48_000).abs() < 40, "{} samples", out.len());
        let rms = (out[4000..40_000].iter().map(|v| v * v).sum::<f32>() / 36_000.0).sqrt();
        assert!((rms - std::f32::consts::FRAC_1_SQRT_2).abs() < 0.01, "rms {rms}");
    }
}
