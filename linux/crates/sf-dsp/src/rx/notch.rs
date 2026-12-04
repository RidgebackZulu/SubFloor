//! The automatic notch: an adaptive line enhancer (normalised LMS) that learns the steady tones in
//! the audio (carriers, heterodynes) and subtracts them, leaving speech, which it cannot predict.

pub struct AutoNotch {
    taps: Vec<f32>,
    line: Vec<f32>,
    pos: usize,
    delay: usize,
    mu: f32,
}

impl AutoNotch {
    pub fn new(rate: f64) -> Self {
        let n = 64;
        let delay = ((rate * 0.001) as usize).max(1);
        Self { taps: vec![0.0; n], line: vec![0.0; n + delay], pos: 0, delay, mu: 0.004 }
    }

    pub fn process(&mut self, x: &mut [f32]) {
        let n = self.taps.len();
        let len = self.line.len();
        for v in x.iter_mut() {
            // Predict this sample from samples `delay` and more ago.
            let mut y = 0.0;
            let mut energy = 1e-6;
            for k in 0..n {
                let s = self.line[(self.pos + len - self.delay - k) % len];
                y += self.taps[k] * s;
                energy += s * s;
            }
            let e = *v - y;
            let g = self.mu * e / energy;
            for k in 0..n {
                let s = self.line[(self.pos + len - self.delay - k) % len];
                self.taps[k] = (self.taps[k] + g * s) * 0.99999;
            }
            self.line[self.pos] = *v;
            self.pos = (self.pos + 1) % len;
            *v = e;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_a_steady_tone() {
        let mut n = AutoNotch::new(48_000.0);
        let mut x: Vec<f32> = (0..96_000).map(|i| (2.0 * std::f64::consts::PI * 1000.0 * i as f64 / 48_000.0).sin() as f32).collect();
        n.process(&mut x);
        let tail = &x[80_000..];
        let rms = (tail.iter().map(|v| v * v).sum::<f32>() / tail.len() as f32).sqrt();
        assert!(rms < 0.07, "tone left at rms {rms}");
    }
}
