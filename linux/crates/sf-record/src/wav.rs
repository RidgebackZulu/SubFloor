//! WAV files: PCM (16- and 24-bit) or IEEE float. IQ files carry an `auxi` chunk (HDSDR's and
//! SDR#'s layout) with the centre frequency and the start and stop times, which SDR software reads.

use crate::SampleFormat;
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

/// The auxi chunk's size (HDSDR: two SYSTEMTIMEs, nine DWORDs, a 96-byte next-file name).
const AUXI_LEN: u32 = 164;

/// What an IQ file's auxi chunk records.
#[derive(Clone, Copy, Debug)]
pub struct Auxi {
    pub center_hz: f64,
    pub start_unix: f64,
}

pub struct WavWriter {
    file: BufWriter<File>,
    rate: u32,
    channels: u16,
    format: SampleFormat,
    data_bytes: u64,
    auxi: Option<Auxi>,
    /// Where the data chunk's size goes, and the fact chunk's frame count (float only).
    data_size_at: u64,
    fact_at: Option<u64>,
    auxi_at: Option<u64>,
}

impl WavWriter {
    pub fn create(path: &Path, rate: u32, channels: u16, format: SampleFormat, auxi: Option<Auxi>) -> std::io::Result<Self> {
        let mut w = Self {
            file: BufWriter::with_capacity(1 << 20, File::create(path)?),
            rate,
            channels,
            format,
            data_bytes: 0,
            auxi,
            data_size_at: 0,
            fact_at: None,
            auxi_at: None,
        };
        w.header()?;
        Ok(w)
    }

    fn header(&mut self) -> std::io::Result<()> {
        let bps = self.format.bits() as u16;
        let block = self.channels * bps / 8;
        let tag: u16 = if self.format == SampleFormat::Float32 { 3 } else { 1 };
        let f = &mut self.file;
        f.write_all(b"RIFF\0\0\0\0WAVEfmt ")?;
        f.write_all(&16u32.to_le_bytes())?;
        f.write_all(&tag.to_le_bytes())?;
        f.write_all(&self.channels.to_le_bytes())?;
        f.write_all(&self.rate.to_le_bytes())?;
        f.write_all(&(self.rate * block as u32).to_le_bytes())?;
        f.write_all(&block.to_le_bytes())?;
        f.write_all(&bps.to_le_bytes())?;
        let mut at = 36u64;
        if self.format == SampleFormat::Float32 {
            f.write_all(b"fact")?;
            f.write_all(&4u32.to_le_bytes())?;
            self.fact_at = Some(at + 8);
            f.write_all(&0u32.to_le_bytes())?;
            at += 12;
        }
        if self.auxi.is_some() {
            f.write_all(b"auxi")?;
            f.write_all(&AUXI_LEN.to_le_bytes())?;
            self.auxi_at = Some(at + 8);
            f.write_all(&[0u8; AUXI_LEN as usize])?;
            at += 8 + AUXI_LEN as u64;
        }
        f.write_all(b"data\0\0\0\0")?;
        self.data_size_at = at + 4;
        self.checkpoint_header()
    }

    fn auxi_bytes(&self, a: &Auxi) -> Vec<u8> {
        let mut b = Vec::with_capacity(AUXI_LEN as usize);
        let systemtime = |b: &mut Vec<u8>, unix: f64| {
            let t = crate::time::utc(unix);
            for v in [t.year as u32, t.month, t.weekday, t.day, t.hour, t.minute, t.second, t.millis] {
                b.extend_from_slice(&(v as u16).to_le_bytes());
            }
        };
        let frames = self.data_bytes / (self.channels as u64 * self.format.bytes() as u64);
        systemtime(&mut b, a.start_unix);
        systemtime(&mut b, a.start_unix + frames as f64 / self.rate as f64);
        b.extend_from_slice(&(a.center_hz.round().clamp(0.0, u32::MAX as f64) as u32).to_le_bytes());
        b.extend_from_slice(&self.rate.to_le_bytes()); // ADFrequency
        b.resize(AUXI_LEN as usize, 0);
        b
    }

    /// Rewrites the sizes (and the auxi stop time) for the data written so far.
    fn checkpoint_header(&mut self) -> std::io::Result<()> {
        self.file.flush()?;
        let riff = (self.data_size_at + 4 - 8 + self.data_bytes).min(u32::MAX as u64) as u32;
        let data = self.data_bytes.min(u32::MAX as u64) as u32;
        let frames = (self.data_bytes / (self.channels as u64 * self.format.bytes() as u64)) as u32;
        let auxi = self.auxi.map(|a| self.auxi_bytes(&a));
        let f = self.file.get_mut();
        let end = f.stream_position()?;
        f.seek(SeekFrom::Start(4))?;
        f.write_all(&riff.to_le_bytes())?;
        f.seek(SeekFrom::Start(self.data_size_at))?;
        f.write_all(&data.to_le_bytes())?;
        if let Some(at) = self.fact_at {
            f.seek(SeekFrom::Start(at))?;
            f.write_all(&frames.to_le_bytes())?;
        }
        if let (Some(at), Some(b)) = (self.auxi_at, auxi) {
            f.seek(SeekFrom::Start(at))?;
            f.write_all(&b)?;
        }
        f.seek(SeekFrom::Start(end))?;
        Ok(())
    }
}

impl crate::Sink for WavWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.file.write_all(bytes)?;
        self.data_bytes += bytes.len() as u64;
        Ok(())
    }

    fn checkpoint(&mut self) -> std::io::Result<()> {
        self.checkpoint_header()
    }

    fn finish(&mut self) -> std::io::Result<()> {
        // A data chunk of odd length gets a pad byte.
        if self.data_bytes % 2 == 1 {
            self.file.write_all(&[0])?;
        }
        self.checkpoint_header()?;
        self.file.flush()?;
        self.file.get_ref().sync_all()
    }

    fn data_bytes(&self) -> u64 {
        self.data_bytes
    }
}
