//! One recorded stream (audio or IQ) with a rolling pre-roll.
//!
//! The receiver thread pushes every block, always: samples are converted to the file's sample
//! format and kept in a ring sized for the pre-roll (and, for auto-recording, the holdback). A
//! manual start reaches back into that history, so the file begins up to the pre-roll before the
//! click. A writer thread drains sessions to files in chunks, checkpoints them every 2 s, and starts
//! a new part near WAV's 4 GB limit. An IQ recording starts a new file when the radio is retuned
//! (its pre-roll never reaches back past a retune).

use crate::flac::FlacWriter;
use crate::ring::Ring;
use crate::sigmf::SigmfWriter;
use crate::wav::{Auxi, WavWriter};
use crate::{FileFormat, SampleFormat, Sink, StreamKind};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// What the radio was doing: the file is named and tagged after it.
#[derive(Clone, Debug, PartialEq)]
pub struct Context {
    /// IQ: the capture's centre. Audio: the frequency tuned.
    pub center_hz: f64,
    /// "USB", "IQ"…
    pub label: String,
    /// The receiver, for SigMF ("SDRplay RSP1B").
    pub hw: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Setup {
    pub kind: StreamKind,
    pub rate: f64,
    pub file_format: FileFormat,
    pub sample_format: SampleFormat,
    pub pre_roll_s: f64,
    /// History kept beyond the pre-roll, for auto-recording to commit late.
    pub holdback_s: f64,
    /// The most memory the ring may take.
    pub memory_limit: u64,
    pub folder: PathBuf,
}

impl Setup {
    fn channels(&self) -> usize {
        self.kind.channels()
    }

    fn frame_bytes(&self) -> usize {
        self.channels() * self.sample_format.bytes()
    }

    /// The ring's frames: pre-roll, holdback and a margin for the writer to trail by (2 s or 10 % of
    /// the pre-roll), within the memory limit.
    fn ring_frames(&self) -> u64 {
        let margin = (self.pre_roll_s * 0.1).max(2.0);
        let want = ((self.pre_roll_s + self.holdback_s + margin) * self.rate).ceil() as u64;
        want.min(self.memory_limit / self.frame_bytes() as u64).max(self.rate as u64)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub recording: bool,
    pub auto: bool,
    pub path: Option<PathBuf>,
    /// The current file's length so far.
    pub seconds: f64,
    pub bytes: u64,
    pub error: Option<String>,
    /// History a manual start would reach back right now.
    pub pre_roll_s: f64,
    /// The last file finished.
    pub last: Option<PathBuf>,
    /// Frames the writer fell too far behind to keep (a disk too slow).
    pub lost_frames: u64,
}

struct Session {
    id: u64,
    read: u64,
    /// Auto: the writer may write only frames before this.
    commit: Option<u64>,
    /// The file ends before this frame.
    stop: Option<u64>,
    auto: bool,
    context: Context,
    start_unix: f64,
}

struct State {
    setup: Setup,
    pending_setup: Option<Setup>,
    ring: Ring,
    context: Option<Context>,
    /// The frame the current context began at: an IQ pre-roll does not reach past it.
    context_start: u64,
    /// The time of the newest frame.
    head_unix: f64,
    sessions: VecDeque<Session>,
    next_id: u64,
    status: Status,
    scratch: Vec<u8>,
    quit: bool,
}

impl State {
    fn time_of(&self, frame: u64) -> f64 {
        self.head_unix - (self.ring.head().saturating_sub(frame)) as f64 / self.setup.rate
    }

    /// The session still taking frames (no stop set), if any.
    fn open_session(&mut self) -> Option<&mut Session> {
        self.sessions.iter_mut().rev().find(|s| s.stop.is_none())
    }

