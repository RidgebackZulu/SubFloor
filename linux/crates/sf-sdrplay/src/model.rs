//! The RSP models and what each one offers.

use crate::ffi;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Model {
    Rsp1,
    Rsp1a,
    Rsp1b,
    Rsp2,
    RspDuo,
    RspDx,
    RspDxR2,
}

impl Model {
    pub fn from_hw(hw: u8) -> Option<Self> {
        Some(match hw {
            ffi::RSP1_ID => Self::Rsp1,
            ffi::RSP1A_ID => Self::Rsp1a,
            ffi::RSP1B_ID => Self::Rsp1b,
            ffi::RSP2_ID => Self::Rsp2,
            ffi::RSPDUO_ID => Self::RspDuo,
            ffi::RSPDX_ID => Self::RspDx,
            ffi::RSPDXR2_ID => Self::RspDxR2,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Rsp1 => "RSP1",
            Self::Rsp1a => "RSP1A",
            Self::Rsp1b => "RSP1B",
            Self::Rsp2 => "RSP2",
            Self::RspDuo => "RSPduo",
            Self::RspDx => "RSPdx",
            Self::RspDxR2 => "RSPdx-R2",
        }
    }

    pub fn is_dx(self) -> bool {
        matches!(self, Self::RspDx | Self::RspDxR2)
    }

    pub fn has_bias_t(self) -> bool {
        self != Self::Rsp1
    }

    pub fn has_fm_notch(self) -> bool {
        self != Self::Rsp1
    }

    pub fn has_dab_notch(self) -> bool {
        matches!(self, Self::Rsp1a | Self::Rsp1b | Self::RspDuo | Self::RspDx | Self::RspDxR2)
    }

    pub fn has_hdr(self) -> bool {
        self.is_dx()
    }

    /// The antenna inputs, by name.
    pub fn antennas(self) -> &'static [&'static str] {
        match self {
            Self::Rsp2 => &["A", "B", "HI-Z"],
            Self::RspDuo => &["50 Ω", "HI-Z"],
            Self::RspDx | Self::RspDxR2 => &["A", "B", "C"],
            _ => &[],
        }
    }

    /// LNA attenuation, dB, for each LNA state at `freq_hz` — from SDRplay's gain tables where
    /// SubFloor knows them (the RSP1A family); otherwise None and the panel shows state numbers.
    pub fn lna_attenuation_db(self, freq_hz: f64) -> Option<&'static [f32]> {
        match self {
            Self::Rsp1a | Self::Rsp1b | Self::RspDuo => Some(sf_dsp::rsp::lna_attenuation_db(freq_hz)),
            _ => None,
        }
    }

    /// How many LNA states the model has at `freq_hz`.
    pub fn lna_states(self, freq_hz: f64) -> usize {
        if let Some(t) = self.lna_attenuation_db(freq_hz) {
            return t.len();
        }
        match self {
            Self::Rsp1 => 4,
            Self::Rsp2 => {
                if freq_hz < 420e6 {
                    9
                } else {
                    6
                }
            }
            Self::RspDx | Self::RspDxR2 => {
                if freq_hz < 50e6 {
                    20
                } else if freq_hz < 1000e6 {
                    27
                } else {
                    19
                }
            }
            _ => 10,
        }
    }
}
