//! The spectrum analyzer: windowed FFTs over every sample (Welch's method), averaged into a live
//! trace at the display's rate and into waterfall rows at the waterfall's speed.
//!
//! Every output carries the tuning it was measured at. When the radio is retuned, the analyzer
//! starts afresh on the new samples rather than mixing old and new.

use crate::window::WindowKind;
use crate::{C32, IqBlock};
use rustfft::{Fft, FftPlanner};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const FFT_SIZES: [usize; 9] = [1024, 2048, 4096, 8192, 16_384, 32_768, 65_536, 131_072, 262_144];

#[derive(Clone, Debug, PartialEq)]
pub struct AnalyzerConfig {
    pub fft_size: usize,
    pub window: WindowKind,
    /// Live trace updates per second.
    pub trace_fps: f64,
    /// Waterfall rows per second.
    pub rows_per_sec: f64,
    /// Exponential averaging of the live trace, 0 (none) to 0.95.
    pub averaging: f32,
}

impl Default for AnalyzerConfig {
    fn default() -> Self {
        Self { fft_size: 65_536, window: WindowKind::BlackmanHarris, trace_fps: 60.0, rows_per_sec: 30.0, averaging: 0.5 }
    }
}

#[derive(Debug)]
pub struct AnalyzerControl {
    config: Mutex<AnalyzerConfig>,
    version: AtomicU64,
    pub quit: AtomicBool,
    /// Only blocks from this stream are analysed (u32::MAX: any), so a source that is stopping
    /// cannot interleave with the one taking over.
    pub active_stream: std::sync::atomic::AtomicU32,
    pub ffts: AtomicU64,
    pub dropped_frames: AtomicU64,
    /// Blocks the receiver could not take in time.
    pub dropped_tee: AtomicU64,
}

impl AnalyzerControl {
    pub fn new(config: AnalyzerConfig) -> Arc<Self> {
        Arc::new(Self {
            config: Mutex::new(config),
            version: AtomicU64::new(1),
            quit: AtomicBool::new(false),
            active_stream: std::sync::atomic::AtomicU32::new(u32::MAX),
            ffts: AtomicU64::new(0),
            dropped_frames: AtomicU64::new(0),
            dropped_tee: AtomicU64::new(0),
        })
    }

    pub fn set(&self, config: AnalyzerConfig) {
        let mut c = self.config.lock().unwrap();
        if *c != config {
            *c = config;
            self.version.fetch_add(1, Ordering::Release);
        }
    }

    pub fn get(&self) -> AnalyzerConfig {
        self.config.lock().unwrap().clone()
    }
}

/// One spectrum, in dBFS, from the lowest frequency to the highest (DC in the middle).
#[derive(Clone, Debug)]
pub struct SpectrumFrame {
    pub center_hz: f64,
    pub rate_hz: f64,
    pub bins: Vec<f32>,
    /// A waterfall row (Welch average over the row's interval) rather than a live trace update.
    pub is_row: bool,
    pub overload: bool,
    /// Stream time at the end of the spectrum, seconds.
    pub t: f64,
}

impl SpectrumFrame {
    /// The frequency of the lowest bin's centre... (bin `i` covers `start + i·bin_hz`).
    pub fn start_hz(&self) -> f64 {
        self.center_hz - self.rate_hz / 2.0
    }
    pub fn bin_hz(&self) -> f64 {
        self.rate_hz / self.bins.len() as f64
    }
}

struct State {
    config: AnalyzerConfig,
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    norm: f32,
    scratch: Vec<C32>,
    work: Vec<C32>,
    pending: Vec<C32>,
    /// Stream time of `pending[0]`.
    pending_t0: f64,
    pos: usize,
    hop: usize,
    tuning: Option<(f64, f64, u32)>,
    acc_trace: Vec<f32>,
    n_trace: u32,
    acc_row: Vec<f32>,
    n_row: u32,
    avg: Option<Vec<f32>>,
    last_trace_t: f64,
    last_row_t: f64,
    overload: bool,
}

impl State {
    fn new(config: AnalyzerConfig, planner: &mut FftPlanner<f32>) -> Self {
        let n = config.fft_size;
        let fft = planner.plan_fft_forward(n);
        let window = config.window.coefficients(n);
        let sum: f32 = window.iter().sum();
        let scratch = vec![C32::new(0.0, 0.0); fft.get_inplace_scratch_len()];
        Self {
            norm: 1.0 / (sum * sum),
            fft,
            window,
            scratch,
            work: vec![C32::new(0.0, 0.0); n],
            pending: Vec::new(),
            pending_t0: 0.0,
            pos: 0,
            hop: n / 2,
            tuning: None,
            acc_trace: vec![0.0; n],
            n_trace: 0,
            acc_row: vec![0.0; n],
            n_row: 0,
            avg: None,
            last_trace_t: f64::NEG_INFINITY,
            last_row_t: f64::NEG_INFINITY,
            overload: false,
            config,
        }
    }

