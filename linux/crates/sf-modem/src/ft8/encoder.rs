//! The FT8 modulator, for tests and the demo band: one 15 s slot of audio. The message is packed and
//! encoded by ft8_lib; the waveform is ft8_lib's GFSK (BT 2.0, the frequency pulse truncated to three
//! symbols, raised-cosine ramps over the first and last eighth of a symbol). Tone t sits at
//! `audio_hz + 6.25·t`; the transmission starts 0.5 s into the slot and lasts 12.64 s.

pub const SYMBOL_SECONDS: f64 = 0.16;
pub const TONE_SPACING: f64 = 6.25;
pub const TONE_COUNT: usize = 79;
pub const BT: f64 = 2.0;
pub const SLOT_SECONDS: f64 = 15.0;
pub const START_SECONDS: f64 = 0.5;

/// The 79 tones (0…7) of `message` (any case), if it can be packed.
pub fn tones(message: &str) -> Option<[u8; TONE_COUNT]> {
    super::ffi::encode(&message.to_uppercase())
}

/// One slot holding `message`, or None if it cannot be packed.
pub fn audio(message: &str, audio_hz: f64, sample_rate: f64, amplitude: f32) -> Option<Vec<f32>> {
    if !(sample_rate > 0.0 && sample_rate.is_finite()) {
        return None;
    }
    let tones = tones(message)?;
    let mut out = vec![0.0f32; (SLOT_SECONDS * sample_rate).round() as usize];
    let wave = waveform(&tones, audio_hz, sample_rate);
    let start = (START_SECONDS * sample_rate).round() as usize;
    for (i, x) in wave.iter().enumerate() {
        if start + i < out.len() {
            out[start + i] = amplitude * x;
        }
    }
    Some(out)
}

/// Unit-amplitude GFSK for `tones`, tone 0 at `audio_hz`.
pub fn waveform(tones: &[u8], audio_hz: f64, sample_rate: f64) -> Vec<f32> {
    let n = (SYMBOL_SECONDS * sample_rate).round() as usize;
    if n == 0 || tones.is_empty() {
        return Vec::new();
    }
    let count = tones.len() * n;
    let peak = 2.0 * std::f64::consts::PI / n as f64;
    // Phase steps over the symbols plus a dummy symbol at each end repeating the first and last tone.
    let mut dphi = vec![2.0 * std::f64::consts::PI * audio_hz / sample_rate; count + 2 * n];
    let pulse = gaussian_pulse(n);
    for (i, &tone) in tones.iter().enumerate() {
        if tone == 0 {
            continue;
        }
        let scale = peak * tone as f64;
        for j in 0..3 * n {
            dphi[i * n + j] += scale * pulse[j];
        }
    }
    let first = peak * tones[0] as f64;
    let last = peak * tones[tones.len() - 1] as f64;
    for j in 0..2 * n {
        dphi[j] += first * pulse[j + n];
        dphi[j + count] += last * pulse[j];
    }
    let mut out = vec![0.0f32; count];
    let mut phi = 0.0f64;
    for (k, v) in out.iter_mut().enumerate() {
        *v = phi.sin() as f32;
        phi += dphi[k + n];
        if phi > 2.0 * std::f64::consts::PI {
            phi -= 2.0 * std::f64::consts::PI;
        }
    }
    let ramp = n / 8;
    for i in 0..ramp {
        let e = ((1.0 - (2.0 * std::f64::consts::PI * i as f64 / (2 * ramp) as f64).cos()) / 2.0) as f32;
        out[i] *= e;
        out[count - 1 - i] *= e;
    }
    out
}

/// The GFSK frequency pulse over three symbols: a one-symbol rectangle convolved with a Gaussian of
/// bandwidth-time product BT.
fn gaussian_pulse(n: usize) -> Vec<f64> {
    let k = std::f64::consts::PI * (2.0 / 2f64.ln()).sqrt();
    (0..3 * n)
        .map(|i| {
            let t = i as f64 / n as f64 - 1.5;
            (crate::util::erf(k * BT * (t + 0.5)) - crate::util::erf(k * BT * (t - 0.5))) / 2.0
        })
        .collect()
}
