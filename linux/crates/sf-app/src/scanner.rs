//! The scanner: steps through bookmarks (by group) or a frequency range, and stops where the
//! squelch opens.
//!
//! On each channel it listens for a moment (long enough for the receiver's squelch to settle).
//! Where the squelch opens it stays while the signal lasts, then waits the hang time for a reply
//! before moving on. A dwell limit moves on even from a signal that never stops. Channels can be
//! skipped, held, or locked out.

use crate::settings::Mode;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScanSource {
    #[default]
    Bookmarks,
    Range,
}

/// How the scanner scans (kept in the settings).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScanSettings {
    pub source: ScanSource,
    /// Bookmark groups passed over (upper case; "NO GROUP" for those without one).
    pub skip_groups: Vec<String>,
    pub start_hz: f64,
    pub stop_hz: f64,
    pub step_hz: f64,
    /// How long to listen on each channel before moving on, ms.
    pub listen_ms: f64,
    /// How long to wait after a signal ends, s.
    pub hang_s: f64,
    /// The longest stay on one signal, s (0: as long as it lasts).
    pub dwell_s: f64,
    /// Frequencies passed over, Hz.
    pub lockouts: Vec<f64>,
}

impl Default for ScanSettings {
    fn default() -> Self {
        Self {
            source: ScanSource::Bookmarks,
            skip_groups: Vec::new(),
            start_hz: 144_000_000.0,
            stop_hz: 146_000_000.0,
            step_hz: 12_500.0,
            listen_ms: 250.0,
            hang_s: 3.0,
            dwell_s: 0.0,
            lockouts: Vec::new(),
        }
    }
}

impl ScanSettings {
    /// Whether `hz` is locked out (within half a step, or 50 Hz for bookmarks).
    pub fn locked(&self, hz: f64) -> bool {
        let tol = if self.source == ScanSource::Range { self.step_hz * 0.5 } else { 50.0 };
        self.lockouts.iter().any(|l| (l - hz).abs() < tol)
    }
}

/// Seconds on a steady clock (the scanner's timing).
pub fn now() -> f64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64()
}

/// One stop on the way.
#[derive(Clone, Debug, PartialEq)]
pub struct Channel {
    pub hz: f64,
    /// A bookmark's mode and bandwidth (None in a range: the current ones).
    pub mode: Option<(Mode, f64)>,
    pub name: String,
}

/// The most channels a range makes.
pub const MAX_CHANNELS: usize = 200_000;

/// The channels of a range, from `start` to `stop` by `step`.
pub fn range(start: f64, stop: f64, step: f64) -> Vec<Channel> {
    let (lo, hi) = if start <= stop { (start, stop) } else { (stop, start) };
    if step <= 0.0 || hi - lo < 0.0 {
        return Vec::new();
    }
    let n = (((hi - lo) / step).floor() as usize + 1).min(MAX_CHANNELS);
    (0..n).map(|i| Channel { hz: lo + i as f64 * step, mode: None, name: String::new() }).collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    Off,
    /// Tuned to a channel at `since`, listening.
    Listening {
        since: f64,
    },
    /// Stopped on a signal that opened the squelch at `since`.
    Stopped {
        since: f64,
    },
    /// The signal ended at `since`; waiting the hang time for more.
    Hang {
        since: f64,
        stopped: f64,
    },
    /// Held on the channel by hand.
    Held,
}

pub struct Scanner {
    pub state: State,
    pub channels: Vec<Channel>,
    /// Where it is in `channels`.
    pub index: usize,
    /// The frequency it last tuned (a different one means someone else tuned).
    pub tuned_hz: Option<f64>,
    /// A channel to tune, for the window to apply.
    pub pending: Option<Channel>,
    /// Channels visited, and when scanning started, for the rate.
    pub visited: u64,
    pub started: f64,
    /// Extra settling time for the next channel (the radio had to retune), s.
    pub settle_s: f64,
    /// Why it stopped by itself.
    pub note: Option<String>,
}

