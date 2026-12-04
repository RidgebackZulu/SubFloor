//! A minimal WAV writer (32-bit float, mono), for capturing the receiver's audio in tests.

use std::io::{Seek, SeekFrom, Write};

pub struct Writer {
    file: std::fs::File,
    samples: u32,
}

impl Writer {
    pub fn create(path: &str, rate: u32) -> std::io::Result<Self> {
        let mut file = std::fs::File::create(path)?;
        let mut h = Vec::new();
        h.extend_from_slice(b"RIFF");
        h.extend_from_slice(&0u32.to_le_bytes());
        h.extend_from_slice(b"WAVEfmt ");
        h.extend_from_slice(&16u32.to_le_bytes());
        h.extend_from_slice(&3u16.to_le_bytes()); // IEEE float
        h.extend_from_slice(&1u16.to_le_bytes());
        h.extend_from_slice(&rate.to_le_bytes());
        h.extend_from_slice(&(rate * 4).to_le_bytes());
        h.extend_from_slice(&4u16.to_le_bytes());
        h.extend_from_slice(&32u16.to_le_bytes());
        h.extend_from_slice(b"data");
        h.extend_from_slice(&0u32.to_le_bytes());
        file.write_all(&h)?;
        Ok(Self { file, samples: 0 })
    }

    pub fn write(&mut self, x: &[f32]) -> std::io::Result<()> {
        let bytes: Vec<u8> = x.iter().flat_map(|v| v.to_le_bytes()).collect();
        self.file.write_all(&bytes)?;
        self.samples += x.len() as u32;
        // Keep the header right as we go, so the file is valid even if SubFloor is killed.
        let data = self.samples * 4;
        self.file.seek(SeekFrom::Start(4))?;
        self.file.write_all(&(36 + data).to_le_bytes())?;
        self.file.seek(SeekFrom::Start(40))?;
        self.file.write_all(&data.to_le_bytes())?;
        self.file.seek(SeekFrom::End(0))?;
        Ok(())
    }
}
