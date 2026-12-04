//! An impulse noise blanker for the IQ (ignition, electric fences, lightning): samples far above the
//! recent average are cut, with a short fade either side, before they are filtered into the channel
//! (where a filter would smear each impulse into a long burst).

use crate::C32;

pub struct Blanker {
    /// Blank above this many times the average power.
    threshold: f32,
    avg: f32,
    avg_k: f32,
    hold: usize,
    /// Samples still to blank.
    left: usize,
    /// Delay line, so blanking also covers the moment before an impulse is detected.
    delay: Vec<C32>,
    pos: usize,
    gain: f32,
    ramp: f32,
    pub blanked: u64,
}

impl Blanker {
    /// `level` 0 (gentle) to 1 (aggressive).
    pub fn new(rate: f64, level: f32) -> Self {
        let level = level.clamp(0.0, 1.0);
        // Threshold 30× (15 dB) at level 0 down to 4× (6 dB) at level 1.
        let threshold = 30.0 * (4.0f32 / 30.0).powf(level);
        let delay = ((rate * 20e-6) as usize).max(2);
        Self {
            threshold,
            avg: 0.0,
            avg_k: (1.0 / (rate * 0.02)) as f32,
            hold: ((rate * 60e-6) as usize).max(4),
            left: 0,
            delay: vec![C32::new(0.0, 0.0); delay],
            pos: 0,
            gain: 1.0,
            ramp: (1.0 / (rate * 5e-6).max(1.0)) as f32,
            blanked: 0,
        }
    }

    pub fn process(&mut self, x: &mut [C32]) {
        let n = self.delay.len();
        for v in x.iter_mut() {
            let p = v.norm_sqr();
            if self.avg > 0.0 && p > self.threshold * self.avg {
                self.left = self.hold + n;
            } else {
                // Impulses do not raise the average.
                self.avg += self.avg_k * (p - self.avg);
            }
            let delayed = std::mem::replace(&mut self.delay[self.pos], *v);
            self.pos = (self.pos + 1) % n;
            let target = if self.left > 0 { 0.0 } else { 1.0 };
            if self.left > 0 {
                self.left -= 1;
                self.blanked += 1;
            }
            self.gain = if target < self.gain { (self.gain - self.ramp).max(0.0) } else { (self.gain + self.ramp).min(1.0) };
            *v = delayed * self.gain;
        }
    }
}
