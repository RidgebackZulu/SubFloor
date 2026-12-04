//! Test signals: tones and white Gaussian noise at a known SNR (the WSJT convention: the signal's
//! steady power over the noise power in 2.5 kHz). Deterministic for a seed; also used by the demo
//! band.

/// SplitMix64, as the Mac app's tests use.
pub struct SplitMix64(u64);

impl SplitMix64 {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in (0, 1].
    pub fn uniform(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 + 1.0) / (1u64 << 53) as f64
    }
}

/// Adds N(0, σ²) to every sample (Box–Muller pairs).
pub fn add_gaussian(out: &mut [f32], sigma: f64, seed: u64) {
    let mut rng = SplitMix64::new(seed);
    let mut i = 0;
    while i < out.len() {
        let r = (-2.0 * rng.uniform().ln()).sqrt();
        let theta = 2.0 * std::f64::consts::PI * rng.uniform();
        out[i] += (sigma * r * theta.cos()) as f32;
        if i + 1 < out.len() {
            out[i + 1] += (sigma * r * theta.sin()) as f32;
        }
        i += 2;
    }
}

/// `x` plus noise for `snr_db` in 2.5 kHz. `signal_power` is the signal's steady power (pass it
/// whenever `x` holds silence or several signals); None: the mean square of `x`.
pub fn awgn(x: &[f32], snr_db: f64, sample_rate: f64, seed: u64, signal_power: Option<f64>) -> Vec<f32> {
    let p = signal_power.unwrap_or_else(|| x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64);
    let sigma2 = p / 10f64.powf(snr_db / 10.0) * (sample_rate / 2.0) / 2_500.0;
    let mut out = x.to_vec();
    add_gaussian(&mut out, sigma2.sqrt(), seed);
    out
}

/// White Gaussian noise alone.
pub fn noise(seconds: f64, sigma: f64, seed: u64, sample_rate: f64) -> Vec<f32> {
    let mut out = vec![0.0; (seconds * sample_rate) as usize];
    add_gaussian(&mut out, sigma, seed);
    out
}

pub fn tone(hz: f64, seconds: f64, amplitude: f32, sample_rate: f64) -> Vec<f32> {
    (0..(seconds * sample_rate) as usize)
        .map(|i| amplitude * (2.0 * std::f64::consts::PI * hz * i as f64 / sample_rate).sin() as f32)
        .collect()
}
