//! The radio as the panel sees it: the source (the demo band until M1 brings the RSP), the
//! analyzer, the tuning, and the latest spectrum.

use crate::settings::{Agc, Settings};
use sf_dsp::analyzer::{self, AnalyzerConfig, AnalyzerControl, SpectrumFrame};
use sf_dsp::demo::{self, DemoControl};
use sf_dsp::window::WindowKind;
use sf_dsp::{IqBlock, rsp};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, sync_channel};
use std::time::Instant;

pub struct Radio {
    demo: Arc<DemoControl>,
    analyzer: Arc<AnalyzerControl>,
    frames: Receiver<SpectrumFrame>,
    threads: Vec<std::thread::JoinHandle<()>>,
    /// The newest live spectrum.
    pub trace: Option<SpectrumFrame>,
    /// Peak hold per bin, aligned with `trace`.
    pub peak: Vec<f32>,
    /// Waterfall rows that arrived since the last frame.
    pub new_rows: Vec<SpectrumFrame>,
    pub trace_seq: u64,
    pub overload_until: Instant,
    /// The noise floor of the live trace, dB (smoothed).
    pub noise_floor_db: f32,
    /// The hardware AGC's current gain reduction (when the AGC is on).
    pub agc_gr: f64,
    /// Signal level in the passband, dBFS (for the S-meter), and its peak.
    pub level_db: f32,
    pub level_peak_db: f32,
    level_peak_t: Instant,
    pub stats: Stats,
}

#[derive(Default, Clone, Copy)]
pub struct Stats {
    pub ffts_per_s: f64,
    pub samples_per_s: f64,
    pub dropped_samples: u64,
    pub dropped_frames: u64,
    pub source_load: f64,
    last_ffts: u64,
    last_samples: u64,
    last_t: Option<Instant>,
}

impl Radio {
    pub fn new(settings: &Settings) -> Self {
        let demo = DemoControl::new(settings.center_hz, settings.sample_rate / settings.decimation as f64);
        let analyzer = AnalyzerControl::new(analyzer_config(settings));
        let (iq_tx, iq_rx) = sync_channel::<IqBlock>(64);
        let (frame_tx, frame_rx) = sync_channel::<SpectrumFrame>(512);
        let threads = vec![demo::spawn(demo.clone(), iq_tx), analyzer::spawn(analyzer.clone(), iq_rx, frame_tx)];
        let mut radio = Self {
            demo,
            analyzer,
            frames: frame_rx,
            threads,
            trace: None,
            peak: Vec::new(),
            new_rows: Vec::new(),
            trace_seq: 0,
            overload_until: Instant::now(),
            noise_floor_db: -120.0,
            agc_gr: settings.if_gain_reduction,
            level_db: -140.0,
            level_peak_db: -140.0,
            level_peak_t: Instant::now(),
            stats: Stats::default(),
        };
        radio.apply(settings);
        radio
    }

    /// Pushes the settings to the source and the analyzer (cheap; call whenever they change).
    pub fn apply(&mut self, s: &Settings) {
        let rate = s.sample_rate / s.decimation.max(1) as f64;
        self.demo.rate_hz.set(rate);
        // A PPM error moves where the radio really is; the demo has a perfect clock, so the
        // correction shows as the opposite shift.
        self.demo.center_hz.set(s.center_hz * (1.0 - s.ppm * 1e-6));
        self.demo.if_bandwidth_hz.set((s.if_bandwidth_khz as f64 * 1e3).min(rate));
        self.demo.gain_db.set(self.gain_db(s));
        self.demo.running.store(s.running, Ordering::Relaxed);
        self.analyzer.set(analyzer_config(s));
    }

    /// Front-end gain relative to the demo's nominal (LNA state 3, 40 dB IF gain reduction).
    pub fn gain_db(&self, s: &Settings) -> f64 {
        let table = rsp::lna_attenuation_db(s.center_hz);
        let att = table[(s.lna_state as usize).min(table.len() - 1)] as f64;
        let nominal = table[3.min(table.len() - 1)] as f64;
        let gr = if s.agc == Agc::Off { s.if_gain_reduction } else { self.agc_gr };
        -(att - nominal) - (gr - 40.0)
    }

