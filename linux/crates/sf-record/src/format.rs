//! How samples are stored, and in what container.

use serde::{Deserialize, Serialize};

/// A sample in the file and in the pre-roll ring. Little-endian.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SampleFormat {
    Int16,
    Int24,
    Float32,
}

impl SampleFormat {
    pub const ALL: [SampleFormat; 3] = [Self::Int16, Self::Int24, Self::Float32];

    pub fn bytes(self) -> usize {
        match self {
            Self::Int16 => 2,
            Self::Int24 => 3,
            Self::Float32 => 4,
        }
    }

    pub fn bits(self) -> u32 {
        self.bytes() as u32 * 8
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Int16 => "16-BIT",
            Self::Int24 => "24-BIT",
            Self::Float32 => "FLOAT",
        }
    }

    /// Appends `x` (clipped to ±1; integers rounded, no dither: the receiver's noise is far above
    /// an LSB).
    pub fn encode(self, x: &[f32], out: &mut Vec<u8>) {
        out.reserve(x.len() * self.bytes());
        match self {
            Self::Float32 => {
                for v in x {
                    out.extend_from_slice(&v.to_le_bytes());
                }
            }
            Self::Int16 => {
                for v in x {
                    out.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32_767.0).round() as i16).to_le_bytes());
                }
            }
            Self::Int24 => {
                for v in x {
                    let i = (v.clamp(-1.0, 1.0) * 8_388_607.0).round() as i32;
                    out.extend_from_slice(&i.to_le_bytes()[..3]);
                }
            }
        }
    }

    /// The sample at `b` (`self.bytes()` long) as a float in ±1.
    pub fn decode_one(self, b: &[u8]) -> f32 {
        match self {
            Self::Float32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            Self::Int16 => i16::from_le_bytes([b[0], b[1]]) as f32 / 32_767.0,
            Self::Int24 => self.int(b) as f32 / 8_388_607.0,
        }
    }

    /// An integer sample's value (Int16, Int24).
    pub fn int(self, b: &[u8]) -> i32 {
        match self {
            Self::Int16 => i16::from_le_bytes([b[0], b[1]]) as i32,
            Self::Int24 => (i32::from_le_bytes([b[0], b[1], b[2], 0]) << 8) >> 8,
            Self::Float32 => (self.decode_one(b) * 8_388_607.0) as i32,
        }
    }

    /// Multiplies the samples in `b` by `gain`, in place.
    pub fn scale(self, b: &mut [u8], gain: f32) {
        if gain == 1.0 {
            return;
        }
        if gain == 0.0 {
            b.fill(0);
            return;
        }
        let n = self.bytes();
        let mut tmp = Vec::with_capacity(n);
        for s in b.chunks_exact_mut(n) {
            let v = self.decode_one(s) * gain;
            tmp.clear();
            self.encode(&[v], &mut tmp);
            s.copy_from_slice(&tmp);
        }
    }
}

/// The container. All lossless.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileFormat {
    Wav,
    Flac,
    Sigmf,
}

impl FileFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Wav => "wav",
            Self::Flac => "flac",
            Self::Sigmf => "sigmf-data",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Wav => "WAV",
            Self::Flac => "FLAC",
            Self::Sigmf => "SIGMF",
        }
    }

    /// The sample formats it can hold.
    pub fn sample_formats(self) -> &'static [SampleFormat] {
        match self {
            Self::Wav => &SampleFormat::ALL,
            Self::Flac => &[SampleFormat::Int16, SampleFormat::Int24],
            Self::Sigmf => &[SampleFormat::Int16, SampleFormat::Float32],
        }
    }

    /// Sample bytes per file before a new one is started (RIFF sizes are 32-bit).
    pub fn data_limit(self) -> Option<u64> {
        match self {
            Self::Wav => Some(4_000_000_000),
            _ => None,
        }
    }
}

/// What is recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamKind {
    Audio,
    Iq,
}

impl StreamKind {
    pub fn channels(self) -> usize {
        match self {
            Self::Audio => 1,
            Self::Iq => 2,
        }
    }

    pub fn file_formats(self) -> &'static [FileFormat] {
        match self {
            Self::Audio => &[FileFormat::Flac, FileFormat::Wav],
            Self::Iq => &[FileFormat::Wav, FileFormat::Sigmf],
        }
    }

    /// The sample formats for `format`: IQ is 16-bit (the RSP's ADC is 14-bit, so that is lossless)
    /// or float, since almost nothing reads 24-bit IQ.
    pub fn sample_formats(self, format: FileFormat) -> Vec<SampleFormat> {
        format.sample_formats().iter().copied().filter(|f| self == Self::Audio || *f != SampleFormat::Int24).collect()
    }

    /// `want` if `format` can hold it, else the nearest that can.
    pub fn nearest(self, format: FileFormat, want: SampleFormat) -> SampleFormat {
        let allowed = self.sample_formats(format);
        if allowed.contains(&want) {
            return want;
        }
        let rank = |f: SampleFormat| SampleFormat::ALL.iter().position(|x| *x == f).unwrap_or(0) as i32;
        *allowed.iter().min_by_key(|f| (rank(**f) - rank(want)).abs()).unwrap_or(&allowed[0])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_round_trip_and_clip() {
        for f in SampleFormat::ALL {
            let mut b = Vec::new();
            f.encode(&[0.5, -0.25, 1.5, -2.0], &mut b);
            assert_eq!(b.len(), 4 * f.bytes());
            let back: Vec<f32> = b.chunks(f.bytes()).map(|s| f.decode_one(s)).collect();
            let tol = if f == SampleFormat::Int16 { 1e-4 } else { 1e-6 };
            for (a, e) in back.iter().zip([0.5, -0.25, 1.0, -1.0]) {
                assert!((a - e).abs() < tol || f == SampleFormat::Float32 && (*a == 1.5 || *a == -2.0), "{f:?} {a} {e}");
            }
            let mut s = b.clone();
            f.scale(&mut s, 0.5);
            assert!((f.decode_one(&s[..f.bytes()]) - 0.25).abs() < 1e-3);
        }
        assert_eq!(SampleFormat::Int24.int(&[0xff, 0xff, 0xff]), -1);
    }

    #[test]
    fn containers_hold_what_they_can() {
        assert_eq!(StreamKind::Iq.nearest(FileFormat::Sigmf, SampleFormat::Int24), SampleFormat::Int16);
        assert_eq!(StreamKind::Audio.nearest(FileFormat::Flac, SampleFormat::Float32), SampleFormat::Int24);
        assert_eq!(StreamKind::Iq.nearest(FileFormat::Wav, SampleFormat::Int24), SampleFormat::Int16);
    }
}
