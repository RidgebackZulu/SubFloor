//! The audio AGC (port of SubFloor's Swift AGC) and a sliding power meter.

use crate::C32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgcSpeed {
    Off,
    Fast,
    Medium,
    Slow,
}

impl AgcSpeed {
    fn decay_s(self) -> Option<f64> {
        match self {
            Self::Off => None,
            Self::Fast => Some(0.1),
            Self::Medium => Some(0.5),
            Self::Slow => Some(2.0),
        }
    }
}

/// A peak-envelope AGC: fast attack (2 ms), the speed's decay. Off: a fixed gain.
pub struct Agc {
    speed: AgcSpeed,
    rate: f64,
    envelope: f32,
    attack: f32,
    decay: f32,
    pub target: f32,
    pub max_gain: f32,
}

impl Agc {
    pub fn new(speed: AgcSpeed, rate: f64) -> Self {
        let mut a = Self { speed, rate, envelope: 1e-4, attack: 0.0, decay: 0.0, target: 0.25, max_gain: 10_000.0 };
        a.configure();
        a
    }

    /// Changes speed without touching the envelope, so there is no jump in level.
    pub fn set_speed(&mut self, speed: AgcSpeed) {
        self.speed = speed;
        self.configure();
    }

    fn configure(&mut self) {
        self.attack = (1.0 - (-1.0 / (0.002 * self.rate)).exp()) as f32;
        self.decay = (-1.0 / (self.speed.decay_s().unwrap_or(1.0) * self.rate)).exp() as f32;
    }

    pub fn process(&mut self, x: &mut [f32]) {
        if self.speed == AgcSpeed::Off {
            for v in x.iter_mut() {
                *v *= 10.0;
            }
            return;
        }
        let mut env = self.envelope;
        for v in x.iter_mut() {
            let a = v.abs();
            env = if a > env { env + self.attack * (a - env) } else { env * self.decay };
            *v *= self.max_gain.min(self.target / env.max(1e-9));
        }
        self.envelope = env;
    }
}

/// Mean power of a complex stream over the last `window` samples.
pub struct MovingPower {
    squares: Vec<f32>,
    next: usize,
    filled: usize,
    sum: f64,
}

impl MovingPower {
    pub fn new(window: usize) -> Self {
        Self { squares: vec![0.0; window.max(1)], next: 0, filled: 0, sum: 0.0 }
    }

    pub fn add(&mut self, x: &[C32]) {
        let n = self.squares.len();
        for v in x {
            let p = v.norm_sqr();
            self.sum += p as f64 - self.squares[self.next] as f64;
            self.squares[self.next] = p;
            self.filled = (self.filled + 1).min(n);
            self.next += 1;
            if self.next == n {
                self.next = 0;
                self.sum = self.squares.iter().map(|&s| s as f64).sum();
            }
        }
    }

    pub fn mean(&self) -> f32 {
        if self.filled == 0 { 0.0 } else { (self.sum.max(0.0) / self.filled as f64) as f32 }
    }
}
