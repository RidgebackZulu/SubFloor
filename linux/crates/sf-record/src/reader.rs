//! Reading recordings back: IQ files (WAV, with the centre frequency from an auxi chunk or the file
//! name, and SigMF) as a source, and audio files (WAV, FLAC) for the player.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// How an IQ file's samples are stored.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum IqSample {
    U8,
    I8,
    I16,
    I24,
    F32,
}

impl IqSample {
    pub fn bytes(self) -> usize {
        match self {
            Self::U8 | Self::I8 => 1,
            Self::I16 => 2,
            Self::I24 => 3,
            Self::F32 => 4,
        }
    }

    fn value(self, b: &[u8]) -> f32 {
        match self {
            Self::U8 => (b[0] as f32 - 127.5) / 127.5,
            Self::I8 => b[0] as i8 as f32 / 127.0,
            Self::I16 => i16::from_le_bytes([b[0], b[1]]) as f32 / 32_767.0,
            Self::I24 => ((i32::from_le_bytes([b[0], b[1], b[2], 0]) << 8) >> 8) as f32 / 8_388_607.0,
            Self::F32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        }
    }
}

/// An IQ recording.
#[derive(Clone, Debug)]
pub struct IqInfo {
    pub path: PathBuf,
    /// The file the samples are in (the .sigmf-data for SigMF).
    pub data_path: PathBuf,
    pub rate: f64,
    pub center_hz: Option<f64>,
    pub sample: IqSample,
    pub data_offset: u64,
    pub frames: u64,
    pub start_unix: Option<f64>,
}

impl IqInfo {
    pub fn seconds(&self) -> f64 {
        self.frames as f64 / self.rate
    }
}

/// What a WAV holds: (format tag, channels, rate, bits, data offset, data bytes, auxi centre, auxi start).
struct WavInfo {
    tag: u16,
    channels: u16,
    rate: u32,
    bits: u16,
    data_offset: u64,
    data_len: u64,
    center_hz: Option<f64>,
    start_unix: Option<f64>,
}

fn read_wav(path: &Path) -> Result<WavInfo, String> {
    let mut f = File::open(path).map_err(|e| e.to_string())?;
    let file_len = f.metadata().map_err(|e| e.to_string())?.len();
    let mut head = [0u8; 12];
    f.read_exact(&mut head).map_err(|_| "too short for a WAV".to_string())?;
    if &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return Err("not a WAV file".into());
    }
    let mut info = WavInfo { tag: 0, channels: 0, rate: 0, bits: 0, data_offset: 0, data_len: 0, center_hz: None, start_unix: None };
    let mut at = 12u64;
    while at + 8 <= file_len {
        f.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
        let mut ch = [0u8; 8];
        if f.read_exact(&mut ch).is_err() {
            break;
        }
        let len = u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]) as u64;
        match &ch[0..4] {
            b"fmt " => {
                let mut b = vec![0u8; len.min(64) as usize];
                f.read_exact(&mut b).map_err(|e| e.to_string())?;
                info.tag = u16::from_le_bytes([b[0], b[1]]);
                info.channels = u16::from_le_bytes([b[2], b[3]]);
                info.rate = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
                info.bits = u16::from_le_bytes([b[14], b[15]]);
                // WAVE_FORMAT_EXTENSIBLE: the real tag starts the sub-format GUID.
                if info.tag == 0xFFFE && b.len() >= 26 {
                    info.tag = u16::from_le_bytes([b[24], b[25]]);
                }
            }
            b"auxi" if len >= 36 => {
                let mut b = vec![0u8; len.min(200) as usize];
                f.read_exact(&mut b).map_err(|e| e.to_string())?;
                let center = u32::from_le_bytes([b[32], b[33], b[34], b[35]]);
                if center > 0 {
                    info.center_hz = Some(center as f64);
                }
                let w = |i: usize| u16::from_le_bytes([b[2 * i], b[2 * i + 1]]) as u32;
                let (y, mo, d, h, mi, s, ms) = (w(0), w(1), w(3), w(4), w(5), w(6), w(7));
                if (1990..3000).contains(&y) && (1..=12).contains(&mo) && (1..=31).contains(&d) {
                    let days = crate::time::days_from_civil(y as i32, mo, d);
                    info.start_unix = Some(days as f64 * 86_400.0 + (h * 3600 + mi * 60 + s) as f64 + ms as f64 / 1000.0);
                }
            }
            b"data" => {
                info.data_offset = at + 8;
                // A size never written (a recorder that crashed, or 0xFFFFFFFF): to the end of the file.
                let rest = file_len - info.data_offset;
                info.data_len = if len == 0 || len > rest { rest } else { len };
                break;
            }
            _ => {}
        }
        at += 8 + len + (len & 1);
    }
    if info.data_offset == 0 || info.channels == 0 || info.rate == 0 {
        return Err("a WAV without its format or data".into());
    }
    Ok(info)
}

