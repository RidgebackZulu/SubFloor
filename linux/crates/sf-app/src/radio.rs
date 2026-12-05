//! The radio as the panel sees it: the source (the RSP, with the demo band standing in while it is
//! unavailable), the analyzer, the tuning, and the latest spectrum.

use crate::listen::{ListenConfig, Listener};
use crate::settings::{Agc, Settings, Source};
use sf_dsp::analyzer::{self, AnalyzerConfig, AnalyzerControl, SpectrumFrame};
use sf_dsp::demo::{self, DemoControl};
use sf_dsp::window::WindowKind;
use sf_dsp::{IqBlock, rsp};
use sf_sdrplay::{Model, Rsp, RspConfig, RspState, RspStatus};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::Instant;

pub struct Radio {
    demo: Arc<DemoControl>,
    /// The digital-mode decoders.
    pub modem: crate::modem::Modem,
    /// An IQ recording playing as the source.
    pub playback: Option<crate::playback::IqPlayback>,
    /// An audio recording playing through the speakers.
    pub player: Option<crate::playback::AudioPlayback>,
    pub listener: Listener,
    iq_tx: SyncSender<IqBlock>,
    rsp: Option<Rsp>,
    /// The last configuration sent to the RSP, and when.
    rsp_sent: Option<(RspConfig, Instant)>,
    /// A retune held back so the RSP is retuned at most every RSP_RETUNE_MS while dragging.
    rsp_pending: Option<RspConfig>,
    /// The RSP's state as of the last poll (None while the demo band is chosen).
    pub rsp_status: Option<RspStatus>,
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
    /// `headless`: no audio (screenshots, tests).
    pub fn new(settings: &Settings, headless: bool) -> Self {
        let demo = DemoControl::new(settings.center_hz, settings.sample_rate / settings.decimation as f64);
        let analyzer = AnalyzerControl::new(analyzer_config(settings));
        let (iq_tx, iq_rx) = sync_channel::<IqBlock>(64);
        let (frame_tx, frame_rx) = sync_channel::<SpectrumFrame>(512);
        // The analyzer hands each block of the active source to the receiver.
        let (rx_tx, rx_rx) = sync_channel::<IqBlock>(32);
        // Headless runs are silent, unless a test asks for sound (SUBFLOOR_HEADLESS_AUDIO).
        let play = std::env::var("SUBFLOOR_MUTE").is_err() && (!headless || std::env::var("SUBFLOOR_HEADLESS_AUDIO").is_ok());
        let modem = crate::modem::Modem::spawn();
        let listener = Listener::spawn(ListenConfig::from(settings), rx_rx, play, (modem.input.clone(), modem.on.clone()));
        *demo.digital.lock().unwrap() = Some(demo_messages());
        let threads = vec![demo::spawn(demo.clone(), iq_tx.clone()), analyzer::spawn(analyzer.clone(), iq_rx, frame_tx, Some(rx_tx))];
        let mut radio = Self {
            demo,
            modem,
            playback: None,
            player: None,
            listener,
            iq_tx,
            rsp: None,
            rsp_sent: None,
            rsp_pending: None,
            rsp_status: None,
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
        self.analyzer.set(analyzer_config(s));
        self.modem.set(crate::modem::ModemConfig { mode: s.decoder, dial_hz: s.decoder_dial() });
        let mut lc = ListenConfig::from(s);
        lc.hw = format!("SDRplay {}", self.model().name());
        self.listener.set(lc);
        self.listener.set_digi(s.digi_on.then_some(s.digi_target.as_str()), s.digi_level as f32);
        // While a file plays, the radio is left as it was.
        if self.playback.is_some() {
            self.demo.running.store(false, Ordering::Relaxed);
            return;
        }
        match s.source {
            Source::Rsp => {
                let config = rsp_config(s);
                if self.rsp.is_none() {
                    self.rsp = Some(Rsp::spawn(config.clone(), self.iq_tx.clone()));
                    self.rsp_sent = Some((config, Instant::now()));
                } else {
                    self.send_to_rsp(config);
                }
            }
            Source::Demo => {
                // Dropping it closes the device (on its own thread).
                self.rsp = None;
                self.rsp_sent = None;
                self.rsp_pending = None;
                self.rsp_status = None;
            }
        }
        self.demo.running.store(s.running && !self.rsp_streaming(), Ordering::Relaxed);
    }

    /// Sends a configuration to the RSP. A retune alone (dragging the band, spinning the dial) is
    /// sent at most every RSP_RETUNE_MS: each one goes through the SDRplay service, and a stream
    /// of them only loads the machine. The newest is always sent.
    fn send_to_rsp(&mut self, config: RspConfig) {
        const RSP_RETUNE_MS: u128 = 60;
        let Some(rsp) = &self.rsp else { return };
        if let Some((sent, at)) = &self.rsp_sent {
            if *sent == config {
                self.rsp_pending = None;
                return;
            }
            let only_tuning = RspConfig { center_hz: sent.center_hz, ..config.clone() } == *sent;
            if only_tuning && at.elapsed().as_millis() < RSP_RETUNE_MS {
                self.rsp_pending = Some(config);
                return;
            }
        }
        rsp.apply(config.clone());
        self.rsp_sent = Some((config, Instant::now()));
        self.rsp_pending = None;
    }

    /// Plays an IQ recording as the source. The radio's own source pauses (the RSP stays open).
    pub fn start_playback(&mut self, path: &std::path::Path, fallback_center_hz: f64) -> Result<(), String> {
        let info = sf_record::reader::open_iq(path)?;
        self.playback = None;
        self.playback = Some(crate::playback::IqPlayback::start(info, fallback_center_hz, self.iq_tx.clone())?);
        self.demo.running.store(false, Ordering::Relaxed);
        Ok(())
    }

    /// Back to the radio.
    pub fn stop_playback(&mut self, s: &Settings) {
        self.playback = None;
        self.demo.running.store(s.running && !self.rsp_streaming(), Ordering::Relaxed);
    }

    /// Plays an audio recording; the radio's audio is held meanwhile.
    pub fn play_audio(&mut self, path: &std::path::Path) -> Result<(), String> {
        self.player = None;
        self.player = Some(crate::playback::AudioPlayback::start(path, self.listener.audio())?);
        self.listener.hold.store(true, Ordering::Relaxed);
        Ok(())
    }

    pub fn stop_audio(&mut self) {
        self.player = None;
        self.listener.hold.store(false, Ordering::Relaxed);
    }

    /// The RSP is open and its IQ is what the display shows.
    pub fn rsp_streaming(&self) -> bool {
        self.rsp_status.as_ref().is_some_and(|st| st.state == RspState::Streaming)
    }

    /// The model the panel shows controls for: the RSP's, or an RSP1B for the demo band (which
    /// models one).
    pub fn model(&self) -> Model {
        self.rsp_status.as_ref().and_then(|st| st.info.as_ref().map(|i| i.model)).unwrap_or(Model::Rsp1b)
    }

    /// Front-end gain relative to the demo's nominal (LNA state 3, 40 dB IF gain reduction).
    pub fn gain_db(&self, s: &Settings) -> f64 {
        let table = self.model().lna_attenuation_db(s.center_hz).unwrap_or_else(|| rsp::lna_attenuation_db(s.center_hz));
        let att = table[(s.lna_state as usize).min(table.len() - 1)] as f64;
        let nominal = table[3.min(table.len() - 1)] as f64;
        let gr = if s.agc == Agc::Off { s.if_gain_reduction } else { self.agc_gr };
        -(att - nominal) - (gr - 40.0)
    }

    /// Takes everything the analyzer produced since the last frame.
    pub fn poll(&mut self, s: &Settings) {
        if let Some(pending) = self.rsp_pending.clone() {
            self.send_to_rsp(pending);
        }
        // The RSP's state decides whether the demo band stands in for it.
        let was_streaming = self.rsp_streaming();
        self.rsp_status = self.rsp.as_ref().map(|r| r.status());
        if self.rsp_streaming() != was_streaming {
            self.demo.running.store(s.running && !self.rsp_streaming(), Ordering::Relaxed);
        }
        // Analyse only the source that is on.
        let active = match &self.rsp_status {
            _ if self.playback.is_some() => crate::playback::FILE_STREAM,
            Some(st) if st.state == RspState::Streaming => st.stream,
            _ => 0,
        };
        if self.player.as_ref().is_some_and(|p| p.transport.ended.load(Ordering::Relaxed)) {
            self.stop_audio();
        }
        self.analyzer.active_stream.store(active, Ordering::Relaxed);
        if let Some(st) = &self.rsp_status
            && st.overload
        {
            self.overload_until = Instant::now() + std::time::Duration::from_millis(400);
        }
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

    /// The S-meter: the receiver's channel power, with meter ballistics.
    fn measure_level(&mut self, _f: &SpectrumFrame, _s: &Settings) {
        let db = self.listener.signal_db.get() as f32;
        // Fast attack, slower release.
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
        // The RSP runs its own AGC and reports the gain reduction it chose.
        if self.rsp_streaming() {
            if let Some(gr) = self.rsp_status.as_ref().and_then(|st| st.gr_db).filter(|_| s.agc != Agc::Off) {
                self.agc_gr = gr as f64;
            }
            return;
        }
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
        let rsp = self.rsp_status.as_ref().filter(|st| st.state == RspState::Streaming);
        let samples = rsp.map(|st| st.samples).unwrap_or_else(|| self.demo.generated_samples.load(Ordering::Relaxed));
        match st.last_t {
            Some(t) if now.duration_since(t).as_secs_f64() >= 0.5 => {
                let dt = now.duration_since(t).as_secs_f64();
                st.ffts_per_s = (ffts - st.last_ffts) as f64 / dt;
                // (The count starts again when the source changes.)
                st.samples_per_s = samples.saturating_sub(st.last_samples) as f64 / dt;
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
        st.dropped_samples = rsp.map(|r| r.dropped).unwrap_or_else(|| self.demo.dropped_samples.load(Ordering::Relaxed));
        st.dropped_frames = self.analyzer.dropped_frames.load(Ordering::Relaxed);
        st.source_load = self.demo.load_permille.load(Ordering::Relaxed) as f64 / 1000.0;
    }

    pub fn overloaded(&self) -> bool {
        Instant::now() < self.overload_until
    }

    pub fn shutdown(&mut self) {
        self.rsp = None;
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

/// The settings as the RSP takes them.
fn rsp_config(s: &Settings) -> RspConfig {
    RspConfig {
        running: s.running,
        serial: s.rsp_serial.clone(),
        center_hz: s.center_hz,
        sample_rate: s.sample_rate,
        decimation: s.decimation,
        if_bandwidth_khz: s.if_bandwidth_khz,
        lna_state: s.lna_state,
        gr_db: s.if_gain_reduction.round().clamp(20.0, 59.0) as u32,
        agc_hz: match s.agc {
            Agc::Off => 0,
            Agc::Hz5 => 5,
            Agc::Hz50 => 50,
            Agc::Hz100 => 100,
        },
        agc_setpoint_dbfs: s.agc_setpoint.round() as i32,
        bias_t: s.bias_t,
        fm_notch: s.rf_notch,
        dab_notch: s.dab_notch,
        ppm: s.ppm,
        antenna: s.antenna,
        hdr: s.hdr,
        dc_correction: s.dc_correction,
        iq_correction: s.iq_correction,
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

/// Real FT8 and WSPR messages for the demo band's digital signals, so the decoders have something to
/// read without a radio.
fn demo_messages() -> sf_dsp::demo::Digital {
    let ft8 = [
        "CQ W1AW FN31",
        "CQ DX JA1XYZ PM95",
        "K1ABC G3PLX IO91",
        "G3PLX K1ABC -12",
        "K1ABC G3PLX R-08",
        "G3PLX K1ABC RR73",
        "CQ VK2ABC QF56",
        "OH2XX DL1ABC JO62",
        "CQ PY2XYZ GG66",
        "W9ABC N0XYZ EN52",
        "CQ EA8XYZ IL18",
        "ZL1XY VK3ABC -05",
    ];
    let wspr = [
        ("K1ABC", "FN42", 37),
        ("G4JNT", "IO90", 30),
        ("W1AW", "FN31", 23),
        ("LZ0DLS", "KN12", 10),
        ("JA1XYZ", "PM95", 33),
        ("VK2ABC", "QF56", 37),
    ];
    sf_dsp::demo::Digital {
        ft8: ft8.iter().filter_map(|m| sf_modem::ft8::tones(m).map(|t| t.to_vec())).collect(),
        wspr: wspr.iter().filter_map(|(c, g, p)| sf_modem::wspr::codec::channel_symbols(c, g, *p).map(|s| s.to_vec())).collect(),
    }
}