    /// Takes everything the analyzer produced since the last frame.
    pub fn poll(&mut self, s: &Settings) {
        self.new_rows.clear();
        let mut latest: Option<SpectrumFrame> = None;
        for f in self.frames.try_iter() {
            if f.is_row {
                self.new_rows.push(f);
            } else {
                if f.overload {
                    self.overload_until = Instant::now() + std::time::Duration::from_millis(400);
                }
                latest = Some(f);
            }
        }
        if let Some(f) = latest {
            let retuned =
                self.trace.as_ref().is_none_or(|t| t.center_hz != f.center_hz || t.rate_hz != f.rate_hz || t.bins.len() != f.bins.len());
            if retuned || !s.peak_hold {
                self.peak = f.bins.clone();
            } else {
                for (p, &v) in self.peak.iter_mut().zip(&f.bins) {
                    *p = if v > *p { v } else { *p - 0.02 };
                }
            }
            // The noise floor: a low percentile, smoothed.
            let mut sample: Vec<f32> = f.bins.iter().step_by((f.bins.len() / 512).max(1)).copied().collect();
            sample.sort_by(|a, b| a.total_cmp(b));
            let p = sample[sample.len() / 5];
            self.noise_floor_db += (p - self.noise_floor_db) * if retuned { 1.0 } else { 0.1 };
            self.measure_level(&f, s);
            self.run_agc(&f, s);
            self.trace = Some(f);
            self.trace_seq += 1;
        }
        self.update_stats();
    }

    /// The strongest bin in the passband, as the S-meter's reading.
    fn measure_level(&mut self, f: &SpectrumFrame, s: &Settings) {
        let (lo, hi) = s.mode.passband(s.bandwidth_hz);
        let i0 = ((s.vfo_hz + lo - f.start_hz()) / f.bin_hz()).floor().max(0.0) as usize;
        let i1 = (((s.vfo_hz + hi - f.start_hz()) / f.bin_hz()).ceil().max(0.0) as usize).min(f.bins.len());
        // Total power in the passband, not the strongest bin, so wide and narrow signals compare.
        let power: f64 = f.bins.get(i0..i1).unwrap_or(&[]).iter().map(|&db| 10f64.powf(db as f64 / 10.0)).sum();
        let db = if power > 0.0 { (10.0 * power.log10()) as f32 } else { -140.0 };
        // Meter ballistics: fast attack, slower release.
        let k = if db > self.level_db { 0.6 } else { 0.12 };
        self.level_db += (db - self.level_db) * k;
        if self.level_db > self.level_peak_db || self.level_peak_t.elapsed().as_secs_f32() > 1.5 {
            self.level_peak_db = self.level_db;
            self.level_peak_t = Instant::now();
        }
    }

    /// The RSP's hardware AGC, modelled: steers the IF gain reduction so the strongest signal sits
    /// at the set point.
    fn run_agc(&mut self, f: &SpectrumFrame, s: &Settings) {
        let speed = match s.agc {
            Agc::Off => {
                self.agc_gr = s.if_gain_reduction;
                return;
            }
            Agc::Hz5 => 0.05,
            Agc::Hz50 => 0.3,
            Agc::Hz100 => 0.6,
        };
        let total: f64 = f.bins.iter().map(|&db| 10f64.powf(db as f64 / 10.0)).sum();
        let level = 10.0 * total.max(1e-20).log10();
        let error = level - s.agc_setpoint;
        self.agc_gr = (self.agc_gr + error * speed).clamp(20.0, 59.0);
        self.demo.gain_db.set(self.gain_db(s));
    }

    fn update_stats(&mut self) {
        let now = Instant::now();
        let st = &mut self.stats;
        let ffts = self.analyzer.ffts.load(Ordering::Relaxed);
        let samples = self.demo.generated_samples.load(Ordering::Relaxed);
        match st.last_t {
            Some(t) if now.duration_since(t).as_secs_f64() >= 0.5 => {
                let dt = now.duration_since(t).as_secs_f64();
                st.ffts_per_s = (ffts - st.last_ffts) as f64 / dt;
                st.samples_per_s = (samples - st.last_samples) as f64 / dt;
                st.last_ffts = ffts;
                st.last_samples = samples;
                st.last_t = Some(now);
            }
            None => {
                st.last_t = Some(now);
                st.last_ffts = ffts;
                st.last_samples = samples;
            }
            _ => {}
        }
        st.dropped_samples = self.demo.dropped_samples.load(Ordering::Relaxed);
        st.dropped_frames = self.analyzer.dropped_frames.load(Ordering::Relaxed);
        st.source_load = self.demo.load_permille.load(Ordering::Relaxed) as f64 / 1000.0;
    }

    pub fn overloaded(&self) -> bool {
        Instant::now() < self.overload_until
    }

    pub fn shutdown(&mut self) {
        self.demo.quit.store(true, Ordering::Relaxed);
        self.analyzer.quit.store(true, Ordering::Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

impl Drop for Radio {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub fn window_kind(name: &str) -> WindowKind {
    WindowKind::ALL.into_iter().find(|w| w.label() == name).unwrap_or(WindowKind::BlackmanHarris)
}

fn analyzer_config(s: &Settings) -> AnalyzerConfig {
    AnalyzerConfig {
        fft_size: s.fft_size,
        window: window_kind(&s.window),
        trace_fps: 60.0,
        rows_per_sec: s.rows_per_sec.clamp(2.0, 200.0),
        averaging: s.averaging as f32,
    }
}