/// Opens an IQ recording: a two-channel WAV or SigMF (either of its two files).
pub fn open_iq(path: &Path) -> Result<IqInfo, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if name.ends_with(".sigmf-meta") || name.ends_with(".sigmf-data") {
        return open_sigmf(path);
    }
    let w = read_wav(path)?;
    if w.channels != 2 {
        return Err(format!("{} channel(s): an IQ recording has two", w.channels));
    }
    let sample = match (w.tag, w.bits) {
        (1, 8) => IqSample::U8,
        (1, 16) => IqSample::I16,
        (1, 24) => IqSample::I24,
        (3, 32) => IqSample::F32,
        (t, b) => return Err(format!("unsupported samples (format {t}, {b}-bit)")),
    };
    let frames = w.data_len / (2 * sample.bytes() as u64);
    Ok(IqInfo {
        path: path.to_path_buf(),
        data_path: path.to_path_buf(),
        rate: w.rate as f64,
        center_hz: w.center_hz.or_else(|| crate::names::frequency_in(&name)),
        sample,
        data_offset: w.data_offset,
        frames,
        start_unix: w.start_unix,
    })
}

fn open_sigmf(path: &Path) -> Result<IqInfo, String> {
    let meta_path = path.with_extension("sigmf-meta");
    let data_path = path.with_extension("sigmf-data");
    let text = std::fs::read_to_string(&meta_path).map_err(|e| format!("{}: {e}", meta_path.display()))?;
    let meta: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("sigmf-meta: {e}"))?;
    let g = &meta["global"];
    let datatype = g["core:datatype"].as_str().unwrap_or("");
    let sample = match datatype {
        "cu8" => IqSample::U8,
        "ci8" => IqSample::I8,
        "ci16_le" => IqSample::I16,
        "cf32_le" => IqSample::F32,
        t => return Err(format!("unsupported SigMF datatype \"{t}\"")),
    };
    let rate = g["core:sample_rate"].as_f64().ok_or("SigMF without core:sample_rate")?;
    let capture = &meta["captures"][0];
    let len = std::fs::metadata(&data_path).map_err(|e| format!("{}: {e}", data_path.display()))?.len();
    Ok(IqInfo {
        path: path.to_path_buf(),
        data_path,
        rate,
        center_hz: capture["core:frequency"].as_f64(),
        sample,
        data_offset: 0,
        frames: len / (2 * sample.bytes() as u64),
        start_unix: capture["core:datetime"].as_str().and_then(parse_iso),
    })
}

/// `2026-12-04T20:15:00.123Z` as Unix seconds.
fn parse_iso(s: &str) -> Option<f64> {
    let (date, time) = s.trim_end_matches('Z').split_once('T')?;
    let mut d = date.split('-').map(|v| v.parse::<i64>().ok());
    let (y, mo, da) = (d.next()??, d.next()??, d.next()??);
    let mut t = time.split(':');
    let (h, mi) = (t.next()?.parse::<f64>().ok()?, t.next()?.parse::<f64>().ok()?);
    let sec = t.next().and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    Some(crate::time::days_from_civil(y as i32, mo as u32, da as u32) as f64 * 86_400.0 + h * 3600.0 + mi * 60.0 + sec)
}

/// Reads an IQ recording's samples.
pub struct IqReader {
    pub info: IqInfo,
    file: BufReader<File>,
    pos: u64,
    raw: Vec<u8>,
}

impl IqReader {
    pub fn new(info: IqInfo) -> std::io::Result<Self> {
        let mut file = BufReader::with_capacity(1 << 20, File::open(&info.data_path)?);
        file.seek(SeekFrom::Start(info.data_offset))?;
        Ok(Self { info, file, pos: 0, raw: Vec::new() })
    }

    pub fn position(&self) -> u64 {
        self.pos
    }

    pub fn seek(&mut self, frame: u64) -> std::io::Result<()> {
        let frame = frame.min(self.info.frames);
        let fb = 2 * self.info.sample.bytes() as u64;
        self.file.seek(SeekFrom::Start(self.info.data_offset + frame * fb))?;
        self.pos = frame;
        Ok(())
    }

    /// Up to `n` frames, appended to `out` as interleaved I, Q. Returns how many (0 at the end).
    pub fn read(&mut self, n: usize, out: &mut Vec<f32>) -> std::io::Result<usize> {
        let n = (n as u64).min(self.info.frames - self.pos) as usize;
        let sb = self.info.sample.bytes();
        self.raw.resize(n * 2 * sb, 0);
        self.file.read_exact(&mut self.raw)?;
        out.extend(self.raw.chunks_exact(sb).map(|b| self.info.sample.value(b)));
        self.pos += n as u64;
        Ok(n)
    }
}

