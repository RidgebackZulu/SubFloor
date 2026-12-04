//! WSPR Type 1 message coding: source packing, the K = 32 rate-1/2 convolutional code, the
//! bit-reversal interleaver and the sync vector. Checked against four published 162-symbol vectors.

pub const MESSAGE_BITS: usize = 50;
pub const CONSTRAINT_LENGTH: usize = 32;
pub const ENCODED_BITS: usize = MESSAGE_BITS + CONSTRAINT_LENGTH - 1;
pub const SYMBOL_COUNT: usize = 2 * ENCODED_BITS;
pub const POLY1: u32 = 0xF2D0_5351;
pub const POLY2: u32 = 0xE461_3C47;
const CALLSIGN_CODES: u32 = 262_177_560;
const LOCATOR_CODES: u32 = 32_400;

pub const SYNC: [u8; SYMBOL_COUNT] = [
    1, 1, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 1, 1, 0, 0, 0, 1, 0, 0, 1, 0, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 1, 0, 1, 0, 0, 0, 0, 0,
    0, 1, 0, 1, 1, 0, 0, 1, 1, 0, 1, 0, 0, 0, 1, 1, 0, 1, 0, 0, 0, 0, 1, 1, 0, 1, 0, 1, 0, 1, 0, 1, 0, 0, 1, 0, 0, 1, 0, 1, 1, 0, 0, 0, 1,
    1, 0, 1, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0, 1, 1, 1, 0, 1, 1, 0, 0, 1, 1, 0, 1, 0, 0, 0, 1, 1, 1, 0, 0, 0, 0, 0, 1, 0,
    1, 0, 0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 1, 1, 0, 1, 0, 1, 1, 0, 0, 0, 1, 1, 0, 0, 0,
];

pub fn is_valid_power(dbm: i32) -> bool {
    (0..=60).contains(&dbm) && [0, 3, 7].contains(&(dbm % 10))
}

/// Packs a Type 1 message into 50 bits, most significant first, as 7 bytes (last 6 bits zero).
pub fn pack(call: &str, grid: &str, power_dbm: i32) -> Option<[u8; 7]> {
    let n = callsign_code(call)?;
    let locator = locator_code(grid)?;
    if !is_valid_power(power_dbm) {
        return None;
    }
    let m = locator as u64 * 128 + power_dbm as u64 + 64;
    let value = ((n as u64) << 22 | m) << 6;
    let mut out = [0u8; 7];
    for (i, b) in out.iter_mut().enumerate() {
        *b = (value >> (48 - 8 * i)) as u8;
    }
    Some(out)
}

/// Inverse of `pack`: None unless the bytes hold a plausible Type 1 message.
pub fn unpack(bytes: &[u8; 7]) -> Option<(String, String, i32)> {
    if bytes[6] & 0x3F != 0 {
        return None;
    }
    let value = bytes.iter().fold(0u64, |v, b| v << 8 | *b as u64) >> 6;
    let n = (value >> 22) as u32;
    let m = (value & 0x3F_FFFF) as u32;
    let call = callsign_from_code(n)?;
    let locator = m >> 7;
    let power = (m & 127) as i32 - 64;
    if locator >= LOCATOR_CODES || !is_valid_power(power) {
        return None;
    }
    let q = 179 - locator / 180;
    let r = locator % 180;
    let letters = b"ABCDEFGHIJKLMNOPQR";
    let grid = format!("{}{}{}{}", letters[(q / 10) as usize] as char, letters[(r / 10) as usize] as char, q % 10, r % 10);
    Some((call, grid, power))
}

