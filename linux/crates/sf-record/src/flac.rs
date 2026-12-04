//! FLAC: a small encoder. Fixed predictors (order 0–4) with partitioned Rice residuals, constant
//! and verbatim subframes. Lossless, compressing about as well as `flac -1`. The STREAMINFO block is
//! rewritten at each checkpoint and at the end, so files are seekable and their length is known.

use crate::SampleFormat;
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

/// Samples per channel in each frame.
pub const BLOCK: usize = 4096;

pub struct FlacWriter {
    file: BufWriter<File>,
    rate: u32,
    channels: usize,
    bits: u32,
    format: SampleFormat,
    /// Interleaved samples waiting for a whole block.
    pending: Vec<i32>,
    frame_no: u64,
    /// Samples per channel written in frames.
    total: u64,
    min_frame: u32,
    max_frame: u32,
    data_bytes: u64,
    bits_out: Bits,
    /// Of the samples as little-endian integers of their size, as FLAC's STREAMINFO wants.
    md5: crate::md5::Md5,
}

impl FlacWriter {
    /// Integer formats only (FLAC has no float). `tags` become Vorbis comments ("TITLE", …).
    pub fn create(path: &Path, rate: u32, channels: usize, format: SampleFormat, tags: &[(&str, String)]) -> std::io::Result<Self> {
        if format == SampleFormat::Float32 {
            return Err(std::io::Error::other("FLAC holds integer samples only"));
        }
        let mut w = Self {
            file: BufWriter::with_capacity(1 << 20, File::create(path)?),
            rate,
            channels: channels.clamp(1, 8),
            bits: format.bits(),
            format,
            pending: Vec::with_capacity(BLOCK * channels * 2),
            frame_no: 0,
            total: 0,
            min_frame: 0,
            max_frame: 0,
            data_bytes: 0,
            bits_out: Bits::default(),
            md5: crate::md5::Md5::default(),
        };
        w.file.write_all(b"fLaC")?;
        // STREAMINFO (not the last block), then a Vorbis comment (the last).
        w.file.write_all(&[0x00, 0, 0, 34])?;
        // Written again at each checkpoint and at the end (the MD5 of no samples here).
        let info = w.streaminfo();
        w.file.write_all(&info)?;
        let mut vc = Vec::new();
        let vendor = b"SubFloor";
        vc.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
        vc.extend_from_slice(vendor);
        vc.extend_from_slice(&(tags.len() as u32).to_le_bytes());
        for (k, v) in tags {
            let c = format!("{k}={v}");
            vc.extend_from_slice(&(c.len() as u32).to_le_bytes());
            vc.extend_from_slice(c.as_bytes());
        }
        let len = vc.len() as u32;
        w.file.write_all(&[0x80 | 4, (len >> 16) as u8, (len >> 8) as u8, len as u8])?;
        w.file.write_all(&vc)?;
        Ok(w)
    }

    fn streaminfo(&self) -> [u8; 34] {
        let mut b = [0u8; 34];
        b[0..2].copy_from_slice(&(BLOCK as u16).to_be_bytes());
        b[2..4].copy_from_slice(&(BLOCK as u16).to_be_bytes());
        b[4..7].copy_from_slice(&self.min_frame.to_be_bytes()[1..]);
        b[7..10].copy_from_slice(&self.max_frame.to_be_bytes()[1..]);
        let v: u64 = ((self.rate as u64) << 44)
            | (((self.channels as u64) - 1) << 41)
            | (((self.bits as u64) - 1) << 36)
            | (self.total & ((1 << 36) - 1));
        b[10..18].copy_from_slice(&v.to_be_bytes());
        b[18..34].copy_from_slice(&self.md5.digest());
        b
    }

    fn rewrite_streaminfo(&mut self) -> std::io::Result<()> {
        self.file.flush()?;
        let info = self.streaminfo();
        let f = self.file.get_mut();
        let end = f.stream_position()?;
        f.seek(SeekFrom::Start(8))?;
        f.write_all(&info)?;
        f.seek(SeekFrom::Start(end))?;
        Ok(())
    }

