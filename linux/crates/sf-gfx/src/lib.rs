//! SubFloor's GPU drawing: the spectrum, the waterfall and the front panel.

pub use egui_wgpu::wgpu;

pub mod colormap;
pub mod display;
pub mod timer;
pub mod widgets;

/// Output levels per channel of a target format: 1023 for 10-bit, else 255. Shaders dither by one
/// of these steps (the LEVELS override constant).
pub fn levels(format: wgpu::TextureFormat) -> f64 {
    if format == wgpu::TextureFormat::Rgb10a2Unorm { 1023.0 } else { 255.0 }
}