    fn begin(&mut self, from: u64, auto: bool) {
        let Some(context) = self.context.clone() else { return };
        let id = self.next_id;
        self.next_id += 1;
        let start_unix = self.time_of(from);
        self.sessions.push_back(Session { id, read: from, commit: auto.then_some(from), stop: None, auto, context, start_unix });
        self.status.error = None;
    }
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

pub struct Recorder {
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Recorder {
    pub fn new(setup: Setup) -> Self {
        let ring = Ring::new(setup.ring_frames(), setup.frame_bytes());
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                setup,
                pending_setup: None,
                ring,
                context: None,
                context_start: 0,
                head_unix: crate::time::now(),
                sessions: VecDeque::new(),
                next_id: 1,
                status: Status::default(),
                scratch: Vec::new(),
                quit: false,
            }),
            wake: Condvar::new(),
        });
        let s = shared.clone();
        let thread = std::thread::Builder::new().name("sf-recorder".into()).spawn(move || writer(s)).expect("recorder thread");
        Self { shared, thread: Some(thread) }
    }

    /// Changes formats, pre-roll or rate. While recording, it takes effect once the recording ends.
    pub fn configure(&self, setup: Setup) {
        let mut st = self.shared.state.lock().unwrap();
        if st.setup == setup && st.pending_setup.is_none() {
            return;
        }
        if st.sessions.is_empty() {
            apply_setup(&mut st, setup);
        } else {
            st.pending_setup = Some(setup);
        }
    }

    /// Adds samples (interleaved for IQ, ±1). The receiver calls this with every block.
    pub fn push(&self, samples: &[f32], context: &Context) {
        let mut st = self.shared.state.lock().unwrap();
        if st.sessions.is_empty()
            && let Some(setup) = st.pending_setup.take()
        {
            apply_setup(&mut st, setup);
        }
        let head = st.ring.head();
        if st.context.as_ref() != Some(context) {
            let retuned = st.context.as_ref().is_some_and(|c| c.center_hz != context.center_hz);
            st.context = Some(context.clone());
            if st.setup.kind == StreamKind::Iq && retuned {
                // A new capture: a new file from here, and no pre-roll from before.
                st.context_start = head;
                let mut resume = None;
                if let Some(s) = st.open_session() {
                    s.stop = Some(head);
                    resume = Some(s.auto);
                }
                if let Some(auto) = resume {
                    st.begin(head, auto);
                }
            }
        }
        let mut scratch = std::mem::take(&mut st.scratch);
        scratch.clear();
        let format = st.setup.sample_format;
        format.encode(samples, &mut scratch);
        st.ring.push(&scratch);
        st.scratch = scratch;
        st.head_unix = crate::time::now();
        drop(st);
        self.shared.wake.notify_one();
    }

    /// The recorder's frame count: what auto-recording counts in.
    pub fn head(&self) -> u64 {
        self.shared.state.lock().unwrap().ring.head()
    }

    /// Starts recording, from up to the pre-roll back. Ignored while recording.
    pub fn start(&self) {
        let mut st = self.shared.state.lock().unwrap();
        if st.open_session().is_some() {
            return;
        }
        let head = st.ring.head();
        let back = (st.setup.pre_roll_s * st.setup.rate) as u64;
        let from = head.saturating_sub(back).max(st.ring.oldest()).max(st.context_start);
        st.begin(from, false);
    }

    /// Ends the recording at the newest frame.
    pub fn stop(&self) {
        let mut st = self.shared.state.lock().unwrap();
        let head = st.ring.head();
        if let Some(s) = st.open_session() {
            s.stop = Some(head);
            s.commit = None;
        }
        drop(st);
        self.shared.wake.notify_one();
    }

