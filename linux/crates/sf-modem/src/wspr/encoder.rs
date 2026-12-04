//! The WSPR modulator, for tests and the demo band: one 120 s slot. Continuous-phase 4-FSK, symbol s
//! at `audio_hz + (s − 1.5)·12000/8192` Hz (so `audio_hz` is the centre), 8192 samples per symbol at
//! 12 kHz, starting 1 s into the slot.

pub const TONE_SPACING: f64 = 12_000.0 / 8_192.0;
pub const SLOT_SECONDS: f64 = 120.0;
pub const START_SECONDS: f64 = 1.0;

pub fn audio(call: &str, grid: &str, power_dbm: i32, audio_hz: f64, sample_rate: f64, amplitude: f32) -> Option<Vec<f32>> {
    let symbols = super::codec::channel_symbols(call, grid, power_dbm)?;
    Some(audio_from(&symbols, audio_hz, sample_rate, amplitude, START_SECONDS))
}

/// One slot from channel symbols, starting `start` seconds in.
pub fn audio_from(symbols: &[u8], audio_hz: f64, sample_rate: f64, amplitude: f32, start: f64) -> Vec<f32> {
    let mut out = vec![0.0f32; (SLOT_SECONDS * sample_rate).round() as usize];
    let first = (start * sample_rate).round() as usize;
    let symbol_seconds = 1.0 / TONE_SPACING;
    let mut phase = 0.0f64;
    let mut n = first;
    for (k, &s) in symbols.iter().enumerate() {
        let end = out.len().min(first + ((k + 1) as f64 * symbol_seconds * sample_rate).round() as usize);
        let step = 2.0 * std::f64::consts::PI * (audio_hz + (s as f64 - 1.5) * TONE_SPACING) / sample_rate;
        while n < end {
            out[n] = amplitude * phase.sin() as f32;
            phase += step;
            if phase > 2.0 * std::f64::consts::PI {
                phase -= 2.0 * std::f64::consts::PI;
            }
            n += 1;
        }
    }
    out
}