/// The six-character aligned callsign, or None if it is not a standard callsign.
fn aligned(call: &str) -> Option<[u8; 6]> {
    let mut c: Vec<u8> = call.to_uppercase().into_bytes();
    if !(1..=6).contains(&c.len()) || !c.iter().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    if c.len() >= 2 && !(c.len() >= 3 && c[2].is_ascii_digit()) && c[1].is_ascii_digit() {
        c.insert(0, b' ');
    }
    if c.len() > 6 {
        return None;
    }
    c.resize(6, b' ');
    let a: [u8; 6] = c.try_into().ok()?;
    plausible(&a).then_some(a)
}

fn plausible(c: &[u8; 6]) -> bool {
    let letter = |b: u8| b.is_ascii_uppercase();
    let digit = |b: u8| b.is_ascii_digit();
    let alnum = |b: u8| letter(b) || digit(b);
    if !digit(c[2]) || !letter(c[3]) {
        return false;
    }
    let prefix = if c[0] == b' ' { letter(c[1]) } else { alnum(c[0]) && alnum(c[1]) && (letter(c[0]) || letter(c[1])) };
    let rest: Vec<u8> = c[3..].iter().copied().skip_while(|b| letter(*b)).collect();
    prefix && rest.iter().all(|b| *b == b' ')
}

fn char_code(b: u8) -> u32 {
    match b {
        b'0'..=b'9' => (b - b'0') as u32,
        b'A'..=b'Z' => (b - b'A') as u32 + 10,
        _ => 36,
    }
}

fn callsign_code(call: &str) -> Option<u32> {
    let c = aligned(call)?;
    let mut n = char_code(c[0]);
    n = n * 36 + char_code(c[1]);
    n = n * 10 + char_code(c[2]);
    for &b in &c[3..] {
        n = n * 27 + char_code(b) - 10;
    }
    Some(n)
}

fn callsign_from_code(code: u32) -> Option<String> {
    if code >= CALLSIGN_CODES {
        return None;
    }
    let alphabet = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ ";
    let mut n = code;
    let mut c = [b' '; 6];
    for i in (3..=5).rev() {
        c[i] = alphabet[(n % 27 + 10) as usize];
        n /= 27;
    }
    c[2] = alphabet[(n % 10) as usize];
    n /= 10;
    c[1] = alphabet[(n % 36) as usize];
    n /= 36;
    c[0] = *alphabet.get(n as usize)?;
    plausible(&c).then(|| String::from_utf8_lossy(&c).trim().to_string())
}

fn locator_code(grid: &str) -> Option<u32> {
    let g = grid.to_uppercase().into_bytes();
    if g.len() != 4 || !(b'A'..=b'R').contains(&g[0]) || !(b'A'..=b'R').contains(&g[1]) || !g[2].is_ascii_digit() || !g[3].is_ascii_digit()
    {
        return None;
    }
    let (l1, l2, d3, d4) = ((g[0] - b'A') as u32, (g[1] - b'A') as u32, (g[2] - b'0') as u32, (g[3] - b'0') as u32);
    Some((179 - 10 * l1 - d3) * 180 + 10 * l2 + d4)
}

pub fn parity(x: u32) -> u8 {
    (x.count_ones() & 1) as u8
}

/// The 162 code bits of the 50 message bits plus 31 zero tail bits: the POLY1 parity, then POLY2's.
pub fn convolve(bytes: &[u8; 7]) -> [u8; SYMBOL_COUNT] {
    let mut out = [0u8; SYMBOL_COUNT];
    let mut register = 0u32;
    for i in 0..ENCODED_BITS {
        let bit = if i < MESSAGE_BITS { (bytes[i / 8] >> (7 - i % 8)) as u32 & 1 } else { 0 };
        register = register << 1 | bit;
        out[2 * i] = parity(register & POLY1);
        out[2 * i + 1] = parity(register & POLY2);
    }
    out
}

/// Destination of each source bit: 8-bit addresses counted up, each whose bit reversal is below 162
/// taking the next source bit at that reversed position.
pub fn interleave_map() -> [usize; SYMBOL_COUNT] {
    let mut map = [0usize; SYMBOL_COUNT];
    let mut i = 0;
    for address in 0u32..256 {
        let r = (address as u8).reverse_bits() as usize;
        if r < SYMBOL_COUNT {
            map[i] = r;
            i += 1;
        }
    }
    map
}

