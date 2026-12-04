//! WSPR: 2-minute slots of continuous-phase 4-FSK (1.46 Hz spacing, 0.68 s symbols, 162 symbols),
//! a K = 32 rate-1/2 convolutional code decoded by a Fano sequential decoder. A port of the Mac
//! app's WSPR modem, written there from public protocol descriptions.

pub mod codec;
pub mod decoder;
pub mod encoder;
pub mod fano;

pub use decoder::{Detection, decode};
