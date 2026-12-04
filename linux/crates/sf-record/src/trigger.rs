//! Auto-recording: turns the squelch gate's open/shut history into recordings (a port of the Mac
//! app's AutoRecordTrigger). Pure: it sees only the recorder's frame count and whether the gate was
//! open over each block, so the receiver thread can drive it and tests can replay it.

use serde::{Deserialize, Serialize};

/// When the squelch starts and ends a recording.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoTiming {
    /// Seconds of open squelch (within bridged gaps) before a recording starts.
    pub start_after: f64,
    /// Seconds the squelch must stay shut before the recording ends.
    pub stop_after: f64,
    /// A gap up to this long keeps its real audio, so pauses sound as they did on air. A longer one
    /// keeps the tail after the last word and the lead before the next, and is silent in between.
    pub keep_gaps_up_to: f64,
}

impl Default for AutoTiming {
    fn default() -> Self {
        Self { start_after: 2.0, stop_after: 30.0, keep_gaps_up_to: 8.0 }
    }
}

impl AutoTiming {
    /// A gap this short does not break a run: speech has syllable gaps.
    pub const BRIDGE: f64 = 1.5;
    /// Audio kept from before the run began, so the first word is not clipped.
    pub const LEAD: f64 = 0.5;
    /// Audio kept after the last open frame, so the last word is not clipped.
    pub const TAIL: f64 = 2.0;
    /// How long a silenced stretch fades out and back in.
    pub const FADE: f64 = 0.01;
    pub const STOP_CHOICES: [f64; 11] = [5.0, 10.0, 15.0, 30.0, 45.0, 60.0, 90.0, 120.0, 180.0, 300.0, 600.0];
    pub const KEEP_CHOICES: [f64; 9] = [1.0, 2.0, 3.0, 5.0, 8.0, 10.0, 15.0, 20.0, 30.0];

    /// History the recorder must keep behind its head for this timing.
    pub fn holdback_s(&self) -> f64 {
        self.stop_after + self.start_after + Self::BRIDGE + Self::LEAD
    }