// MARK: Audio files

/// An audio recording for the player: mono samples at its own rate.
pub struct AudioReader {
    pub path: PathBuf,
    pub rate: u32,
    pub frames: u64,
    pos: u64,
    kind: AudioKind,
}

enum AudioKind {
    Wav { file: BufReader<File>, info: WavInfo },
    Flac { reader: Box<claxon::FlacReader<File>>, channels: usize, scale: f32, buffer: Vec<i32>, used: usize },
}

impl AudioReader {
    pub fn open(path: &Path) -> Result<Self, String> {
        let is_flac = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("flac"));
        if is_flac {
            let reader = claxon::FlacReader::open(path).map_err(|e| e.to_string())?;
            let si = reader.streaminfo();
            return Ok(Self {
                path: path.to_path_buf(),
                rate: si.sample_rate,
                frames: si.samples.unwrap_or(0),
                pos: 0,
                kind: AudioKind::Flac {
                    reader: Box::new(reader),
                    channels: si.channels as usize,
                    scale: 1.0 / ((1i64 << (si.bits_per_sample - 1)) - 1) as f32,
                    buffer: Vec::new(),
                    used: 0,
                },
            });
        }
        let info = read_wav(path)?;
        if !matches!((info.tag, info.bits), (1, 16) | (1, 24) | (3, 32)) {
            return Err(format!("unsupported WAV samples (format {}, {}-bit)", info.tag, info.bits));
        }
        let mut file = BufReader::new(File::open(path).map_err(|e| e.to_string())?);
        file.seek(SeekFrom::Start(info.data_offset)).map_err(|e| e.to_string())?;
        let frames = info.data_len / (info.channels as u64 * info.bits as u64 / 8);
        Ok(Self { path: path.to_path_buf(), rate: info.rate, frames, pos: 0, kind: AudioKind::Wav { file, info } })
    }

    pub fn seconds(&self) -> f64 {
        self.frames as f64 / self.rate.max(1) as f64
    }

    pub fn position(&self) -> u64 {
        self.pos
    }

    /// Moves to `frame` (FLAC decodes up to it from the start).
    pub fn seek(&mut self, frame: u64) -> Result<(), String> {
        let frame = frame.min(self.frames);
        match &mut self.kind {
            AudioKind::Wav { file, info } => {
                let fb = info.channels as u64 * info.bits as u64 / 8;
                file.seek(SeekFrom::Start(info.data_offset + frame * fb)).map_err(|e| e.to_string())?;
                self.pos = frame;
            }
            AudioKind::Flac { .. } => {
                let mut fresh = Self::open(&self.path)?;
                let mut skip = Vec::new();
                while fresh.pos < frame {
                    skip.clear();
                    if fresh.read(((frame - fresh.pos) as usize).min(1 << 16), &mut skip)? == 0 {
                        break;
                    }
                }
                *self = fresh;
            }
        }
        Ok(())
    }

    /// Up to `n` frames, mixed to mono, appended to `out`. Returns how many (0 at the end).
    pub fn read(&mut self, n: usize, out: &mut Vec<f32>) -> Result<usize, String> {
        let mut got = 0;
        match &mut self.kind {
            AudioKind::Wav { file, info } => {
                let ch = info.channels as usize;
                let sb = info.bits as usize / 8;
                let want = (n as u64).min(self.frames - self.pos) as usize;
                let mut raw = vec![0u8; want * ch * sb];
                file.read_exact(&mut raw).map_err(|e| e.to_string())?;
                let sample = |b: &[u8]| match (info.tag, sb) {
                    (3, 4) => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                    (_, 2) => i16::from_le_bytes([b[0], b[1]]) as f32 / 32_767.0,
                    _ => ((i32::from_le_bytes([b[0], b[1], b[2], 0]) << 8) >> 8) as f32 / 8_388_607.0,
                };
                for frame in raw.chunks_exact(ch * sb) {
                    out.push(frame.chunks_exact(sb).map(sample).sum::<f32>() / ch as f32);
                }
                got = want;
            }
            AudioKind::Flac { reader, channels, scale, buffer, used } => {
                while got < n {
                    if *used >= buffer.len() {
                        let mut blocks = reader.blocks();
                        match blocks.read_next_or_eof(std::mem::take(buffer)) {
                            Ok(Some(block)) => {
                                // Interleave the block's channels.
                                let len = block.duration() as usize;
                                let mut inter = Vec::with_capacity(len * *channels);
                                for i in 0..len {
                                    for c in 0..*channels {
                                        inter.push(block.sample(c as u32, i as u32));
                                    }
                                }
                                *buffer = inter;
                                *used = 0;
                            }
                            Ok(None) => break,
                            Err(e) => return Err(e.to_string()),
                        }
                    }
                    let frames_left = (buffer.len() - *used) / *channels;
                    let take = frames_left.min(n - got);
                    for f in 0..take {
                        let at = *used + f * *channels;
                        let sum: i32 = buffer[at..at + *channels].iter().sum();
                        out.push(sum as f32 * *scale / *channels as f32);
                    }
                    *used += take * *channels;
                    got += take;
                }
            }
        }
        self.pos += got as u64;
        Ok(got)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SampleFormat, Sink};

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sf-read-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn iq_wav_and_sigmf_read_back_with_their_frequency() {
        let d = dir("iq");
        let iq: Vec<f32> = (0..2000).map(|i| ((i % 200) as f32 - 100.0) / 200.0).collect();
        let mut bytes = Vec::new();
        SampleFormat::Int16.encode(&iq, &mut bytes);
        let start = crate::time::days_from_civil(2026, 12, 4) as f64 * 86_400.0;
        let wav = d.join("a.wav");
        let mut w = crate::wav::WavWriter::create(
            &wav,
            250_000,
            2,
            SampleFormat::Int16,
            Some(crate::wav::Auxi { center_hz: 7.1e6, start_unix: start }),
        )
        .unwrap();
        w.write(&bytes).unwrap();
        w.finish().unwrap();
        let info = open_iq(&wav).unwrap();
        assert_eq!((info.rate, info.center_hz, info.frames, info.sample), (250_000.0, Some(7.1e6), 1000, IqSample::I16));
        assert_eq!(info.start_unix, Some(start));
        let mut r = IqReader::new(info).unwrap();
        r.seek(10).unwrap();
        let mut out = Vec::new();
        assert_eq!(r.read(5, &mut out).unwrap(), 5);
        assert!((out[0] - iq[20]).abs() < 1e-4 && (out[9] - iq[29]).abs() < 1e-4);

        let data = d.join("b.sigmf-data");
        let mut f32bytes = Vec::new();
        SampleFormat::Float32.encode(&iq, &mut f32bytes);
        let mut s = crate::sigmf::SigmfWriter::create(&data, 2e6, SampleFormat::Float32, 433.92e6, start, "test").unwrap();
        s.write(&f32bytes).unwrap();
        s.finish().unwrap();
        let info = open_iq(&d.join("b.sigmf-meta")).unwrap();
        assert_eq!((info.rate, info.center_hz, info.frames, info.sample), (2e6, Some(433.92e6), 1000, IqSample::F32));
        assert!((info.start_unix.unwrap() - start).abs() < 1e-3);
        // A file name gives the frequency when nothing else does.
        std::fs::copy(&wav, d.join("HDSDR_20200101_120000Z_14200000Hz_RF.wav")).unwrap();
        let mut plain = std::fs::read(&wav).unwrap();
        let at = plain.windows(4).position(|w| w == b"auxi").unwrap();
        plain[at..at + 4].copy_from_slice(b"junk");
        std::fs::write(d.join("HDSDR_20200101_120000Z_14200000Hz_RF.wav"), plain).unwrap();
        assert_eq!(open_iq(&d.join("HDSDR_20200101_120000Z_14200000Hz_RF.wav")).unwrap().center_hz, Some(14.2e6));
    }

    #[test]
    fn audio_files_play_back_and_seek() {
        let d = dir("audio");
        let x: Vec<f32> = (0..10_000).map(|i| ((i % 1000) as f32 - 500.0) / 1000.0).collect();
        for fmt in ["wav", "flac"] {
            let path = d.join(format!("a.{fmt}"));
            let mut bytes = Vec::new();
            SampleFormat::Int24.encode(&x, &mut bytes);
            let mut sink: Box<dyn Sink> = if fmt == "wav" {
                Box::new(crate::wav::WavWriter::create(&path, 48_000, 1, SampleFormat::Int24, None).unwrap())
            } else {
                Box::new(crate::flac::FlacWriter::create(&path, 48_000, 1, SampleFormat::Int24, &[]).unwrap())
            };
            sink.write(&bytes).unwrap();
            sink.finish().unwrap();
            let mut r = AudioReader::open(&path).unwrap();
            assert_eq!((r.rate, r.frames), (48_000, 10_000));
            let mut out = Vec::new();
            while r.read(3000, &mut out).unwrap() > 0 {}
            assert_eq!(out.len(), 10_000);
            assert!(out.iter().zip(&x).all(|(a, b)| (a - b).abs() < 1e-5), "{fmt}");
            r.seek(9_000).unwrap();
            out.clear();
            r.read(10, &mut out).unwrap();
            assert!((out[0] - x[9000]).abs() < 1e-5, "{fmt} seek");
        }
    }
}
