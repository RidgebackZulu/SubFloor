//! The modem engine: what to decode in the modem channel's 12 kHz audio.
//!
//! - **Slot modes (FT8, WSPR):** the audio is kept with its UTC time; each slot, once it has passed,
//!   is cut out (sample 0 at the slot boundary) and decoded on a worker thread. A slot with a gap in
//!   its audio (dropped samples, a retune) is skipped, never decoded partially.
//! - **Streaming modes (CW, PSK31):** every half second an averaged spectrum finds the signals in the
//!   passband; each of the strongest (up to `MAX_DECODERS`) gets its own decoder, which follows it with
//!   its own AFC and reports its text under the signal's track number.

use crate::{ModeId, RATE, SignalDecoder, SlotDecode};
use rustfft::FftPlanner;
use rustfft::num_complex::Complex32;
use std::sync::mpsc::{Receiver, Sender, channel};

pub const MAX_DECODERS: usize = 8;
const SPECTRUM_SIZE: usize = 4_096;
const SPECTRUM_EVERY: usize = 6_000;
/// A track is dropped when not seen for this long.
const TRACK_TIMEOUT_S: f64 = 10.0;
/// Audio kept for slot modes: a WSPR slot plus margin.
const KEEP_SECONDS: f64 = 125.0;
/// A jump in the audio's time larger than this is a gap.
const GAP_TOLERANCE_S: f64 = 0.15;

/// What the engine found.
#[derive(Clone, Debug)]
pub enum Output {
    /// The decodes of one slot (possibly none).
    Slot { mode: ModeId, slot_start: f64, decodes: Vec<SlotDecode> },
    /// A slot skipped for a gap in its audio.
    Skipped { mode: ModeId, slot_start: f64 },
    /// New text from a streaming decoder.
    Text { track: u32, frequency_hz: f64, submode: String, text: String },
}

/// A signal followed in the passband.
#[derive(Clone, Debug)]
pub struct Track {
    pub id: u32,
    pub frequency_hz: f64,
    pub snr_db: f32,
    pub last_seen: f64,
    pub decoding: bool,
    pub submode: String,
}

struct Job {
    mode: ModeId,
    slot_start: f64,
    samples: Vec<f32>,
    band: (f64, f64),
}

pub struct Engine {
    mode: Option<ModeId>,
    band: (f64, f64),
    // Slot audio: contiguous, `audio_start` the UTC time of its first sample.
    audio: Vec<f32>,
    audio_start: f64,
    next_slot: Option<f64>,
    jobs: Sender<Job>,
    results: Receiver<Output>,
    // Streaming.
    history: Vec<f32>,
    since_spectrum: usize,
    average: Vec<f32>,
    tracks: Vec<Track>,
    next_id: u32,
    decoders: Vec<(u32, Box<dyn SignalDecoder>)>,
    time: f64,
    planner: FftPlanner<f32>,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    pub fn new() -> Self {
        let (jobs, job_rx) = channel::<Job>();
        let (result_tx, results) = channel::<Output>();
        std::thread::Builder::new()
            .name("sf-slot-decode".into())
            .spawn(move || {
                for job in job_rx {
                    let decodes = decode_slot(&job);
                    if result_tx.send(Output::Slot { mode: job.mode, slot_start: job.slot_start, decodes }).is_err() {
                        return;
                    }
                }
            })
            .expect("slot decoder thread");
        Self {
            mode: None,
            band: (200.0, 3_000.0),
            audio: Vec::new(),
            audio_start: 0.0,
            next_slot: None,
            jobs,
            results,
            history: Vec::new(),
            since_spectrum: 0,
            average: vec![0.0; SPECTRUM_SIZE / 2],
            tracks: Vec::new(),
            next_id: 1,
            decoders: Vec::new(),
            time: 0.0,
            planner: FftPlanner::new(),
        }
    }

    pub fn mode(&self) -> Option<ModeId> {
        self.mode
    }

    /// Changes the mode: everything in progress is dropped.
    pub fn set_mode(&mut self, mode: Option<ModeId>) {
        if mode != self.mode {
            self.mode = mode;
            self.reset();
        }
    }

    /// The box moved (or the mode changed): tracks, decoders and slot audio are dropped.
    pub fn reset(&mut self) {
        self.audio.clear();
        self.next_slot = None;
        self.history.clear();
        self.average.iter_mut().for_each(|v| *v = 0.0);
        self.tracks.clear();
        self.decoders.clear();
        self.since_spectrum = 0;
    }

    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    /// The UTC time of the first sample of the next slot to be decoded, while a slot mode runs.
    pub fn next_slot(&self) -> Option<f64> {
        self.next_slot
    }