    /// Carries out an auto-recording event.
    pub fn auto(&self, event: &crate::Event) {
        use crate::Event::*;
        let mut st = self.shared.state.lock().unwrap();
        match *event {
            Start { at } => {
                if st.open_session().is_none() {
                    let from = at.max(st.ring.oldest()).max(st.context_start);
                    st.begin(from, true);
                }
            }
            Commit { through } => {
                if let Some(s) = st.open_session().filter(|s| s.auto) {
                    s.commit = Some(s.commit.unwrap_or(0).max(through));
                }
            }
            Stop { at } => {
                if let Some(s) = st.open_session().filter(|s| s.auto) {
                    let at = at.max(s.read);
                    s.stop = Some(at);
                    s.commit = None;
                }
            }
            Silence { from, to, fade_out, fade_in } => {
                let Some(committed) = st.open_session().filter(|s| s.auto).and_then(|s| s.commit) else { return };
                let rate = st.setup.rate;
                let fade = ((rate * crate::AutoTiming::FADE) as u64).max(1);
                let format = st.setup.sample_format;
                let gain = |f: u64| -> f32 {
                    if f >= to {
                        ((f - to + 1) as f32 / (fade + 1) as f32).min(1.0)
                    } else if fade_out && f - from < fade {
                        (1.0 - (f - from + 1) as f32 / fade as f32).max(0.0)
                    } else {
                        0.0
                    }
                };
                // Only frames not yet committed: the writer may be reading the ones below.
                let end = if fade_in { to + fade } else { to };
                st.ring.edit(from.max(committed), end, |f, bytes| format.scale(bytes, gain(f)));
            }
            Pop { .. } => {}
        }
        drop(st);
        self.shared.wake.notify_one();
    }

    pub fn status(&self) -> Status {
        let st = self.shared.state.lock().unwrap();
        let mut s = st.status.clone();
        s.recording = !st.sessions.is_empty();
        s.auto = st.sessions.iter().any(|x| x.auto);
        let head = st.ring.head();
        let held = head.saturating_sub(st.ring.oldest().max(st.context_start));
        s.pre_roll_s = (held as f64 / st.setup.rate).min(st.setup.pre_roll_s);
        s
    }