    /// In range, and on the offered choices.
    pub fn normalized(self) -> Self {
        let nearest =
            |v: f64, choices: &[f64]| *choices.iter().min_by(|a, b| (*a - v).abs().total_cmp(&(*b - v).abs())).unwrap_or(&choices[0]);
        Self {
            start_after: if self.start_after.is_finite() { self.start_after.clamp(0.5, 10.0) } else { 2.0 },
            stop_after: nearest(self.stop_after, &Self::STOP_CHOICES),
            keep_gaps_up_to: nearest(self.keep_gaps_up_to, &Self::KEEP_CHOICES),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The file's first frame.
    Start { at: u64 },
    /// The writer may write frames before this one.
    Commit { through: u64 },
    /// The file ends before this frame.
    Stop { at: u64 },
    /// Part of a long gap, not yet committed, to write silent. The first piece fades out at its
    /// start; the last, sent when the squelch reopens, fades back in just after its end.
    Silence { from: u64, to: u64, fade_out: bool, fade_in: bool },
    /// Gate activity that never reached Start after: where it began and how long it lasted.
    Pop { at: u64, frames: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Idle,
    Run,
    Recording,
}

#[derive(Clone, Debug)]
pub struct AutoTrigger {
    pub timing: AutoTiming,
    rate: f64,
    phase: Phase,
    last_head: Option<u64>,
    run_start: u64,
    open_frames: u64,
    last_open_end: u64,
    committed: u64,
    silenced_through: Option<u64>,
}

impl AutoTrigger {
    pub fn new(rate: f64, timing: AutoTiming) -> Self {
        Self {
            timing,
            rate,
            phase: Phase::Idle,
            last_head: None,
            run_start: 0,
            open_frames: 0,
            last_open_end: 0,
            committed: 0,
            silenced_through: None,
        }
    }

    pub fn is_recording(&self) -> bool {
        self.phase == Phase::Recording
    }

    fn frames(&self, s: f64) -> u64 {
        (s * self.rate).round() as u64
    }

    /// `head`: the recorder's frame count after this block; `open`: the gate over the frames since
    /// the last call.
    pub fn advance(&mut self, head: u64, open: bool, events: &mut Vec<Event>) {
        let Some(previous) = self.last_head else {
            // Frames before auto was on don't count.
            self.last_head = Some(head);
            return;
        };
        if head < previous {
            // The recorder was rebuilt.
            self.reset();
            self.last_head = Some(head);
            return;
        }
        self.last_head = Some(head);
        if head == previous {
            return;
        }
        if open {
            if self.phase == Phase::Idle {
                self.phase = Phase::Run;
                self.run_start = previous;
                self.open_frames = 0;
            }
            self.last_open_end = head;
            if self.phase == Phase::Run {
                self.open_frames += head - previous;
            }
        }
        match self.phase {
            Phase::Idle => {}
            Phase::Run => {
                if self.open_frames >= self.frames(self.timing.start_after) {
                    self.phase = Phase::Recording;
                    events.push(Event::Start { at: self.run_start.saturating_sub(self.frames(AutoTiming::LEAD)) });
                    self.committed = head;
                    events.push(Event::Commit { through: head });
                } else if !open && head - self.last_open_end > self.frames(AutoTiming::BRIDGE) {
                    events.push(Event::Pop { at: self.run_start, frames: self.last_open_end - self.run_start });
                    self.phase = Phase::Idle;
                }
            }
            Phase::Recording => {
                if open {
                    if let Some(done) = self.silenced_through.take() {
                        // Reopened after a long gap: the rest of it up to the lead, then fade back in.
                        let to = previous.saturating_sub(self.frames(AutoTiming::LEAD)).max(done);
                        events.push(Event::Silence { from: done, to, fade_out: false, fade_in: true });
                    }
                } else if head - self.last_open_end > self.frames(self.timing.keep_gaps_up_to) {
                    // A long gap: silenced as it goes, keeping the tail after the last word and a lead's
                    // worth at the head for the next one.
                    let from = self.silenced_through.unwrap_or(self.last_open_end + self.frames(AutoTiming::TAIL));
                    let to = head.saturating_sub(self.frames(AutoTiming::LEAD));
                    let least = if self.silenced_through.is_none() { self.frames(AutoTiming::FADE) } else { 1 };
                    if to >= from + least {
                        events.push(Event::Silence { from, to, fade_out: self.silenced_through.is_none(), fade_in: false });
                        self.silenced_through = Some(to);
                    }
                }
                let through = head.min(self.last_open_end + self.frames(AutoTiming::TAIL));
                if through > self.committed {
                    self.committed = through;
                    events.push(Event::Commit { through });
                }
                if head - self.last_open_end >= self.frames(self.timing.stop_after) {
                    events.push(Event::Stop { at: through });
                    self.reset();
                }
            }
        }
    }

    /// A retune, the squelch or auto turned off: ends a recording after its tail, and drops an
    /// undecided run (it was cut, not judged, so it is no pop).
    pub fn cut(&mut self, events: &mut Vec<Event>) {
        if self.phase == Phase::Recording
            && let Some(head) = self.last_head
        {
            events.push(Event::Stop { at: head.min(self.last_open_end + self.frames(AutoTiming::TAIL)) });
        }
        self.reset();
    }

    fn reset(&mut self) {
        self.silenced_through = None;
        self.phase = Phase::Idle;
        self.open_frames = 0;
        self.committed = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f64 = 1000.0;

    /// Feeds 100 ms blocks: `pattern` says whether each block's gate was open.
    fn run(t: &mut AutoTrigger, pattern: &[bool]) -> Vec<(u64, Event)> {
        let mut out = Vec::new();
        let mut head = 0;
        let mut events = Vec::new();
        t.advance(head, false, &mut events);
        for &open in pattern {
            head += 100;
            events.clear();
            t.advance(head, open, &mut events);
            out.extend(events.drain(..).map(|e| (head, e)));
        }
        out
    }

    fn blocks(open: bool, seconds: f64) -> Vec<bool> {
        vec![open; (seconds * 10.0).round() as usize]
    }

    #[test]
    fn a_short_burst_is_a_pop() {
        let mut t = AutoTrigger::new(RATE, AutoTiming::default());
        let p = [blocks(false, 1.0), blocks(true, 0.5), blocks(false, 3.0)].concat();
        let ev = run(&mut t, &p);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].1, Event::Pop { at: 1000, frames: 500 });
    }

    #[test]
    fn speech_records_with_lead_and_tail_and_stops_after_the_quiet() {
        let timing = AutoTiming { start_after: 2.0, stop_after: 10.0, keep_gaps_up_to: 8.0 };
        let mut t = AutoTrigger::new(RATE, timing);
        // 3 s of talk with a 1 s syllable gap (bridged), then 12 s quiet.
        let p = [blocks(false, 5.0), blocks(true, 1.5), blocks(false, 1.0), blocks(true, 1.5), blocks(false, 12.0)].concat();
        let ev = run(&mut t, &p);
        let starts: Vec<_> = ev.iter().filter(|(_, e)| matches!(e, Event::Start { .. })).collect();
        assert_eq!(starts.len(), 1);
        // The run began at 5 s; the file starts the lead (0.5 s) before.
        assert_eq!(starts[0].1, Event::Start { at: 4500 });
        let stop = ev.iter().find_map(|(h, e)| if let Event::Stop { at } = e { Some((*h, *at)) } else { None }).unwrap();
        // Last open frame at 9 s: the tail (2 s) keeps through 11 s; stopped 10 s after the last word.
        assert_eq!(stop, (19_000, 11_000));
        assert!(!t.is_recording());
        // Commits never pass the stop.
        assert!(ev.iter().all(|(_, e)| !matches!(e, Event::Commit { through } if *through > 11_000)));
    }

    #[test]
    fn long_gaps_are_silenced_and_fade_back_in() {
        let timing = AutoTiming { start_after: 1.0, stop_after: 60.0, keep_gaps_up_to: 3.0 };
        let mut t = AutoTrigger::new(RATE, timing);
        let p = [blocks(true, 2.0), blocks(false, 10.0), blocks(true, 1.0)].concat();
        let ev = run(&mut t, &p);
        let silences: Vec<_> = ev.iter().filter_map(|(_, e)| if let Event::Silence { .. } = e { Some(e.clone()) } else { None }).collect();
        assert!(silences.len() >= 2);
        // Starts after the tail (2 s after the last word at 2 s), fading out.
        assert!(matches!(silences[0], Event::Silence { from: 4000, fade_out: true, fade_in: false, .. }));
        // The pieces follow on from each other.
        for w in silences.windows(2) {
            if let (Event::Silence { to, .. }, Event::Silence { from, .. }) = (&w[0], &w[1]) {
                assert_eq!(to, from);
            }
        }
        // The last fades in, ending the lead before the reopening (at 12 s).
        assert!(matches!(silences.last().unwrap(), Event::Silence { to: 11_500, fade_in: true, .. }));
    }

    #[test]
    fn cutting_ends_a_recording_after_its_tail() {
        let mut t = AutoTrigger::new(RATE, AutoTiming { start_after: 1.0, ..Default::default() });
        run(&mut t, &blocks(true, 2.0));
        assert!(t.is_recording());
        let mut ev = Vec::new();
        t.cut(&mut ev);
        assert_eq!(ev, [Event::Stop { at: 2000 }]);
        assert_eq!(AutoTiming { stop_after: 33.0, keep_gaps_up_to: 7.0, start_after: 50.0 }.normalized().stop_after, 30.0);
    }
}
