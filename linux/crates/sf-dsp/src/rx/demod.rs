//! Demodulators: channel-rate complex samples in, real audio (at the same rate) out.

use super::nco::Nco;
use crate::C32;

pub enum Demod {
    Am(Am),
    Sam(Sam),
    Fm(Fm),
    /// SSB and CW: a product detector that moves the passband back up to audio.
    Product(Nco),
}

impl Demod {
    pub fn process(&mut self, x: &[C32], out: &mut Vec<f32>) {
        match self {
            Demod::Am(d) => d.process(x, out),
            Demod::Sam(d) => d.process(x, out),
            Demod::Fm(d) => d.process(x, out),
            Demod::Product(nco) => nco.mix_real(x, out),
        }
    }
}

/// A DC blocker: y[n] = x[n] − x[n−1] + a·y[n−1].
#[derive(Default)]
struct DcBlock {
    prev_in: f32,
    prev_out: f32,
}

impl DcBlock {
    #[inline]
    fn step(&mut self, x: f32) -> f32 {
        let y = x - self.prev_in + 0.999 * self.prev_out;
        self.prev_in = x;
        self.prev_out = y;
        y
    }
}

/// Envelope detector.
#[derive(Default)]
pub struct Am {
    dc: DcBlock,
}

impl Am {
    fn process(&mut self, x: &[C32], out: &mut Vec<f32>) {
        for s in x {
            out.push(self.dc.step(s.norm()));
        }
    }
}

/// Synchronous AM: a phase-locked loop follows the carrier and the audio is the in-phase part.
/// Unlike the envelope detector it does not distort when selective fading eats the carrier.
pub struct Sam {
    phase: f32,
    freq: f32,
    alpha: f32,
    beta: f32,
    limit: f32,
    dc: DcBlock,
}

impl Sam {
    pub fn new(rate: f64) -> Self {
        // Loop bandwidth about 25 Hz, critically damped; it pulls in over ±1 kHz.
        let bn = 25.0 / rate;
        let zeta = 0.707;
        let wn = (bn * 8.0 * zeta / (4.0 * zeta * zeta + 1.0)) as f32;
        Self {
            phase: 0.0,
            freq: 0.0,
            alpha: 2.0 * 0.707 * wn,
            beta: wn * wn,
            limit: (2.0 * std::f64::consts::PI * 1000.0 / rate) as f32,
            dc: DcBlock::default(),
        }
    }

    fn process(&mut self, x: &[C32], out: &mut Vec<f32>) {
        for s in x {
            let (sin, cos) = self.phase.sin_cos();
            let y = *s * C32::new(cos, -sin);
            let err = y.im.atan2(y.re.abs().max(1e-12)) * y.re.signum();
            self.freq = (self.freq + self.beta * err).clamp(-self.limit, self.limit);
            self.phase += self.freq + self.alpha * err;
            if self.phase > std::f32::consts::PI {
                self.phase -= std::f32::consts::TAU;
            } else if self.phase < -std::f32::consts::PI {
                self.phase += std::f32::consts::TAU;
            }
            out.push(self.dc.step(y.re));
        }
    }
}

/// Quadrature discriminator: 1.0 out for `deviation` Hz. Optional de-emphasis (time constant, s).
pub struct Fm {
    scale: f32,
    deemphasis: Option<f32>,
    state: f32,
    prev: C32,
}

impl Fm {
    pub fn new(rate: f64, deviation: f64, deemphasis_s: Option<f64>) -> Self {
        Self {
            scale: (rate / (2.0 * std::f64::consts::PI * deviation)) as f32,
            deemphasis: deemphasis_s.filter(|t| *t > 0.0).map(|t| (-1.0 / (rate * t)).exp() as f32),
            state: 0.0,
            prev: C32::new(1.0, 0.0),
        }
    }

    fn process(&mut self, x: &[C32], out: &mut Vec<f32>) {
        for &s in x {
            let d = s * self.prev.conj();
            self.prev = s;
            let mut y = d.im.atan2(d.re) * self.scale;
            if let Some(a) = self.deemphasis {
                self.state = a * self.state + (1.0 - a) * y;
                y = self.state;
            }
            out.push(y);
        }
    }
}
