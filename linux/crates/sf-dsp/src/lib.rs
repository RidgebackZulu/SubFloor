//! SubFloor's signal processing: the sources (the demo band now, the RSP in M1), the spectrum
//! analyzer, and (from M2) the receiver chain.

pub mod analyzer;
pub mod demo;
pub mod morse;
pub mod rsp;
pub mod rx;
pub mod window;

pub use rustfft::num_complex::Complex32 as C32;

/// A block of IQ samples with the tuning it was taken at, so everything downstream (the waterfall
/// above all) can place it correctly even while the radio is being retuned.
#[derive(Clone, Debug)]
pub struct IqBlock {
    /// Shared, so the analyzer and the receiver read the same samples without copying them.
    pub samples: std::sync::Arc<Vec<C32>>,
    /// The centre frequency of these samples, in Hz.
    pub center_hz: f64,
    /// The sample rate (after decimation), in Hz.
    pub rate_hz: f64,
    /// Stream time of the first sample, in seconds.
    pub t0: f64,
    /// True when the ADC clipped in this block (the RSP's power-overload warning).
    pub overload: bool,
    /// Which stream this came from: 0 for the demo band, a new number each time the RSP starts.
    /// The analyzer starts afresh when it changes, as on a retune.
    pub stream: u32,
}

/// An `f64` that can be shared between threads without a lock.
#[derive(Debug, Default)]
pub struct AtomicF64(std::sync::atomic::AtomicU64);

impl AtomicF64 {
    pub fn new(v: f64) -> Self {
        Self(std::sync::atomic::AtomicU64::new(v.to_bits()))
    }
    pub fn get(&self) -> f64 {
        f64::from_bits(self.0.load(std::sync::atomic::Ordering::Relaxed))
    }
    pub fn set(&self, v: f64) {
        self.0.store(v.to_bits(), std::sync::atomic::Ordering::Relaxed)
    }
}
