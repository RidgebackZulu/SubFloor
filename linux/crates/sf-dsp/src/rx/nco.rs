//! A numerically controlled oscillator for frequency shifts.

use crate::C32;

#[derive(Clone, Copy, Debug)]
pub struct Nco {
    z: C32,
    step: C32,
}

impl Default for Nco {
    fn default() -> Self {
        Self { z: C32::new(1.0, 0.0), step: C32::new(1.0, 0.0) }
    }
}

impl Nco {
    pub fn new(hz: f64, rate: f64) -> Self {
        let mut n = Self::default();
        n.set(hz, rate);
        n
    }

    /// Mixing multiplies by e^{+j2πft}: use −f to move a signal at +f to DC.
    pub fn set(&mut self, hz: f64, rate: f64) {
        let w = 2.0 * std::f64::consts::PI * hz / rate;
        self.step = C32::new(w.cos() as f32, w.sin() as f32);
    }

    pub fn mix(&mut self, x: &mut [C32]) {
        let mut z = self.z;
        for v in x.iter_mut() {
            *v *= z;
            z *= self.step;
        }
        self.z = z / z.norm();
    }

    /// Appends Re{x · e^{+j2πft}}.
    pub fn mix_real(&mut self, x: &[C32], out: &mut Vec<f32>) {
        let mut z = self.z;
        for v in x {
            out.push(v.re * z.re - v.im * z.im);
            z *= self.step;
        }
        self.z = z / z.norm();
    }
}