    fn write_frame(&mut self, n: usize) -> std::io::Result<()> {
        let samples: Vec<i32> = self.pending.drain(..n * self.channels).collect();
        let bytes = encode_frame(&mut self.bits_out, &samples, self.channels, n, self.bits, self.rate, self.frame_no);
        let size = bytes.len() as u32;
        self.min_frame = if self.min_frame == 0 { size } else { self.min_frame.min(size) };
        self.max_frame = self.max_frame.max(size);
        self.file.write_all(bytes)?;
        self.frame_no += 1;
        self.total += n as u64;
        Ok(())
    }
}

impl crate::Sink for FlacWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        let sb = self.format.bytes();
        self.pending.extend(bytes.chunks_exact(sb).map(|s| self.format.int(s)));
        // The bytes are the samples as little-endian integers of their size: what the MD5 covers.
        self.md5.update(bytes);
        self.data_bytes += bytes.len() as u64;
        while self.pending.len() >= BLOCK * self.channels {
            self.write_frame(BLOCK)?;
        }
        Ok(())
    }

    fn checkpoint(&mut self) -> std::io::Result<()> {
        self.rewrite_streaminfo()
    }

    fn finish(&mut self) -> std::io::Result<()> {
        let n = self.pending.len() / self.channels;
        if n > 0 {
            self.write_frame(n)?;
        }
        self.rewrite_streaminfo()?;
        self.file.flush()?;
        self.file.get_ref().sync_all()
    }

    fn data_bytes(&self) -> u64 {
        self.data_bytes
    }
}

// MARK: Bits

#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl Bits {
    fn clear(&mut self) {
        self.out.clear();
        self.acc = 0;
        self.n = 0;
    }

    /// The low `bits` (≤ 32) of `v`, most significant first.
    fn put(&mut self, v: u64, bits: u32) {
        if bits == 0 {
            return;
        }
        self.acc = (self.acc << bits) | (v & ((1u64 << bits) - 1));
        self.n += bits;
        while self.n >= 8 {
            self.n -= 8;
            self.out.push((self.acc >> self.n) as u8);
        }
        self.acc &= (1u64 << self.n) - 1;
    }

    fn put_signed(&mut self, v: i64, bits: u32) {
        self.put(v as u64, bits);
    }

    /// `q` zeros, then a one.
    fn unary(&mut self, mut q: u64) {
        while q >= 32 {
            self.put(0, 32);
            q -= 32;
        }
        self.put(1, q as u32 + 1);
    }

    fn align(&mut self) {
        if self.n > 0 {
            self.put(0, 8 - self.n);
        }
    }
}

fn crc8(data: &[u8]) -> u8 {
    let mut crc = 0u8;
    for &b in data {
        crc ^= b;
        for _ in 0..8 {
            crc = if crc & 0x80 != 0 { (crc << 1) ^ 0x07 } else { crc << 1 };
        }
    }
    crc
}

fn crc16(data: &[u8]) -> u16 {
    let mut crc = 0u16;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x8005 } else { crc << 1 };
        }
    }
    crc
}

/// FLAC's UTF-8-style coding of a frame number.
fn utf8(v: u64, out: &mut Bits) {
    if v < 0x80 {
        out.put(v, 8);
        return;
    }
    let len = match v {
        0..=0x7FF => 2,
        0x800..=0xFFFF => 3,
        0x1_0000..=0x1F_FFFF => 4,
        0x20_0000..=0x3FF_FFFF => 5,
        0x400_0000..=0x7FFF_FFFF => 6,
        _ => 7,
    };
    let lead_bits = 7 - len;
    let first = (0xFFu64 << (8 - len)) & 0xFF | (v >> (6 * (len - 1))) & ((1 << lead_bits) - 1);
    out.put(first, 8);
    for i in (0..len - 1).rev() {
        out.put(0x80 | ((v >> (6 * i)) & 0x3F), 8);
    }
}

