//! Fano sequential decoder for the WSPR K = 32, rate-1/2 convolutional code, from the textbook
//! algorithm (Fano 1963; Lin and Costello). Branch metrics are the Fano metric from a Gaussian model
//! of the soft symbols, scaled to integers; the threshold step is Δ = 60.

use super::codec::{ENCODED_BITS, MESSAGE_BITS, POLY1, POLY2, SYMBOL_COUNT, parity};

pub const THRESHOLD_STEP: i32 = 60;
pub const NOMINAL_EB_N0_DB: f64 = 3.0;
pub const METRIC_SCALE: f64 = 10.0;
const SOFT_RANGE: f32 = 3.5;
const LEVELS: usize = 256;

/// A successful decode.
#[derive(Clone, Debug, PartialEq)]
pub struct Decoded {
    pub bytes: [u8; 7],
    pub metric: i32,
    pub cycles: usize,
}

/// Decodes 162 soft code-bit metrics in code order (deinterleaved): positive a 1, negative a 0.
pub fn decode(soft: &[f32; SYMBOL_COUNT], max_cycles: usize, table: &[i32]) -> Option<Decoded> {
    let q = quantise(soft)?;
    let n = ENCODED_BITS;
    let mut register = vec![0u32; n + 1];
    let mut path = vec![0i32; n + 1];
    let mut best_gain = vec![0i32; n];
    let mut worst_gain = vec![0i32; n];
    let mut best_bit = vec![0u32; n];
    let mut tried = vec![0u8; n];
    let mut bits = vec![0u32; n];
    let gain = |reg: u32, d: usize| -> i32 {
        let a = parity(reg & POLY1) as usize;
        let b = parity(reg & POLY2) as usize;
        table[a * LEVELS + q[2 * d] as usize] + table[b * LEVELS + q[2 * d + 1] as usize]
    };
    let expand = |d: usize, register: &[u32], best_gain: &mut [i32], worst_gain: &mut [i32], best_bit: &mut [u32], tried: &mut [u8]| {
        let zero = register[d] << 1;
        let g0 = gain(zero, d);
        tried[d] = 0;
        if d >= MESSAGE_BITS {
            best_gain[d] = g0;
            best_bit[d] = 0;
            return;
        }
        let g1 = gain(zero | 1, d);
        if g1 > g0 {
            best_gain[d] = g1;
            worst_gain[d] = g0;
            best_bit[d] = 1;
        } else {
            best_gain[d] = g0;
            worst_gain[d] = g1;
            best_bit[d] = 0;
        }
    };
    let mut d = 0;
    let mut threshold = 0i32;
    expand(0, &register, &mut best_gain, &mut worst_gain, &mut best_bit, &mut tried);
    let limit = max_cycles.saturating_mul(n);
    let mut cycles = 0;
    while cycles < limit {
        cycles += 1;
        let second = tried[d] == 1;
        let forward = path[d] + if second { worst_gain[d] } else { best_gain[d] };
        if forward >= threshold {
            let bit = if second { 1 - best_bit[d] } else { best_bit[d] };
            bits[d] = bit;
            register[d + 1] = register[d] << 1 | bit;
            path[d + 1] = forward;
            let first_visit = path[d] < threshold + THRESHOLD_STEP;
            d += 1;
            if d == n {
                let mut bytes = [0u8; 7];
                for (i, b) in bits.iter().take(MESSAGE_BITS).enumerate() {
                    if *b != 0 {
                        bytes[i / 8] |= 0x80 >> (i % 8);
                    }
                }
                return Some(Decoded { bytes, metric: forward, cycles });
            }
            if first_visit {
                while forward >= threshold + THRESHOLD_STEP {
                    threshold += THRESHOLD_STEP;
                }
            }
            expand(d, &register, &mut best_gain, &mut worst_gain, &mut best_bit, &mut tried);
            continue;
        }
        // Look back.
        loop {
            if d == 0 || path[d - 1] < threshold {
                threshold -= THRESHOLD_STEP;
                tried[d] = 0;
                break;
            }
            d -= 1;
            if tried[d] == 0 && d < MESSAGE_BITS {
                tried[d] = 1;
                break;
            }
        }
    }
    None
}

/// Normalises to unit RMS and maps ±3.5 onto 0…255. None for non-finite or all-zero input.
fn quantise(soft: &[f32; SYMBOL_COUNT]) -> Option<[u8; SYMBOL_COUNT]> {
    let mut sum = 0.0f64;
    for s in soft {
        if !s.is_finite() {
            return None;
        }
        sum += (*s as f64).powi(2);
    }
    let rms = (sum / SYMBOL_COUNT as f64).sqrt();
    if !(rms > 0.0 && rms.is_finite()) {
        return None;
    }
    let k = ((LEVELS - 1) as f64 / (2.0 * SOFT_RANGE as f64 * rms)) as f32;
    let mid = (LEVELS - 1) as f32 / 2.0;
    Some(soft.map(|s| (s * k + mid).round().clamp(0.0, (LEVELS - 1) as f32) as u8))
}

/// The Fano metric table for BPSK in Gaussian noise at `eb_n0_db` (rate 1/2): code bit 0 in
/// `[0..256]`, code bit 1 in `[256..512]`, per quantisation level from strong 0 to strong 1.
pub fn metric_table(eb_n0_db: f64, scale: f64) -> Vec<i32> {
    let rate = 0.5;
    let es_n0 = rate * 10f64.powf(eb_n0_db / 10.0);
    let sigma2 = 1.0 / (1.0 + 2.0 * es_n0);
    let a = (1.0 - sigma2).sqrt();
    let ln2 = 2f64.ln();
    let bit_metric = |x: f64| if x > 0.0 { 1.0 - (-x).exp().ln_1p() / ln2 } else { 1.0 - (x.exp().ln_1p() - x) / ln2 };
    let mut table = vec![0i32; 2 * LEVELS];
    for level in 0..LEVELS {
        let r = (level as f64 / (LEVELS - 1) as f64 * 2.0 - 1.0) * SOFT_RANGE as f64;
        let llr = 2.0 * a * r / sigma2;
        table[level] = ((bit_metric(-llr) - rate) * scale).round() as i32;
        table[LEVELS + level] = ((bit_metric(llr) - rate) * scale).round() as i32;
    }
    table
}

#[cfg(test)]
mod tests {
    use super::super::codec::*;
    use super::*;

    #[test]
    fn decodes_with_errors_and_fails_on_noise() {
        let bytes = pack("K1ABC", "FN42", 37).unwrap();
        let code = convolve(&bytes);
        let table = metric_table(NOMINAL_EB_N0_DB, METRIC_SCALE);
        let mut rng = crate::signals::SplitMix64::new(5);
        // Soft symbols with noise and 10 hard errors.
        let mut soft = [0f32; SYMBOL_COUNT];
        for (i, s) in soft.iter_mut().enumerate() {
            let sign = if code[i] == 1 { 1.0 } else { -1.0 };
            let noise = (rng.uniform() as f32 - 0.5) * 1.2;
            *s = sign + noise;
        }
        for i in (0..SYMBOL_COUNT).step_by(16) {
            soft[i] = -soft[i];
        }
        assert_eq!(decode(&soft, 10_000, &table).map(|d| d.bytes), Some(bytes));
        let noise: [f32; SYMBOL_COUNT] = std::array::from_fn(|_| rng.uniform() as f32 - 0.5);
        assert!(decode(&noise, 10_000, &table).and_then(|d| unpack(&d.bytes)).is_none());
    }
}
