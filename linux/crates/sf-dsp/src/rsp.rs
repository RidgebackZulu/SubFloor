//! What an RSP offers: sample rates, decimation, IF bandwidths, gain tables. The demo source
//! models the same controls, so the front panel behaves the same with and without a radio.

/// Sample rates the panel offers (the RSP takes any rate from 2 to 10.66 MS/s).
pub const SAMPLE_RATES: [f64; 7] = [2e6, 3e6, 4e6, 5e6, 6e6, 8e6, 10e6];
pub const DECIMATIONS: [u32; 6] = [1, 2, 4, 8, 16, 32];
/// IF filter bandwidths, kHz.
pub const IF_BANDWIDTHS_KHZ: [u32; 8] = [200, 300, 600, 1536, 5000, 6000, 7000, 8000];

/// Hardware AGC loop speeds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HwAgc {
    Off,
    Hz5,
    Hz50,
    Hz100,
}

impl HwAgc {
    pub const ALL: [HwAgc; 4] = [Self::Off, Self::Hz5, Self::Hz50, Self::Hz100];
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Hz5 => "5 Hz",
            Self::Hz50 => "50 Hz",
            Self::Hz100 => "100 Hz",
        }
    }
}

/// LNA attenuation in dB for each LNA state of an RSP1A/RSP1B at `freq_hz` (SDRplay API
/// specification, gain reduction tables).
pub fn lna_attenuation_db(freq_hz: f64) -> &'static [f32] {
    match freq_hz {
        f if f < 60e6 => &[0.0, 6.0, 12.0, 18.0, 37.0, 42.0, 61.0],
        f if f < 420e6 => &[0.0, 6.0, 12.0, 18.0, 20.0, 26.0, 32.0, 38.0, 57.0, 62.0],
        f if f < 1000e6 => &[0.0, 7.0, 13.0, 19.0, 20.0, 27.0, 33.0, 39.0, 45.0, 64.0],
        _ => &[0.0, 6.0, 12.0, 20.0, 26.0, 32.0, 38.0, 43.0, 62.0],
    }
}

/// The IF filter that suits a sample rate: the widest one that fits inside it.
pub fn if_bandwidth_for_rate(rate_hz: f64) -> u32 {
    IF_BANDWIDTHS_KHZ.iter().copied().filter(|&k| (k as f64) * 1e3 <= rate_hz).max().unwrap_or(200)
}
