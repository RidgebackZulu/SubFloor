//! Recording and playback: audio and IQ to WAV, FLAC and SigMF, with a rolling pre-roll so a
//! recording can start before the click; auto-recording on the squelch; and reading recordings back
//! (IQ as a source, audio through the speakers).

pub mod flac;
pub mod format;
mod md5;
pub mod names;
pub mod reader;
pub mod recorder;
pub mod ring;
pub mod sigmf;
pub mod time;
pub mod trigger;
pub mod wav;

pub use format::{FileFormat, SampleFormat, StreamKind};
pub use recorder::{Context, Recorder, Setup, Status};
pub use trigger::{AutoTiming, AutoTrigger, Event};

/// Where a recording's samples go: a WAV, FLAC or SigMF file.
pub trait Sink: Send {
    /// Appends samples, already in the file's sample format and interleaved.
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<()>;
    /// Makes the file readable as it stands (header sizes, metadata), so a crash loses little.
    fn checkpoint(&mut self) -> std::io::Result<()>;
    /// Completes the file.
    fn finish(&mut self) -> std::io::Result<()>;
    /// Sample bytes written so far.
    fn data_bytes(&self) -> u64;
}
