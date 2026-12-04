//! SubFloor's digital-mode decoders, ported from the Mac app's Modems module: FT8 (the vendored
//! ft8_lib finds the signals and corrects the errors; a sharper demodulator sits in front), WSPR,
//! CW, PSK31 and RTTY. All work on 12 kHz audio from the modem channel.

pub mod channel;
pub mod cw;
pub mod engine;
pub mod ft8;
pub mod psk31;
pub mod signals;
pub mod util;
pub mod wspr;

/// The digital modes. The names are stable (they are saved in the settings).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModeId {
    Cw,
    Psk31,
    Rtty,
    Ft8,
    Wspr,
}

impl ModeId {
    pub const ALL: [ModeId; 5] = [Self::Cw, Self::Psk31, Self::Rtty, Self::Ft8, Self::Wspr];

    pub fn label(self) -> &'static str {
        match self {
            Self::Cw => "CW",
            Self::Psk31 => "PSK31",
            Self::Rtty => "RTTY",
            Self::Ft8 => "FT8",
            Self::Wspr => "WSPR",
        }
    }

    /// Decoded per fixed time slot (FT8, WSPR) rather than as a stream.
    pub fn is_slot_mode(self) -> bool {
        matches!(self, Self::Ft8 | Self::Wspr)
    }

    pub fn slot_seconds(self) -> f64 {
        match self {
            Self::Ft8 => 15.0,
            Self::Wspr => 120.0,
            _ => 0.0,
        }
    }
}

/// One decoded message from a slot mode.
#[derive(Clone, Debug, PartialEq)]
pub struct SlotDecode {
    pub mode: ModeId,
    /// Unix seconds of the slot's start.
    pub slot_start: f64,
    /// Audio frequency in the modem channel (FT8: tone 0; WSPR: the centre).
    pub frequency_hz: f64,
    pub snr_db: f32,
    /// Start of the transmission less its nominal start.
    pub time_offset: f64,
    pub message: String,
}

/// Decodes one signal from 12 kHz audio, at its own audio frequency.
pub trait SignalDecoder: Send {
    /// Where it is decoding now (it follows the signal with its own AFC).
    fn frequency_hz(&self) -> f64;
    /// "CW 20WPM", "PSK31", "RTTY 45/170"…
    fn submode(&self) -> String;
    /// Consumes audio and returns any newly decoded text.
    fn process(&mut self, audio: &[f32]) -> String;
    fn reset(&mut self);
}

/// Audio rate the decoders work at.
pub const RATE: f64 = 12_000.0;