    /// Consumes 12 kHz audio whose first sample is at UTC `t0`; appends what was found.
    pub fn process(&mut self, audio: &[f32], t0: f64, out: &mut Vec<Output>) {
        out.extend(self.results.try_iter());
        let Some(mode) = self.mode else { return };
        if audio.is_empty() {
            return;
        }
        self.time = t0 + audio.len() as f64 / RATE;
        if mode.is_slot_mode() {
            self.slot_audio(mode, audio, t0, out);
        } else {
            self.streaming(mode, audio, out);
        }
    }

    fn slot_audio(&mut self, mode: ModeId, audio: &[f32], t0: f64, out: &mut Vec<Output>) {
        let end = self.audio_start + self.audio.len() as f64 / RATE;
        if self.audio.is_empty() || (t0 - end).abs() > GAP_TOLERANCE_S {
            // A gap: start afresh. A slot under way is skipped.
            if let Some(slot) = self.next_slot
                && !self.audio.is_empty()
                && slot < t0
            {
                out.push(Output::Skipped { mode, slot_start: slot });
            }
            self.audio.clear();
            self.audio_start = t0;
            let len = mode.slot_seconds();
            self.next_slot = Some((t0 / len).ceil() * len);
        }
        self.audio.extend_from_slice(audio);
        let len = mode.slot_seconds();
        while let Some(slot) = self.next_slot {
            let end = self.audio_start + self.audio.len() as f64 / RATE;
            if end < slot + len {
                break;
            }
            let from = ((slot - self.audio_start) * RATE).round() as isize;
            let n = (len * RATE).round() as usize;
            if from >= 0 {
                let from = from as usize;
                let samples = self.audio[from..(from + n).min(self.audio.len())].to_vec();
                let _ = self.jobs.send(Job { mode, slot_start: slot, samples, band: self.band });
            } else {
                out.push(Output::Skipped { mode, slot_start: slot });
            }
            self.next_slot = Some(slot + len);
        }
        // Keep at most KEEP_SECONDS.
        let keep = (KEEP_SECONDS * RATE) as usize;
        if self.audio.len() > keep {
            let drop = self.audio.len() - keep;
            self.audio.drain(..drop);
            self.audio_start += drop as f64 / RATE;
        }
    }

    fn streaming(&mut self, mode: ModeId, audio: &[f32], out: &mut Vec<Output>) {
        for (id, d) in self.decoders.iter_mut() {
            let text = d.process(audio);
            if !text.is_empty() {
                out.push(Output::Text { track: *id, frequency_hz: d.frequency_hz(), submode: d.submode(), text });
            }
        }
        self.history.extend_from_slice(audio);
        if self.history.len() > SPECTRUM_SIZE {
            let drop = self.history.len() - SPECTRUM_SIZE;
            self.history.drain(..drop);
        }
        self.since_spectrum += audio.len();
        if self.since_spectrum >= SPECTRUM_EVERY && self.history.len() == SPECTRUM_SIZE {
            self.since_spectrum = 0;
            self.find_signals(mode);
        }
        for t in self.tracks.iter_mut() {
            if let Some((_, d)) = self.decoders.iter().find(|(id, _)| *id == t.id) {
                t.frequency_hz = d.frequency_hz();
                t.submode = d.submode();
            }
        }
    }