    fn reset_stream(&mut self) {
        self.pending.clear();
        self.pos = 0;
        self.acc_trace.iter_mut().for_each(|v| *v = 0.0);
        self.acc_row.iter_mut().for_each(|v| *v = 0.0);
        self.n_trace = 0;
        self.n_row = 0;
        self.avg = None;
        self.last_trace_t = f64::NEG_INFINITY;
        self.last_row_t = f64::NEG_INFINITY;
    }

    fn feed(&mut self, block: &IqBlock, out: &SyncSender<SpectrumFrame>, control: &AnalyzerControl) -> bool {
        let tuning = (block.center_hz, block.rate_hz, block.stream);
        if self.tuning != Some(tuning) {
            self.tuning = Some(tuning);
            self.reset_stream();
        }
        if self.pending.is_empty() {
            self.pending_t0 = block.t0;
            self.pos = 0;
        }
        self.overload |= block.overload;
        self.pending.extend_from_slice(&block.samples);
        let n = self.config.fft_size;
        let rate = block.rate_hz;
        // At least two FFTs per output so every output is an average; never skip samples (hop ≤ N/2).
        let wanted = 2.0 * self.config.trace_fps.max(self.config.rows_per_sec);
        self.hop = ((rate / wanted) as usize).clamp(1, n / 2);

        while self.pos + n <= self.pending.len() {
            for i in 0..n {
                self.work[i] = self.pending[self.pos + i] * self.window[i];
            }
            self.fft.process_with_scratch(&mut self.work, &mut self.scratch);
            let half = n / 2;
            for (i, (t, r)) in self.acc_trace.iter_mut().zip(self.acc_row.iter_mut()).enumerate() {
                // fftshift: output bin i is FFT bin (i + N/2) mod N.
                let p = self.work[(i + half) % n].norm_sqr() * self.norm;
                *t += p;
                *r += p;
            }
            self.n_trace += 1;
            self.n_row += 1;
            control.ffts.fetch_add(1, Ordering::Relaxed);
            let t_end = self.pending_t0 + (self.pos + n) as f64 / rate;
            self.pos += self.hop;

            if t_end - self.last_trace_t >= 1.0 / self.config.trace_fps * 0.999 {
                self.last_trace_t = t_end;
                let k = 1.0 / self.n_trace as f32;
                let a = self.config.averaging.clamp(0.0, 0.98);
                let avg = match self.avg.take() {
                    None => self.acc_trace.iter().map(|v| v * k).collect::<Vec<_>>(),
                    Some(mut avg) => {
                        for (av, v) in avg.iter_mut().zip(&self.acc_trace) {
                            *av = a * *av + (1.0 - a) * v * k;
                        }
                        avg
                    }
                };
                let bins = to_db(&avg);
                self.avg = Some(avg);
                self.acc_trace.iter_mut().for_each(|v| *v = 0.0);
                self.n_trace = 0;
                let frame = SpectrumFrame { center_hz: tuning.0, rate_hz: rate, bins, is_row: false, overload: self.overload, t: t_end };
                self.overload = false;
                if !send(out, frame, control) {
                    return false;
                }
            }
            if t_end - self.last_row_t >= 1.0 / self.config.rows_per_sec * 0.999 {
                self.last_row_t = t_end;
                let k = 1.0 / self.n_row as f32;
                let mean: Vec<f32> = self.acc_row.iter().map(|v| v * k).collect();
                self.acc_row.iter_mut().for_each(|v| *v = 0.0);
                self.n_row = 0;
                let frame =
                    SpectrumFrame { center_hz: tuning.0, rate_hz: rate, bins: to_db(&mean), is_row: true, overload: false, t: t_end };
                if !send(out, frame, control) {
                    return false;
                }
            }
        }
        // Drop what every future FFT has passed.
        if self.pos > 0 {
            let consumed = self.pos.min(self.pending.len());
            self.pending.drain(..consumed);
            self.pending_t0 += consumed as f64 / rate;
            self.pos -= consumed;
        }
        true
    }
}

fn to_db(power: &[f32]) -> Vec<f32> {
    power.iter().map(|&p| 10.0 * p.max(1e-20).log10()).collect()
}