fn encode_frame<'a>(b: &'a mut Bits, samples: &[i32], channels: usize, n: usize, bits: u32, rate: u32, frame_no: u64) -> &'a [u8] {
    b.clear();
    b.put(0x3FFE, 14);
    b.put(0, 1);
    b.put(0, 1); // fixed block size
    let size_code = if n == BLOCK { 12 } else { 7 };
    b.put(size_code, 4);
    let rate_code = match rate {
        88_200 => 1,
        176_400 => 2,
        192_000 => 3,
        8_000 => 4,
        16_000 => 5,
        22_050 => 6,
        24_000 => 7,
        32_000 => 8,
        44_100 => 9,
        48_000 => 10,
        96_000 => 11,
        _ => 0,
    };
    b.put(rate_code, 4);
    b.put(channels as u64 - 1, 4);
    let bits_code = match bits {
        8 => 1,
        12 => 2,
        16 => 4,
        20 => 5,
        24 => 6,
        _ => 7,
    };
    b.put(bits_code, 3);
    b.put(0, 1);
    utf8(frame_no, b);
    if size_code == 7 {
        b.put(n as u64 - 1, 16);
    }
    let crc = crc8(&b.out);
    b.put(crc as u64, 8);
    let mut x = vec![0i64; n];
    for ch in 0..channels {
        for (i, v) in x.iter_mut().enumerate() {
            *v = samples[i * channels + ch] as i64;
        }
        subframe(b, &x, bits);
    }
    b.align();
    let crc = crc16(&b.out);
    b.put(crc as u64, 16);
    &b.out
}

fn zigzag(r: i64) -> u64 {
    ((r << 1) ^ (r >> 63)) as u64
}

/// The residuals of a fixed predictor of `order` (from sample `order` on).
fn residuals(x: &[i64], order: usize, out: &mut Vec<i64>) {
    out.clear();
    for i in order..x.len() {
        let p = match order {
            0 => 0,
            1 => x[i - 1],
            2 => 2 * x[i - 1] - x[i - 2],
            3 => 3 * x[i - 1] - 3 * x[i - 2] + x[i - 3],
            _ => 4 * x[i - 1] - 6 * x[i - 2] + 4 * x[i - 3] - x[i - 4],
        };
        out.push(x[i] - p);
    }
}

/// The best Rice parameter for values summing to `sum` over `count`, and its cost in bits.
fn rice_param(sum: u64, count: u64, max_k: u32) -> (u32, u64) {
    let mut best = (0, u64::MAX);
    if count == 0 {
        return (0, 0);
    }
    let mean = sum / count;
    let guess = 64 - mean.leading_zeros();
    for k in guess.saturating_sub(2)..=(guess + 1).min(max_k) {
        let cost = count * (k as u64 + 1) + (sum >> k);
        if cost < best.1 {
            best = (k, cost);
        }
    }
    best
}

/// The partitioning of a residual: (partition order, Rice parameters, bits, uses 5-bit parameters).
type Plan = (u32, Vec<u32>, u64, bool);

fn plan_partitions(u: &[u64], n: usize, order: usize) -> Plan {
    let mut best: Option<Plan> = None;
    for p in 0..=8u32 {
        if !n.is_multiple_of(1 << p) || (n >> p) <= order {
            break;
        }
        let parts = 1usize << p;
        let len = n >> p;
        let mut ks = Vec::with_capacity(parts);
        let mut cost = 0u64;
        let mut start = 0;
        for j in 0..parts {
            let count = if j == 0 { len - order } else { len };
            let sum: u64 = u[start..start + count].iter().sum();
            let (k, c) = rice_param(sum, count as u64, 30);
            ks.push(k);
            cost += c;
            start += count;
        }
        let wide = ks.iter().any(|&k| k > 14);
        cost += parts as u64 * if wide { 5 } else { 4 };
        if best.as_ref().is_none_or(|b| cost < b.2) {
            best = Some((p, ks, cost, wide));
        }
    }
    best.unwrap_or((0, vec![0], u64::MAX, false))
}

