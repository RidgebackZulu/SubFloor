//! SigMF: the samples in name.sigmf-data, described by name.sigmf-meta (JSON).

use crate::SampleFormat;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

pub struct SigmfWriter {
    data: BufWriter<File>,
    meta_path: PathBuf,
    meta: String,
    data_bytes: u64,
}

/// The SigMF datatype of complex samples in `format`.
pub fn datatype(format: SampleFormat) -> &'static str {
    match format {
        SampleFormat::Float32 => "cf32_le",
        SampleFormat::Int24 => "ci32_le",
        SampleFormat::Int16 => "ci16_le",
    }
}

impl SigmfWriter {
    /// `data_path` ends in .sigmf-data; the metadata goes next to it.
    pub fn create(data_path: &Path, rate: f64, format: SampleFormat, center_hz: f64, start_unix: f64, hw: &str) -> std::io::Result<Self> {
        let meta_path = data_path.with_extension("sigmf-meta");
        let meta = serde_json::json!({
            "global": {
                "core:datatype": datatype(format),
                "core:sample_rate": rate,
                "core:version": "1.0.0",
                "core:recorder": "SubFloor",
                "core:hw": hw,
            },
            "captures": [{
                "core:sample_start": 0,
                "core:frequency": center_hz,
                "core:datetime": crate::time::utc(start_unix).iso(),
            }],
            "annotations": [],
        });
        let meta = serde_json::to_string_pretty(&meta).map_err(std::io::Error::other)?;
        std::fs::write(&meta_path, &meta)?;
        Ok(Self { data: BufWriter::with_capacity(1 << 20, File::create(data_path)?), meta_path, meta, data_bytes: 0 })
    }
}

impl crate::Sink for SigmfWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.data.write_all(bytes)?;
        self.data_bytes += bytes.len() as u64;
        Ok(())
    }

    fn checkpoint(&mut self) -> std::io::Result<()> {
        self.data.flush()
    }

    fn finish(&mut self) -> std::io::Result<()> {
        self.data.flush()?;
        self.data.get_ref().sync_all()?;
        // Rewritten in case it was lost (the data is what matters, and it is complete).
        std::fs::write(&self.meta_path, &self.meta)
    }

    fn data_bytes(&self) -> u64 {
        self.data_bytes
    }
}