pub fn interleave<T: Copy + Default>(bits: &[T; SYMBOL_COUNT]) -> [T; SYMBOL_COUNT] {
    let mut out = [T::default(); SYMBOL_COUNT];
    for (s, d) in interleave_map().iter().enumerate() {
        out[*d] = bits[s];
    }
    out
}

pub fn deinterleave<T: Copy + Default>(bits: &[T; SYMBOL_COUNT]) -> [T; SYMBOL_COUNT] {
    let map = interleave_map();
    let mut out = [T::default(); SYMBOL_COUNT];
    for (s, d) in map.iter().enumerate() {
        out[s] = bits[*d];
    }
    out
}

/// The 162 channel symbols (0…3): sync + 2 × the interleaved code.
pub fn channel_symbols(call: &str, grid: &str, power_dbm: i32) -> Option<[u8; SYMBOL_COUNT]> {
    let data = interleave(&convolve(&pack(call, grid, power_dbm)?));
    let mut out = [0u8; SYMBOL_COUNT];
    for i in 0..SYMBOL_COUNT {
        out[i] = SYNC[i] + 2 * data[i];
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const K1ABC: [u8; 162] = [
        3, 3, 0, 0, 2, 0, 0, 0, 1, 0, 2, 0, 1, 3, 1, 2, 2, 2, 1, 0, 0, 3, 2, 3, 1, 3, 3, 2, 2, 0, 2, 0, 0, 0, 3, 2, 0, 1, 2, 3, 2, 2, 0, 0,
        2, 2, 3, 2, 1, 1, 0, 2, 3, 3, 2, 1, 0, 2, 2, 1, 3, 2, 1, 2, 2, 2, 0, 3, 3, 0, 3, 0, 3, 0, 1, 2, 1, 0, 2, 1, 2, 0, 3, 2, 1, 3, 2, 0,
        0, 3, 3, 2, 3, 0, 3, 2, 2, 0, 3, 0, 2, 0, 2, 0, 1, 0, 2, 3, 0, 2, 1, 1, 1, 2, 3, 3, 0, 2, 3, 1, 2, 1, 2, 2, 2, 1, 3, 3, 2, 0, 0, 0,
        0, 1, 0, 3, 2, 0, 1, 3, 2, 2, 2, 2, 2, 0, 2, 3, 3, 2, 3, 2, 3, 3, 2, 0, 0, 3, 1, 2, 2, 2,
    ];
    const LZ0DLS: [u8; 162] = [
        3, 3, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 3, 1, 1, 0, 2, 0, 3, 2, 0, 1, 0, 3, 3, 3, 1, 2, 2, 2, 0, 2, 2, 0, 3, 2, 2, 3, 2, 1, 2, 2, 2, 2,
        2, 0, 1, 0, 3, 3, 0, 0, 3, 1, 0, 3, 0, 2, 2, 3, 3, 2, 3, 0, 0, 0, 0, 1, 3, 2, 1, 2, 1, 2, 3, 2, 1, 2, 0, 1, 2, 0, 1, 2, 1, 3, 0, 0,
        0, 1, 3, 2, 3, 2, 3, 2, 2, 0, 3, 0, 0, 0, 0, 0, 3, 0, 2, 1, 0, 0, 1, 3, 3, 2, 1, 1, 0, 0, 1, 3, 2, 3, 2, 2, 2, 1, 1, 1, 2, 0, 0, 2,
        2, 3, 0, 3, 2, 0, 3, 1, 0, 2, 0, 2, 2, 0, 0, 1, 1, 0, 3, 0, 1, 3, 2, 0, 0, 3, 3, 2, 0, 0,
    ];
    const W8ZLW: [u8; 162] = [
        3, 1, 2, 2, 0, 0, 0, 0, 1, 0, 0, 0, 3, 3, 3, 2, 2, 2, 1, 0, 0, 1, 0, 3, 3, 3, 1, 0, 2, 2, 2, 0, 0, 0, 3, 2, 2, 1, 2, 3, 2, 2, 2, 0,
        0, 0, 3, 2, 3, 3, 2, 2, 3, 1, 0, 1, 2, 0, 2, 3, 1, 0, 1, 2, 2, 0, 2, 1, 3, 2, 1, 0, 1, 0, 1, 2, 1, 0, 0, 1, 0, 2, 3, 2, 1, 1, 2, 0,
        0, 3, 3, 2, 1, 2, 3, 0, 2, 0, 3, 2, 2, 2, 2, 0, 1, 2, 2, 3, 0, 2, 3, 1, 3, 0, 3, 1, 2, 0, 1, 3, 0, 1, 0, 0, 0, 1, 3, 3, 2, 0, 0, 0,
        0, 1, 0, 1, 0, 0, 3, 3, 2, 2, 0, 0, 2, 2, 2, 1, 1, 2, 3, 0, 1, 1, 2, 0, 2, 3, 3, 0, 2, 0,
    ];
    const AJ4VD: [u8; 162] = [
        1, 3, 2, 0, 2, 2, 2, 2, 3, 0, 2, 0, 3, 1, 3, 2, 0, 0, 1, 2, 2, 3, 0, 1, 1, 3, 3, 0, 0, 0, 2, 0, 2, 0, 1, 0, 0, 3, 0, 3, 0, 2, 0, 0,
        0, 2, 1, 2, 1, 3, 2, 2, 3, 3, 2, 1, 2, 0, 2, 3, 1, 0, 1, 2, 2, 0, 2, 1, 1, 0, 1, 0, 1, 0, 1, 0, 1, 2, 2, 1, 0, 2, 1, 2, 1, 3, 0, 0,
        0, 3, 1, 2, 3, 0, 1, 0, 2, 2, 1, 0, 2, 0, 2, 2, 1, 2, 0, 3, 2, 2, 3, 1, 1, 2, 3, 3, 2, 0, 1, 3, 2, 1, 0, 2, 2, 3, 1, 3, 0, 0, 2, 0,
        2, 1, 0, 3, 2, 0, 1, 3, 0, 2, 2, 0, 2, 0, 2, 3, 1, 2, 3, 0, 1, 3, 0, 2, 2, 3, 3, 0, 0, 0,
    ];

    #[test]
    fn published_vectors() {
        assert_eq!(pack("K1ABC", "FN42", 37), Some([0xF7, 0x0C, 0x23, 0x8B, 0x0D, 0x19, 0x40]));
        for (call, grid, p, want) in
            [("K1ABC", "FN42", 37, K1ABC), ("LZ0DLS", "KN12", 10, LZ0DLS), ("W8ZLW", "AA00", 3, W8ZLW), ("AJ4VD", "EL89", 3, AJ4VD)]
        {
            assert_eq!(channel_symbols(call, grid, p).unwrap(), want, "{call}");
            let bytes = pack(call, grid, p).unwrap();
            assert_eq!(unpack(&bytes), Some((call.to_string(), grid.to_string(), p)));
        }
    }

    #[test]
    fn rejects_what_type_1_cannot_hold() {
        assert!(pack("K1ABC/P", "FN42", 37).is_none());
        assert!(pack("K1ABC", "FN42AB", 37).is_none());
        assert!(pack("K1ABC", "FN42", 38).is_none());
        assert!(pack("K1ABC", "SZ42", 37).is_none());
        let x = interleave(&convolve(&pack("K1ABC", "FN42", 37).unwrap()));
        assert_eq!(deinterleave(&x), convolve(&pack("K1ABC", "FN42", 37).unwrap()));
    }
}