fn subframe(b: &mut Bits, x: &[i64], bits: u32) {
    let n = x.len();
    if x.iter().all(|&v| v == x[0]) {
        b.put(0, 8); // CONSTANT
        b.put_signed(x[0], bits);
        return;
    }
    let mut r = Vec::with_capacity(n);
    let mut best: Option<(usize, Vec<u64>, Plan)> = None;
    for order in 0..=4.min(n - 1) {
        residuals(x, order, &mut r);
        let u: Vec<u64> = r.iter().map(|&v| zigzag(v)).collect();
        let plan = plan_partitions(&u, n, order);
        let cost = plan.2 + order as u64 * bits as u64;
        if best.as_ref().is_none_or(|bst| cost < bst.2.2 + bst.0 as u64 * bits as u64) {
            best = Some((order, u, plan));
        }
    }
    let Some((order, u, (p, ks, cost, wide))) = best else { return };
    if cost + order as u64 * bits as u64 >= n as u64 * bits as u64 {
        b.put(0b0000_0010, 8); // VERBATIM
        for &v in x {
            b.put_signed(v, bits);
        }
        return;
    }
    b.put(0, 1);
    b.put(0b001000 | order as u64, 6); // FIXED
    b.put(0, 1);
    for &v in &x[..order] {
        b.put_signed(v, bits);
    }
    b.put(if wide { 1 } else { 0 }, 2);
    b.put(p as u64, 4);
    let len = n >> p;
    let mut i = 0;
    for (j, &k) in ks.iter().enumerate() {
        b.put(k as u64, if wide { 5 } else { 4 });
        let count = if j == 0 { len - order } else { len };
        for &v in &u[i..i + count] {
            b.unary(v >> k);
            b.put(v & ((1u64 << k) - 1), k);
        }
        i += count;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Sink;

    fn signal(n: usize, channels: usize, amp: f64, seed: u64) -> Vec<f32> {
        let mut s = seed;
        (0..n * channels)
            .map(|i| {
                s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let noise = ((s >> 33) as f64 / (1u64 << 31) as f64 - 0.5) * 0.02;
                let t = (i / channels) as f64;
                // A tone, noise, and a silent stretch (constant subframes).
                if (6000..8000).contains(&(i / channels)) { 0.0 } else { (amp * (t * 0.031 + (i % channels) as f64).sin() + noise) as f32 }
            })
            .collect()
    }

    fn write(path: &Path, x: &[f32], channels: usize, format: SampleFormat) -> u64 {
        let mut w = FlacWriter::create(path, 48_000, channels, format, &[("TITLE", "test".into())]).unwrap();
        let mut bytes = Vec::new();
        format.encode(x, &mut bytes);
        // In uneven pieces, with a checkpoint in the middle.
        let fb = format.bytes() * channels;
        let mid = (bytes.len() / 3) / fb * fb;
        w.write(&bytes[..mid]).unwrap();
        w.checkpoint().unwrap();
        w.write(&bytes[mid..]).unwrap();
        w.finish().unwrap();
        std::fs::metadata(path).unwrap().len()
    }

    #[test]
    fn decodes_to_the_same_samples() {
        let dir = std::env::temp_dir().join(format!("sf-flac-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (channels, format, n) in [
            (1, SampleFormat::Int16, 10_000),
            (1, SampleFormat::Int24, 4096 * 3),
            (2, SampleFormat::Int16, 5_000),
            (1, SampleFormat::Int24, 7),
        ] {
            let x = signal(n, channels, 0.6, 7);
            let path = dir.join(format!("t{channels}{n}.flac"));
            let size = write(&path, &x, channels, format);
            let mut reader = claxon::FlacReader::open(&path).unwrap();
            let info = reader.streaminfo();
            assert_eq!(info.samples, Some(n as u64));
            assert_eq!(info.channels as usize, channels);
            assert_eq!(info.bits_per_sample, format.bits());
            assert_eq!(reader.get_tag("TITLE").next(), Some("test"));
            let got: Vec<i32> = reader.samples().map(|s| s.unwrap()).collect();
            let mut bytes = Vec::new();
            format.encode(&x, &mut bytes);
            let want: Vec<i32> = bytes.chunks(format.bytes()).map(|b| format.int(b)).collect();
            assert_eq!(got, want, "{channels} ch {format:?} {n}");
            if n > 4096 {
                assert!(size < bytes.len() as u64 * 8 / 10, "compresses: {size} vs {}", bytes.len());
            }
            // The reference decoder agrees, where it is installed.
            if let Ok(out) = std::process::Command::new("flac").args(["-t", "-s"]).arg(&path).output() {
                let err = String::from_utf8_lossy(&out.stderr);
                assert!(out.status.success() && !err.contains("MD5"), "flac -t: {err}");
            }
        }
    }

    #[test]
    fn frame_numbers_code_like_utf8() {
        let mut b = Bits::default();
        utf8(0x7F, &mut b);
        utf8(0x80, &mut b);
        utf8(0x10000, &mut b);
        assert_eq!(b.out, [0x7F, 0xC2, 0x80, 0xF0, 0x90, 0x80, 0x80]);
    }
}
