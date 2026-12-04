//! FFT windows.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WindowKind {
    BlackmanHarris,
    Nuttall,
    Hann,
    FlatTop,
    Rectangular,
}

impl WindowKind {
    pub const ALL: [WindowKind; 5] = [Self::BlackmanHarris, Self::Nuttall, Self::Hann, Self::FlatTop, Self::Rectangular];

    pub fn label(self) -> &'static str {
        match self {
            Self::BlackmanHarris => "B-HARRIS",
            Self::Nuttall => "NUTTALL",
            Self::Hann => "HANN",
            Self::FlatTop => "FLAT-TOP",
            Self::Rectangular => "RECT",
        }
    }

    pub fn coefficients(self, n: usize) -> Vec<f32> {
        // Periodic windows (divide by n, not n − 1): the right choice for spectral analysis.
        let cosine_sum = |a: &[f64]| -> Vec<f32> {
            (0..n)
                .map(|i| {
                    let x = 2.0 * std::f64::consts::PI * i as f64 / n as f64;
                    let mut v = 0.0;
                    for (k, &ak) in a.iter().enumerate() {
                        let sign = if k % 2 == 0 { 1.0 } else { -1.0 };
                        v += sign * ak * (k as f64 * x).cos();
                    }
                    v as f32
                })
                .collect()
        };
        match self {
            Self::BlackmanHarris => cosine_sum(&[0.35875, 0.48829, 0.14128, 0.01168]),
            Self::Nuttall => cosine_sum(&[0.355768, 0.487396, 0.144232, 0.012604]),
            Self::Hann => cosine_sum(&[0.5, 0.5]),
            Self::FlatTop => cosine_sum(&[0.21557895, 0.41663158, 0.277263158, 0.083578947, 0.006947368]),
            Self::Rectangular => vec![1.0; n],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_are_symmetric_and_peak_near_one() {
        for kind in WindowKind::ALL {
            let w = kind.coefficients(1024);
            let peak = w.iter().cloned().fold(f32::MIN, f32::max);
            assert!((peak - 1.0).abs() < 0.01 || kind == WindowKind::FlatTop, "{kind:?} peak {peak}");
            for i in 1..512 {
                assert!((w[i] - w[1024 - i]).abs() < 1e-5, "{kind:?} not symmetric at {i}");
            }
        }
    }
}
