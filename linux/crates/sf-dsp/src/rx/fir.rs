//! FIR design and streaming decimating filters.

use crate::C32;

/// Windowed-sinc low-pass with unity DC gain; `cutoff` in cycles/sample (0–0.5). The tap count is
/// made odd, so the filter is symmetric with a whole-sample delay.
pub fn lowpass(taps: usize, cutoff: f64) -> Vec<f32> {
    let n = taps | 1;
    // A symmetric window over exactly n points.
    let w: Vec<f64> = (0..n)
        .map(|i| {
            let x = 2.0 * std::f64::consts::PI * i as f64 / (n - 1).max(1) as f64;
            0.35875 - 0.48829 * x.cos() + 0.14128 * (2.0 * x).cos() - 0.01168 * (3.0 * x).cos()
        })
        .collect();
    let mid = (n - 1) as f64 / 2.0;
    let h: Vec<f64> = (0..n)
        .map(|i| {
            let x = i as f64 - mid;
            let sinc = if x == 0.0 { 2.0 * cutoff } else { (2.0 * std::f64::consts::PI * cutoff * x).sin() / (std::f64::consts::PI * x) };
            sinc * w[i]
        })
        .collect();
    let sum: f64 = h.iter().sum();
    h.iter().map(|v| (v / sum) as f32).collect()
}

/// Taps for a transition band of `transition` cycles/sample (Blackman-Harris: about 6/N), odd, capped.
pub fn tap_count(transition: f64, max: usize) -> usize {
    ((6.0 / transition).ceil() as usize).min(max) | 1
}

/// Stage factors (8, 4 or 2) that bring `input_rate` as low as possible while staying at or above
/// `minimum_rate`.
pub fn decimation_plan(input_rate: f64, minimum_rate: f64) -> Vec<usize> {
    let mut rate = input_rate;
    let mut out = Vec::new();
    while rate / 2.0 >= minimum_rate {
        let f = if rate / 8.0 >= minimum_rate {
            8
        } else if rate / 4.0 >= minimum_rate {
            4
        } else {
            2
        };
        out.push(f);
        rate /= f as f64;
    }
    out
}

/// A streaming FIR with integer decimation, over samples of type T (f32 or complex).
#[derive(Clone, Debug)]
pub struct Decimator<T> {
    taps: Vec<f32>,
    factor: usize,
    history: Vec<T>,
    /// Input samples to skip before the next output (keeps the decimation phase across blocks).
    phase: usize,
}

pub trait Sample: Copy + Default + std::ops::Add<Output = Self> + std::ops::Mul<f32, Output = Self> {}
impl Sample for f32 {}
impl Sample for C32 {}

impl<T: Sample> Decimator<T> {
    pub fn new(mut taps: Vec<f32>, factor: usize) -> Self {
        let n = taps.len();
        // Stored reversed, so each output is a plain dot product with its window.
        taps.reverse();
        Self { taps, factor: factor.max(1), history: vec![T::default(); n.saturating_sub(1)], phase: 0 }
    }

    pub fn factor(&self) -> usize {
        self.factor
    }

    /// Filters `input`, appending every `factor`-th output to `out`.
    pub fn process(&mut self, input: &[T], out: &mut Vec<T>) {
        let p = self.taps.len();
        self.history.extend_from_slice(input);
        let mut i = self.phase;
        // Output k uses history[i .. i + p] (the newest sample last).
        while i + p <= self.history.len() {
            out.push(dot(&self.history[i..i + p], &self.taps));
            i += self.factor;
        }
        // Everything before the next output's window can go; the phase carries a decimation step
        // that runs past the end of this block.
        let drop = i.min(self.history.len());
        self.history.drain(..drop);
        self.phase = i - drop;
    }
}

/// A dot product in four independent sums, which the compiler turns into vector code.
#[inline]
fn dot<T: Sample>(x: &[T], h: &[f32]) -> T {
    let mut acc = [T::default(); 4];
    let xs = x.chunks_exact(4);
    let hs = h.chunks_exact(4);
    let (xr, hr) = (xs.remainder(), hs.remainder());
    for (xc, hc) in xs.zip(hs) {
        for k in 0..4 {
            acc[k] = acc[k] + xc[k] * hc[k];
        }
    }
    let mut sum = (acc[0] + acc[1]) + (acc[2] + acc[3]);
    for (v, &c) in xr.iter().zip(hr) {
        sum = sum + *v * c;
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lowpass_passes_dc_and_stops_high() {
        let h = lowpass(101, 0.1);
        let gain = |f: f64| {
            let (mut re, mut im) = (0.0f64, 0.0f64);
            for (k, &v) in h.iter().enumerate() {
                re += v as f64 * (2.0 * std::f64::consts::PI * f * k as f64).cos();
                im -= v as f64 * (2.0 * std::f64::consts::PI * f * k as f64).sin();
            }
            (re * re + im * im).sqrt()
        };
        assert!((gain(0.0) - 1.0).abs() < 1e-6);
        assert!(gain(0.05) > 0.99);
        assert!(gain(0.2) < 1e-4);
    }

    #[test]
    fn decimator_matches_one_shot_filtering_across_blocks() {
        let taps = lowpass(31, 0.1);
        let x: Vec<f32> = (0..1000).map(|i| ((i * 7919) % 101) as f32 / 50.0 - 1.0).collect();
        let mut whole = Decimator::new(taps.clone(), 4);
        let mut a = Vec::new();
        whole.process(&x, &mut a);
        let mut parts = Decimator::new(taps, 4);
        let mut b = Vec::new();
        for chunk in x.chunks(37) {
            parts.process(chunk, &mut b);
        }
        assert_eq!(a.len(), b.len());
        for (u, v) in a.iter().zip(&b) {
            assert!((u - v).abs() < 1e-6);
        }
    }

    #[test]
    fn plan_reaches_the_floor() {
        assert_eq!(decimation_plan(2e6, 24e3), vec![8, 8]);
        assert_eq!(decimation_plan(2e6, 300e3), vec![4]);
    }
}