    /// Ends any recording and waits (up to `timeout`) for its file to be complete.
    pub fn finish(&self, timeout: Duration) {
        self.stop();
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline && !self.shared.state.lock().unwrap().sessions.is_empty() {
            self.shared.wake.notify_one();
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        {
            let mut st = self.shared.state.lock().unwrap();
            st.quit = true;
            let head = st.ring.head();
            for s in st.sessions.iter_mut() {
                if s.stop.is_none() {
                    s.stop = Some(head);
                    s.commit = None;
                }
            }
        }
        self.shared.wake.notify_one();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn apply_setup(st: &mut State, setup: Setup) {
    let same_ring =
        st.setup.frame_bytes() == setup.frame_bytes() && st.setup.ring_frames() == setup.ring_frames() && st.setup.rate == setup.rate;
    if !same_ring {
        st.ring = Ring::new(setup.ring_frames(), setup.frame_bytes());
        st.context_start = 0;
    }
    st.setup = setup;
}

/// A piece of work for the writer, taken under the lock.
struct Job {
    id: u64,
    bytes: Vec<u8>,
    done: bool,
    context: Context,
    start_unix: f64,
    setup: Setup,
}

struct OpenFile {
    id: u64,
    sink: Box<dyn Sink>,
    path: PathBuf,
    part: u32,
    frames: u64,
    checkpointed: Instant,
}

fn writer(shared: Arc<Shared>) {
    let mut open: Option<OpenFile> = None;
    let mut buf = Vec::new();
    loop {
        // MARK: Take the next piece under the lock.
        let job = {
            let mut st = shared.state.lock().unwrap();
            loop {
                let ready = match st.sessions.front() {
                    Some(s) => {
                        let mut end = st.ring.head();
                        if let Some(c) = s.commit {
                            end = end.min(c);
                        }
                        if let Some(x) = s.stop {
                            end = end.min(x);
                        }
                        end > s.read || s.stop.is_some_and(|x| s.read >= x)
                    }
                    None => false,
                };
                if ready {
                    break;
                }
                if st.quit && st.sessions.is_empty() {
                    if let Some(f) = open.take() {
                        finish(&shared, f);
                    }
                    return;
                }
                // Keep the open file safe on disk while waiting.
                if let Some(f) = &mut open
                    && f.checkpointed.elapsed() > Duration::from_secs(2)
                {
                    let _ = f.sink.checkpoint();
                    f.checkpointed = Instant::now();
                }
                st = shared.wake.wait_timeout(st, Duration::from_millis(250)).unwrap().0;
            }
            let fb = st.setup.frame_bytes() as u64;
            let oldest = st.ring.oldest();
            let head = st.ring.head();
            let setup = st.setup.clone();
            let mut lost = 0;
            let (id, from, n, done, context, start_unix) = {
                let s = st.sessions.front_mut().expect("a session");
                if s.read < oldest {
                    lost = oldest - s.read;
                    s.read = oldest;
                }
                let mut end = head;
                if let Some(c) = s.commit {
                    end = end.min(c);
                }
                if let Some(x) = s.stop {
                    end = end.min(x);
                }
                let n = end.saturating_sub(s.read).min((1 << 20) / fb);
                let from = s.read;
                s.read += n;
                let done = s.stop.is_some_and(|x| s.read >= x);
                (s.id, from, n, done, s.context.clone(), s.start_unix)
            };
            st.status.lost_frames += lost;
            buf.clear();
            st.ring.copy(from, n, &mut buf);
            Job { id, bytes: std::mem::take(&mut buf), done, context, start_unix, setup }
        };

        // MARK: Write it, outside the lock.
        if open.as_ref().is_some_and(|f| f.id != job.id)
            && let Some(f) = open.take()
        {
            finish(&shared, f);
        }
        if open.is_none() && !job.bytes.is_empty() {
            match open_file(&job.setup, &job.context, job.start_unix, 1) {
                Ok((sink, path)) => {
                    let mut st = shared.state.lock().unwrap();
                    st.status.path = Some(path.clone());
                    st.status.bytes = 0;
                    st.status.seconds = 0.0;
                    open = Some(OpenFile { id: job.id, sink, path, part: 1, frames: 0, checkpointed: Instant::now() });
                }
                Err(e) => {
                    shared.state.lock().unwrap().status.error = Some(format!("could not record: {e}"));
                }
            }
        }
        if let Some(f) = &mut open {
            let fb = job.setup.frame_bytes() as u64;
            // A WAV nears its 4 GB limit: carry on in a new part.
            if let Some(limit) = job.setup.file_format.data_limit()
                && f.sink.data_bytes() + job.bytes.len() as u64 > limit
            {
                let part = f.part + 1;
                let start = job.start_unix + f.frames as f64 / job.setup.rate;
                if let Some(old) = open.take() {
                    let frames = old.frames;
                    finish(&shared, old);
                    if let Ok((sink, path)) = open_file(&job.setup, &job.context, start, part) {
                        open = Some(OpenFile { id: job.id, sink, path, part, frames, checkpointed: Instant::now() });
                    }
                }
            }
            if let Some(f) = &mut open {
                match f.sink.write(&job.bytes) {
                    Ok(()) => {
                        f.frames += job.bytes.len() as u64 / fb;
                        let mut st = shared.state.lock().unwrap();
                        st.status.bytes = f.sink.data_bytes();
                        st.status.seconds = f.frames as f64 / job.setup.rate;
                    }
                    Err(e) => shared.state.lock().unwrap().status.error = Some(format!("recording stopped: {e}")),
                }
                if f.checkpointed.elapsed() > Duration::from_secs(2) {
                    let _ = f.sink.checkpoint();
                    f.checkpointed = Instant::now();
                }
            }
        }
        buf = job.bytes;
        if job.done {
            if let Some(f) = open.take() {
                finish(&shared, f);
            }
            // Only now is the recording over: its file is complete.
            let mut st = shared.state.lock().unwrap();
            if st.sessions.front().is_some_and(|s| s.id == job.id) {
                st.sessions.pop_front();
            }
        }
    }
}

fn finish(shared: &Shared, mut f: OpenFile) {
    let result = f.sink.finish();
    let mut st = shared.state.lock().unwrap();
    if let Err(e) = result {
        st.status.error = Some(format!("{}: {e}", f.path.display()));
    }
    st.status.last = Some(f.path);
    st.status.path = None;
}

fn open_file(setup: &Setup, context: &Context, start_unix: f64, part: u32) -> std::io::Result<(Box<dyn Sink>, PathBuf)> {
    std::fs::create_dir_all(&setup.folder)?;
    let mut base = crate::names::base(start_unix, context.center_hz, &context.label);
    if part > 1 {
        base = format!("{base}_part{part}");
    }
    let path = crate::names::unique(&setup.folder, &base, setup.file_format.extension());
    let rate = setup.rate.round() as u32;
    let channels = setup.channels();
    let sink: Box<dyn Sink> = match setup.file_format {
        FileFormat::Wav => {
            let auxi = (setup.kind == StreamKind::Iq).then_some(Auxi { center_hz: context.center_hz, start_unix });
            Box::new(WavWriter::create(&path, rate, channels as u16, setup.sample_format, auxi)?)
        }
        FileFormat::Flac => {
            let tags = [
                ("TITLE", base.clone()),
                ("COMMENT", format!("{:.4} MHz {}, recorded by SubFloor", context.center_hz / 1e6, context.label)),
                ("DATE", crate::time::utc(start_unix).iso()),
                ("ENCODER", "SubFloor".into()),
            ];
            Box::new(FlacWriter::create(&path, rate, channels, setup.sample_format, &tags)?)
        }
        FileFormat::Sigmf => {
            Box::new(SigmfWriter::create(&path, setup.rate, setup.sample_format, context.center_hz, start_unix, &context.hw)?)
        }
    };
    Ok((sink, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sf-rec-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn setup(kind: StreamKind, format: FileFormat, sample: SampleFormat, folder: PathBuf) -> Setup {
        Setup {
            kind,
            rate: 1000.0,
            file_format: format,
            sample_format: sample,
            pre_roll_s: 5.0,
            holdback_s: 0.0,
            memory_limit: 1 << 30,
            folder,
        }
    }

    fn ctx(f: f64) -> Context {
        Context { center_hz: f, label: "USB".into(), hw: "test".into() }
    }

    fn wav_frames(path: &std::path::Path) -> Vec<i16> {
        let b = std::fs::read(path).unwrap();
        let at = b.windows(4).position(|w| w == b"data").unwrap();
        let len = u32::from_le_bytes(b[at + 4..at + 8].try_into().unwrap()) as usize;
        b[at + 8..at + 8 + len].chunks(2).map(|c| i16::from_le_bytes([c[0], c[1]])).collect()
    }

    /// Value k/32767 for frame k: the file's samples say which frames it holds.
    fn ramp(from: u64, n: u64) -> Vec<f32> {
        (from..from + n).map(|k| (k % 30_000) as f32 / 32_767.0).collect()
    }

    #[test]
    fn a_manual_recording_reaches_back_by_the_pre_roll() {
        let d = dir("manual");
        let r = Recorder::new(setup(StreamKind::Audio, FileFormat::Wav, SampleFormat::Int16, d.clone()));
        for b in 0..100 {
            r.push(&ramp(b * 100, 100), &ctx(14_074_000.0));
        }
        assert!((r.status().pre_roll_s - 5.0).abs() < 1e-9);
        r.start(); // at frame 10 000: reaches back to 5 000
        for b in 100..120 {
            r.push(&ramp(b * 100, 100), &ctx(14_074_000.0));
        }
        r.finish(Duration::from_secs(5));
        let st = r.status();
        assert!(!st.recording);
        let path = st.last.unwrap();
        assert!(path.file_name().unwrap().to_string_lossy().ends_with("_14074000Hz_USB.wav"));
        let s = wav_frames(&path);
        assert_eq!(s.len(), 7000);
        assert_eq!(s[0], 5000);
        assert_eq!(*s.last().unwrap(), 11_999);
    }

    #[test]
    fn iq_starts_a_new_file_on_a_retune_without_pre_roll_from_before() {
        let d = dir("iq");
        let mut s = setup(StreamKind::Iq, FileFormat::Wav, SampleFormat::Int16, d.clone());
        s.pre_roll_s = 3.0;
        let r = Recorder::new(s);
        let iq = |n: usize| vec![0.25f32; n * 2];
        for _ in 0..50 {
            r.push(&iq(100), &ctx(7.0e6));
        }
        r.start();
        for _ in 0..10 {
            r.push(&iq(100), &ctx(7.0e6));
        }
        for _ in 0..10 {
            r.push(&iq(100), &ctx(7.1e6));
        }
        r.finish(Duration::from_secs(5));
        let mut files: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.path()).collect();
        files.sort();
        assert_eq!(files.len(), 2, "{files:?}");
        // 3 s pre-roll + 1 s, then the 1 s after the retune (stereo frames).
        let lens: Vec<usize> = files.iter().map(|p| wav_frames(p).len() / 2).collect();
        assert!(lens.contains(&4000) && lens.contains(&1000), "{lens:?}");
        assert!(files.iter().any(|p| p.to_string_lossy().contains("7100000Hz")));
        // The auxi chunk carries the centre frequency, as SDR software reads it.
        let b = std::fs::read(files.iter().find(|p| p.to_string_lossy().contains("7100000Hz")).unwrap()).unwrap();
        let at = b.windows(4).position(|w| w == b"auxi").unwrap() + 8;
        assert_eq!(u32::from_le_bytes(b[at + 32..at + 36].try_into().unwrap()), 7_100_000);
    }

    #[test]
    fn auto_events_record_what_the_trigger_decides() {
        use crate::{AutoTiming, AutoTrigger};
        let d = dir("auto");
        let mut s = setup(StreamKind::Audio, FileFormat::Flac, SampleFormat::Int16, d.clone());
        let timing = AutoTiming { start_after: 1.0, stop_after: 5.0, keep_gaps_up_to: 2.0 };
        s.holdback_s = timing.holdback_s();
        let r = Recorder::new(s);
        let mut t = AutoTrigger::new(1000.0, timing);
        let mut events = Vec::new();
        // 2 s quiet, 2 s open, 4 s quiet (silenced after the tail), 1 s open, 6 s quiet.
        let pattern: Vec<bool> = [vec![false; 20], vec![true; 20], vec![false; 40], vec![true; 10], vec![false; 60]].concat();
        t.advance(r.head(), false, &mut events);
        for (i, &open) in pattern.iter().enumerate() {
            r.push(&vec![0.5; 100], &ctx(145.5e6));
            events.clear();
            t.advance(r.head(), open, &mut events);
            for e in &events {
                r.auto(e);
            }
            let _ = i;
        }
        r.finish(Duration::from_secs(5));
        let path = r.status().last.expect("a file");
        let mut reader = claxon::FlacReader::open(&path).unwrap();
        let samples: Vec<i32> = reader.samples().map(|s| s.unwrap()).collect();
        // From the lead before the first opening (1.5 s) to the tail after the last (9 s + 2 s).
        assert_eq!(samples.len(), 11_000 - 1_500);
        // The long gap is silent in its middle; the audio around it is kept.
        let at = |sec: f64| samples[((sec - 1.5) * 1000.0) as usize];
        assert_eq!(at(3.0), 16_384);
        assert_eq!(at(7.0), 0);
        assert_eq!(at(9.5), 16_384);
    }
}