impl Default for Scanner {
    fn default() -> Self {
        Self::new()
    }
}

impl Scanner {
    pub fn new() -> Self {
        Self {
            state: State::Off,
            channels: Vec::new(),
            index: 0,
            tuned_hz: None,
            pending: None,
            visited: 0,
            started: 0.0,
            settle_s: 0.0,
            note: None,
        }
    }

    pub fn running(&self) -> bool {
        self.state != State::Off
    }

    /// Starts from the channel after `from_hz`.
    pub fn start(&mut self, now: f64, from_hz: f64, cfg: &ScanSettings) {
        self.note = None;
        if self.channels.is_empty() {
            self.note = Some("nothing to scan".into());
            return;
        }
        // The first channel above where the radio is.
        self.index = self.channels.iter().position(|c| c.hz > from_hz + 1.0).unwrap_or(self.channels.len()).wrapping_sub(1);
        if self.index >= self.channels.len() {
            self.index = self.channels.len() - 1;
        }
        self.visited = 0;
        self.started = now;
        self.state = State::Listening { since: now };
        self.advance(now, cfg);
    }

    pub fn stop(&mut self, why: Option<&str>) {
        self.state = State::Off;
        self.pending = None;
        self.tuned_hz = None;
        self.note = why.map(String::from);
    }

    /// Moves on to the next channel that is not locked out.
    pub fn advance(&mut self, now: f64, cfg: &ScanSettings) {
        let n = self.channels.len();
        if n == 0 {
            self.stop(Some("nothing to scan"));
            return;
        }
        for k in 1..=n {
            let i = (self.index + k) % n;
            if !cfg.locked(self.channels[i].hz) {
                self.index = i;
                let c = self.channels[i].clone();
                self.tuned_hz = Some(c.hz);
                self.pending = Some(c);
                self.visited += 1;
                self.state = State::Listening { since: now };
                return;
            }
        }
        self.stop(Some("every channel is locked out"));
    }

    /// Holds on the channel, or lets it go on.
    pub fn hold(&mut self, now: f64) {
        self.state = match self.state {
            State::Off => State::Off,
            State::Held => State::Hang { since: now, stopped: now },
            _ => State::Held,
        };
    }

    /// Locks out the channel it is on, and moves on.
    pub fn lockout(&mut self, now: f64, cfg: &mut ScanSettings) {
        if let Some(c) = self.channels.get(self.index) {
            if !cfg.locked(c.hz) {
                cfg.lockouts.push(c.hz);
            }
            self.advance(now, cfg);
        }
    }

    /// One step of the scanner: `open` is the squelch now.
    pub fn tick(&mut self, now: f64, open: bool, cfg: &ScanSettings) {
        match self.state {
            State::Off | State::Held => {}
            State::Listening { since } => {
                if now - since < cfg.listen_ms / 1000.0 + self.settle_s {
                    return;
                }
                self.settle_s = 0.0;
                if open {
                    self.state = State::Stopped { since: now };
                } else {
                    self.advance(now, cfg);
                }
            }
            State::Stopped { since } => {
                if cfg.dwell_s > 0.0 && now - since >= cfg.dwell_s {
                    self.advance(now, cfg);
                } else if !open {
                    self.state = State::Hang { since: now, stopped: since };
                }
            }
            State::Hang { since, stopped } => {
                if open {
                    self.state = State::Stopped { since: stopped };
                } else if now - since >= cfg.hang_s {
                    self.advance(now, cfg);
                }
            }
        }
    }