    /// An averaged spectrum of the passband; its peaks become tracks, the strongest get decoders.
    fn find_signals(&mut self, mode: ModeId) {
        let n = SPECTRUM_SIZE;
        let fft = self.planner.plan_fft_forward(n);
        let mut buf: Vec<Complex32> = self
            .history
            .iter()
            .enumerate()
            .map(|(i, v)| Complex32::new(v * (0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / n as f32).cos()), 0.0))
            .collect();
        fft.process(&mut buf);
        let first = self.average.iter().all(|v| *v == 0.0);
        for (a, z) in self.average.iter_mut().zip(&buf) {
            let p = z.norm_sqr();
            *a = if first { p } else { *a + (p - *a) * 0.35 };
        }
        let bin_hz = RATE / n as f64;
        let (lo, hi) = ((self.band.0 / bin_hz) as usize, ((self.band.1 / bin_hz) as usize).min(n / 2 - 4));
        let mut band: Vec<f32> = self.average[lo..=hi].to_vec();
        band.sort_by(|a, b| a.total_cmp(b));
        let noise = band[band.len() / 2].max(1e-20);
        // Peaks: local maxima over ±4 bins, this far above the median.
        let (threshold_db, merge_hz) = match mode {
            ModeId::Cw => (10.0f32, 30.0),
            _ => (8.0f32, 40.0),
        };
        let mut peaks: Vec<(f64, f32)> = Vec::new();
        for b in lo + 4..=hi - 4 {
            let p = self.average[b];
            if p < noise * 10f32.powf(threshold_db / 10.0) {
                continue;
            }
            if (1..=4).all(|d| p >= self.average[b - d] && p > self.average[b + d]) {
                let snr = 10.0 * (p / noise).log10();
                // Parabolic interpolation.
                let (l, c, r) = (self.average[b - 1].sqrt(), p.sqrt(), self.average[b + 1].sqrt());
                let den = l - 2.0 * c + r;
                let delta = if den < 0.0 { (0.5 * (l - r) / den).clamp(-0.5, 0.5) } else { 0.0 };
                let hz = (b as f64 + delta as f64) * bin_hz;
                // A PSK31 idle shows two lobes 31 Hz apart: keep the stronger.
                if let Some(other) = peaks.iter_mut().find(|(f, _)| (f - hz).abs() < merge_hz) {
                    if snr > other.1 {
                        *other = ((other.0 + hz) / 2.0, snr);
                    }
                } else {
                    peaks.push((hz, snr));
                }
            }
        }
        // A strong signal's keying sidebands and splatter are not signals: drop peaks with a much
        // stronger one close by.
        let (mask_hz, mask_db) = if mode == ModeId::Cw { (250.0, 12.0) } else { (100.0, 15.0) };
        let all = peaks.clone();
        peaks.retain(|(hz, snr)| !all.iter().any(|(h, s)| (h - hz).abs() < mask_hz && s - snr >= mask_db));
        // Match to tracks.
        for (hz, snr) in peaks {
            match self.tracks.iter_mut().find(|t| (t.frequency_hz - hz).abs() < merge_hz) {
                Some(t) => {
                    t.snr_db = snr;
                    t.last_seen = self.time;
                }
                None => {
                    self.tracks.push(Track {
                        id: self.next_id,
                        frequency_hz: hz,
                        snr_db: snr,
                        last_seen: self.time,
                        decoding: false,
                        submode: String::new(),
                    });
                    self.next_id += 1;
                }
            }
        }
        let now = self.time;
        self.tracks.retain(|t| now - t.last_seen < TRACK_TIMEOUT_S);
        // The strongest tracks get decoders (a decoder keeps its place unless 3 dB weaker).
        let mut order: Vec<usize> = (0..self.tracks.len()).collect();
        let has = |id: u32, d: &[(u32, Box<dyn SignalDecoder>)]| d.iter().any(|(x, _)| *x == id);
        order.sort_by(|&a, &b| {
            let bonus = |t: &Track| t.snr_db + if has(t.id, &self.decoders) { 3.0 } else { 0.0 };
            bonus(&self.tracks[b]).total_cmp(&bonus(&self.tracks[a]))
        });
        let keep: Vec<u32> = order.iter().take(MAX_DECODERS).map(|&i| self.tracks[i].id).collect();
        self.decoders.retain(|(id, _)| keep.contains(id));
        for &i in order.iter().take(MAX_DECODERS) {
            let t = &self.tracks[i];
            if !has(t.id, &self.decoders) {
                let d: Box<dyn SignalDecoder> = match mode {
                    ModeId::Cw => Box::new(crate::cw::CwDecoder::new(t.frequency_hz, RATE)),
                    _ => Box::new(crate::psk31::Psk31Decoder::new(t.frequency_hz, RATE)),
                };
                self.decoders.push((t.id, d));
            }
        }
        for t in self.tracks.iter_mut() {
            t.decoding = keep.contains(&t.id);
        }
    }
}