/// False when the receiver is gone.
fn send(out: &SyncSender<SpectrumFrame>, frame: SpectrumFrame, control: &AnalyzerControl) -> bool {
    match out.try_send(frame) {
        Ok(()) => true,
        Err(TrySendError::Full(_)) => {
            control.dropped_frames.fetch_add(1, Ordering::Relaxed);
            true
        }
        Err(TrySendError::Disconnected(_)) => false,
    }
}

/// Starts the analyzer. Each block from the active source is also passed to `tee` (the receiver)
/// before it is analysed.
pub fn spawn(
    control: Arc<AnalyzerControl>,
    input: Receiver<IqBlock>,
    out: SyncSender<SpectrumFrame>,
    tee: Option<SyncSender<IqBlock>>,
) -> std::thread::JoinHandle<()> {
    std::thread::Builder::new()
        .name("sf-analyzer".into())
        .spawn(move || {
            let mut planner = FftPlanner::new();
            let mut version = control.version.load(Ordering::Acquire);
            let mut state = State::new(control.get(), &mut planner);
            while !control.quit.load(Ordering::Relaxed) {
                let block = match input.recv_timeout(Duration::from_millis(50)) {
                    Ok(b) => b,
                    Err(RecvTimeoutError::Timeout) => continue,
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                let v = control.version.load(Ordering::Acquire);
                if v != version {
                    version = v;
                    let tuning = state.tuning;
                    state = State::new(control.get(), &mut planner);
                    state.tuning = tuning;
                }
                let active = control.active_stream.load(Ordering::Relaxed);
                if active != u32::MAX && block.stream != active {
                    continue;
                }
                if let Some(t) = &tee
                    && t.try_send(block.clone()).is_err()
                {
                    control.dropped_tee.fetch_add(1, Ordering::Relaxed);
                }
                if !state.feed(&block, &out, &control) {
                    return;
                }
            }
        })
        .expect("analyzer thread")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::sync_channel;

    fn tone_block(t0: f64, n: usize, rate: f64, offset_hz: f64, amp: f32) -> IqBlock {
        let samples = (0..n)
            .map(|k| {
                let ph = 2.0 * std::f64::consts::PI * offset_hz * (t0 + k as f64 / rate);
                C32::new(amp * ph.cos() as f32, amp * ph.sin() as f32)
            })
            .collect();
        IqBlock { samples: std::sync::Arc::new(samples), center_hz: 14e6, rate_hz: rate, t0, overload: false, stream: 0 }
    }

    #[test]
    fn a_full_scale_tone_reads_zero_dbfs_in_the_right_bin() {
        let control = AnalyzerControl::new(AnalyzerConfig { fft_size: 4096, averaging: 0.0, ..Default::default() });
        let (tx, rx) = sync_channel(1000);
        let mut planner = FftPlanner::new();
        let mut state = State::new(control.get(), &mut planner);
        let rate = 2e6;
        // A tone exactly on a bin: +250 kHz is bin 512 above the centre.
        let offset = 250e3;
        let mut t = 0.0;
        for _ in 0..10 {
            assert!(state.feed(&tone_block(t, 20_000, rate, offset, 1.0), &tx, &control));
            t += 0.01;
        }
        let frame = rx.try_iter().find(|f| !f.is_row).expect("a trace frame");
        let (peak_i, peak) = frame.bins.iter().enumerate().fold((0, f32::MIN), |a, (i, &v)| if v > a.1 { (i, v) } else { a });
        assert_eq!(peak_i, 2048 + 512);
        assert!(peak.abs() < 0.1, "peak {peak} dBFS");
        assert!((frame.start_hz() + peak_i as f64 * frame.bin_hz() - (14e6 + offset)).abs() < 1.0);
    }

    #[test]
    fn retuning_restarts_the_average() {
        let control = AnalyzerControl::new(AnalyzerConfig { fft_size: 1024, averaging: 0.9, ..Default::default() });
        let (tx, rx) = sync_channel(10_000);
        let mut planner = FftPlanner::new();
        let mut state = State::new(control.get(), &mut planner);
        let mut b = tone_block(0.0, 20_000, 2e6, 100e3, 1.0);
        state.feed(&b, &tx, &control);
        b.center_hz = 15e6;
        b.t0 = 0.01;
        state.feed(&b, &tx, &control);
        let last = rx.try_iter().filter(|f| !f.is_row).last().unwrap();
        assert_eq!(last.center_hz, 15e6);
    }
}
