//! FT8: 15 s slots of 8-FSK (6.25 Hz spacing, 0.16 s symbols, 79 symbols), LDPC (174,91) coded.
//!
//! The vendored ft8_lib (Sources/CFT8) finds the candidates and does the forward error correction;
//! `decoder` adds the Mac app's sharper demodulator in front of it.

pub mod decoder;
pub mod encoder;
mod ffi;

pub use decoder::{Detection, decode};
pub use encoder::{audio, tones};