fn decode_slot(job: &Job) -> Vec<SlotDecode> {
    match job.mode {
        ModeId::Ft8 => crate::ft8::decode(&job.samples, job.band.0, job.band.1)
            .into_iter()
            .map(|d| SlotDecode {
                mode: ModeId::Ft8,
                slot_start: job.slot_start,
                frequency_hz: d.frequency_hz,
                snr_db: d.snr_db,
                time_offset: d.time_offset,
                message: d.message,
            })
            .collect(),
        ModeId::Wspr => crate::wspr::decode(&job.samples, job.band.0, job.band.1)
            .into_iter()
            .map(|d| SlotDecode {
                mode: ModeId::Wspr,
                slot_start: job.slot_start,
                frequency_hz: d.frequency_hz,
                snr_db: d.snr_db,
                time_offset: d.time_offset,
                message: d.message(),
            })
            .collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(engine: &mut Engine, out: &mut Vec<Output>, want: usize) {
        for _ in 0..200 {
            engine.process(&[], 0.0, out);
            if out.iter().filter(|o| matches!(o, Output::Slot { .. })).count() >= want {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }

    #[test]
    fn ft8_slots_are_cut_at_the_boundary_and_decoded() {
        let mut engine = Engine::new();
        engine.set_mode(Some(ModeId::Ft8));
        // Audio from 7 s before a slot boundary to 3 s after the next one, in 100 ms blocks.
        let boundary = 1_800_000_015.0;
        let mut audio = vec![0.0f32; (7.0 * RATE) as usize];
        audio.extend(crate::ft8::audio("CQ W1AW FN31", 1_000.0, RATE, 0.3).unwrap());
        audio.extend(vec![0.0f32; (3.0 * RATE) as usize]);
        let audio = crate::signals::awgn(&audio, -5.0, RATE, 3, Some(0.045));
        let mut out = Vec::new();
        let t0 = boundary - 7.0;
        for (i, block) in audio.chunks(1_200).enumerate() {
            engine.process(block, t0 + i as f64 * 0.1, &mut out);
        }
        wait(&mut engine, &mut out, 1);
        let slots: Vec<_> = out
            .iter()
            .filter_map(|o| if let Output::Slot { slot_start, decodes, .. } = o { Some((*slot_start, decodes.clone())) } else { None })
            .collect();
        assert_eq!(slots.len(), 1, "{out:?}");
        assert_eq!(slots[0].0, boundary);
        assert_eq!(slots[0].1.len(), 1);
        assert_eq!(slots[0].1[0].message, "CQ W1AW FN31");
        // The partial slot before was not decoded; a gap skips the slot under way.
        let mut out = Vec::new();
        engine.process(&vec![0.0; 1_200], boundary + 40.0, &mut out);
        assert!(out.iter().any(|o| matches!(o, Output::Skipped { .. })));
    }

    #[test]
    fn streaming_finds_and_decodes_two_cw_signals() {
        let mut engine = Engine::new();
        engine.set_mode(Some(ModeId::Cw));
        let a = crate::cw::tests::cw_audio("CQ CQ DE W1AW W1AW K", 20.0, 700.0, 0.3, 2.0);
        let b = crate::cw::tests::cw_audio("TEST DE K1ABC K1ABC K", 22.0, 1_300.0, 0.3, 2.5);
        let mut mixed = a.clone();
        mixed.resize(a.len().max(b.len()), 0.0);
        for (m, v) in mixed.iter_mut().zip(&b) {
            *m += v;
        }
        // Repeat, so the decoders that start after the first spectrum still hear whole messages.
        let mut audio = mixed.clone();
        audio.extend(&mixed);
        let audio = crate::signals::awgn(&audio, 10.0, RATE, 5, Some(0.045));
        let mut out = Vec::new();
        for (i, block) in audio.chunks(1_200).enumerate() {
            engine.process(block, i as f64 * 0.1, &mut out);
        }
        let mut text: std::collections::HashMap<u32, (f64, String)> = Default::default();
        for o in &out {
            if let Output::Text { track, frequency_hz, text: t, .. } = o {
                let e = text.entry(*track).or_insert((*frequency_hz, String::new()));
                e.1.push_str(t);
            }
        }
        let near = |hz: f64| text.values().find(|(f, _)| (f - hz).abs() < 30.0).map(|(_, t)| t.clone()).unwrap_or_default();
        assert!(near(700.0).contains("W1AW"), "{text:?}");
        assert!(near(1_300.0).contains("K1ABC"), "{text:?}");
        // Nothing else was decoded (no keying sidebands as signals).
        assert!(text.values().all(|(f, _)| (f - 700.0).abs() < 30.0 || (f - 1_300.0).abs() < 30.0), "{text:?}");
    }
}