    /// Channels a second since starting.
    pub fn rate(&self, now: f64) -> f64 {
        let t = now - self.started;
        if t > 0.5 { self.visited as f64 / t } else { 0.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> ScanSettings {
        ScanSettings { source: ScanSource::Range, step_hz: 10_000.0, listen_ms: 200.0, hang_s: 2.0, ..Default::default() }
    }

    fn scanner(n: usize) -> Scanner {
        let mut s = Scanner::new();
        s.channels = range(1_000_000.0, 1_000_000.0 + (n - 1) as f64 * 10_000.0, 10_000.0);
        s
    }

    #[test]
    fn ranges() {
        let r = range(7_000_000.0, 7_030_000.0, 10_000.0);
        assert_eq!(r.iter().map(|c| c.hz).collect::<Vec<_>>(), vec![7_000_000.0, 7_010_000.0, 7_020_000.0, 7_030_000.0]);
        assert_eq!(range(2.0, 1.0, 1.0).len(), 2);
        assert!(range(1.0, 2.0, 0.0).is_empty());
        assert_eq!(range(0.0, 1e12, 1.0).len(), MAX_CHANNELS);
    }

    #[test]
    fn hops_until_the_squelch_opens_then_hangs() {
        let c = cfg();
        let mut s = scanner(4);
        s.start(0.0, 1_005_000.0, &c);
        assert_eq!(s.pending.take().unwrap().hz, 1_010_000.0);
        s.tick(0.1, false, &c); // still listening
        assert!(s.pending.is_none());
        s.tick(0.25, false, &c);
        assert_eq!(s.pending.take().unwrap().hz, 1_020_000.0);
        s.tick(0.5, true, &c);
        assert!(matches!(s.state, State::Stopped { .. }));
        s.tick(5.0, true, &c);
        assert!(matches!(s.state, State::Stopped { .. }), "stays while the signal lasts");
        s.tick(5.1, false, &c);
        assert!(matches!(s.state, State::Hang { .. }));
        s.tick(6.0, true, &c);
        assert!(matches!(s.state, State::Stopped { .. }), "a reply in the hang time holds it");
        s.tick(6.1, false, &c);
        s.tick(8.2, false, &c);
        assert_eq!(s.pending.take().unwrap().hz, 1_030_000.0, "then moves on");
        s.tick(8.5, false, &c);
        assert_eq!(s.pending.take().unwrap().hz, 1_000_000.0, "and wraps round");
    }

    #[test]
    fn dwell_lockout_and_hold() {
        let mut c = cfg();
        c.dwell_s = 10.0;
        let mut s = scanner(3);
        s.start(0.0, 0.0, &c);
        assert_eq!(s.pending.take().unwrap().hz, 1_000_000.0);
        s.tick(0.3, true, &c);
        s.tick(10.4, true, &c);
        assert_eq!(s.pending.take().unwrap().hz, 1_010_000.0, "the dwell limit moves on");
        s.lockout(11.0, &mut c);
        assert_eq!(c.lockouts, vec![1_010_000.0]);
        assert_eq!(s.pending.take().unwrap().hz, 1_020_000.0);
        s.tick(11.3, false, &c);
        assert_eq!(s.pending.take().unwrap().hz, 1_000_000.0, "the locked channel is passed over");
        s.hold(11.4);
        s.tick(30.0, false, &c);
        assert!(s.pending.is_none() && s.state == State::Held);
        s.hold(30.0);
        s.tick(32.1, false, &c);
        assert_eq!(s.pending.take().unwrap().hz, 1_020_000.0);
        c.lockouts = vec![1_000_000.0, 1_010_000.0, 1_020_000.0];
        s.advance(33.0, &c);
        assert!(!s.running());
        assert_eq!(s.note.as_deref(), Some("every channel is locked out"));
    }

    #[test]
    fn retuning_settles_longer() {
        let c = cfg();
        let mut s = scanner(3);
        s.start(0.0, 0.0, &c);
        s.settle_s = 0.3;
        s.tick(0.3, false, &c);
        assert!(s.pending.take().is_some(), "the first tune");
        s.tick(0.45, false, &c);
        assert!(matches!(s.state, State::Listening { .. }));
    }
}
