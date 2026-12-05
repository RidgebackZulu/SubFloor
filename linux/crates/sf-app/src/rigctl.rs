//! Remote control: a `rigctld`-compatible TCP server (Hamlib's network protocol, port 4532), so
//! WSJT-X, fldigi, JS8Call and logging programs can read and set the frequency and the mode. In
//! those programs choose the rig "Hamlib NET rigctl" with the address 127.0.0.1:4532, and PTT
//! "None" (SubFloor receives only).
//!
//! The server answers from a copy of the radio's state the window publishes each frame; what a
//! client sets is queued for the window to apply, and copied into that state at once so the next
//! read already sees it.

use crate::settings::Mode;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const DEFAULT_PORT: u16 = 4532;

/// What clients can read.
#[derive(Clone, Debug, PartialEq)]
pub struct RigState {
    pub freq_hz: f64,
    pub mode: Mode,
    pub passband_hz: f64,
    /// The signal, dB over S9.
    pub strength_db: f64,
    /// The volume, 0–1.
    pub af: f64,
    /// The name a client last set the mode by (PKTUSB for USB, say), reported back to it while the
    /// mode is unchanged, so it does not keep setting it.
    pub alias: Option<(Mode, String)>,
}

impl Default for RigState {
    fn default() -> Self {
        Self { freq_hz: 14_074_000.0, mode: Mode::Usb, passband_hz: 2_700.0, strength_db: -54.0, af: 0.5, alias: None }
    }
}

/// What clients ask the radio to do.
#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::enum_variant_names)]
pub enum RigCommand {
    SetFreq(f64),
    /// The mode, and the passband (None: the mode's default).
    SetMode(Mode, Option<f64>),
    SetVolume(f64),
}

/// The server's state for the panel.
#[derive(Clone, Debug, Default)]
pub struct ServerStatus {
    pub listening: Option<String>,
    pub clients: usize,
    pub error: Option<String>,
}

pub struct RigServer {
    state: Arc<Mutex<RigState>>,
    commands: Receiver<RigCommand>,
    clients: Arc<AtomicUsize>,
    status: Arc<Mutex<ServerStatus>>,
    quit: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    pub port: u16,
    pub any: bool,
}

impl RigServer {
    /// Listens on `port`, on the loopback interface (or every interface with `any`).
    pub fn start(port: u16, any: bool, state: RigState) -> Self {
        let state = Arc::new(Mutex::new(state));
        let (tx, commands) = channel();
        let clients = Arc::new(AtomicUsize::new(0));
        let status = Arc::new(Mutex::new(ServerStatus::default()));
        let quit = Arc::new(AtomicBool::new(false));
        let addr = if any { format!("0.0.0.0:{port}") } else { format!("127.0.0.1:{port}") };
        let (st, cl, sta, q) = (state.clone(), clients.clone(), status.clone(), quit.clone());
        let thread =
            std::thread::Builder::new().name("sf-rigctl".into()).spawn(move || serve(&addr, st, tx, cl, sta, q)).expect("rigctl thread");
        Self { state, commands, clients, status, quit, thread: Some(thread), port, any }
    }

    /// The radio as it is now. The alias a client set survives while the mode is unchanged.
    pub fn publish(&self, mut now: RigState) {
        let mut s = self.state.lock().unwrap();
        now.alias = s.alias.take().filter(|(m, _)| *m == now.mode);
        *s = now;
    }

    /// What clients asked for since the last call.
    pub fn commands(&self) -> Vec<RigCommand> {
        self.commands.try_iter().collect()
    }

    pub fn status(&self) -> ServerStatus {
        let mut s = self.status.lock().unwrap().clone();
        s.clients = self.clients.load(Ordering::Relaxed);
        s
    }
}

impl Drop for RigServer {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn serve(
    addr: &str,
    state: Arc<Mutex<RigState>>,
    tx: Sender<RigCommand>,
    clients: Arc<AtomicUsize>,
    status: Arc<Mutex<ServerStatus>>,
    quit: Arc<AtomicBool>,
) {
    let listener = match TcpListener::bind(addr) {
        Ok(l) => l,
        Err(e) => {
            let why = if e.kind() == std::io::ErrorKind::AddrInUse {
                format!("{addr} is in use (is rigctld or another program running?)")
            } else {
                format!("cannot listen on {addr}: {e}")
            };
            eprintln!("subfloor: rigctl: {why}");
            status.lock().unwrap().error = Some(why);
            return;
        }
    };
    let _ = listener.set_nonblocking(true);
    status.lock().unwrap().listening = Some(addr.to_string());
    eprintln!("subfloor: rigctl: listening on {addr}");
    let mut handlers = Vec::new();
    while !quit.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, peer)) => {
                let (st, t, cl, q) = (state.clone(), tx.clone(), clients.clone(), quit.clone());
                cl.fetch_add(1, Ordering::Relaxed);
                eprintln!("subfloor: rigctl: {peer} connected");
                handlers.push(std::thread::spawn(move || {
                    client(stream, &st, &t, &q);
                    cl.fetch_sub(1, Ordering::Relaxed);
                    eprintln!("subfloor: rigctl: {peer} left");
                }));
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
        handlers.retain(|h| !h.is_finished());
    }
    for h in handlers {
        let _ = h.join();
    }
}

fn client(stream: TcpStream, state: &Mutex<RigState>, tx: &Sender<RigCommand>, quit: &AtomicBool) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let _ = stream.set_nodelay(true);
    let Ok(mut out) = stream.try_clone() else { return };
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    while !quit.load(Ordering::Relaxed) {
        match reader.read_line(&mut line) {
            Ok(0) => return,
            Ok(_) => {
                let mut cmds = Vec::new();
                let (reply, close) = {
                    let mut s = state.lock().unwrap();
                    respond(line.trim_end_matches(['\r', '\n']), &mut s, &mut cmds)
                };
                for c in cmds {
                    let _ = tx.send(c);
                }
                if out.write_all(reply.as_bytes()).is_err() || close {
                    return;
                }
                line.clear();
            }
            // A timeout keeps what was read so far in `line`; read on.
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => return,
        }
    }
}

// MARK: The protocol

/// Hamlib's error codes.
const RIG_OK: i32 = 0;
const RIG_EINVAL: i32 = -1;
const RIG_ENIMPL: i32 = -4;
const RIG_ENAVAIL: i32 = -11;

/// Hamlib's mode bits.
mod bits {
    pub const AM: u64 = 1;
    pub const CW: u64 = 1 << 1;
    pub const USB: u64 = 1 << 2;
    pub const LSB: u64 = 1 << 3;
    pub const FM: u64 = 1 << 5;
    pub const WFM: u64 = 1 << 6;
    pub const CWR: u64 = 1 << 7;
    pub const AMS: u64 = 1 << 9;
    pub const PKTLSB: u64 = 1 << 10;
    pub const PKTUSB: u64 = 1 << 11;
    pub const PKTFM: u64 = 1 << 12;
    pub const SAM: u64 = 1 << 16;
    pub const ALL: u64 = AM | CW | USB | LSB | FM | WFM | CWR | AMS | PKTLSB | PKTUSB | PKTFM | SAM;
}

/// The level bits: AF, SQL and STRENGTH.
const LEVEL_AF: u64 = 1 << 3;
const LEVEL_SQL: u64 = 1 << 5;
const LEVEL_STRENGTH: u64 = 1 << 30;

fn mode_name(m: Mode) -> &'static str {
    match m {
        Mode::Am => "AM",
        Mode::Sam => "SAM",
        Mode::Nfm => "FM",
        Mode::Wfm => "WFM",
        Mode::Usb => "USB",
        Mode::Lsb => "LSB",
        Mode::Cw => "CW",
    }
}

fn parse_mode(name: &str) -> Option<Mode> {
    Some(match name.to_ascii_uppercase().as_str() {
        "AM" => Mode::Am,
        "SAM" | "AMS" | "SAH" | "SAL" => Mode::Sam,
        "FM" | "FMN" | "PKTFM" | "PKTFMN" => Mode::Nfm,
        "WFM" => Mode::Wfm,
        "USB" | "PKTUSB" | "ECSSUSB" => Mode::Usb,
        "LSB" | "PKTLSB" | "ECSSLSB" => Mode::Lsb,
        "CW" | "CWR" => Mode::Cw,
        _ => return None,
    })
}

/// What a command is called, short and long.
fn command(word: &str) -> Option<(char, &'static str)> {
    const NAMES: [(char, &str); 22] = [
        ('f', "get_freq"),
        ('F', "set_freq"),
        ('m', "get_mode"),
        ('M', "set_mode"),
        ('v', "get_vfo"),
        ('V', "set_vfo"),
        ('t', "get_ptt"),
        ('T', "set_ptt"),
        ('s', "get_split_vfo"),
        ('S', "set_split_vfo"),
        ('i', "get_split_freq"),
        ('I', "set_split_freq"),
        ('x', "get_split_mode"),
        ('X', "set_split_mode"),
        ('l', "get_level"),
        ('L', "set_level"),
        ('j', "get_rit"),
        ('J', "set_rit"),
        ('z', "get_xit"),
        ('Z', "set_xit"),
        ('_', "get_info"),
        ('q', "quit"),
    ];
    if let Some(long) = word.strip_prefix('\\') {
        if let Some(n) = NAMES.iter().find(|(_, l)| *l == long) {
            return Some(*n);
        }
        // Long-only commands: their own names, with no short form.
        const LONG: [&str; 9] = [
            "dump_state",
            "chk_vfo",
            "get_powerstat",
            "set_powerstat",
            "dump_caps",
            "get_lock_mode",
            "set_lock_mode",
            "get_vfo_info",
            "get_rig_info",
        ];
        return LONG.iter().find(|l| **l == long).map(|l| ('\\', *l));
    }
    let mut chars = word.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    if c == 'Q' {
        return Some(('q', "quit"));
    }
    NAMES.iter().find(|(s, _)| *s == c).copied()
}

/// Answers one line. Returns the reply, and whether to close the connection.
pub fn respond(line: &str, s: &mut RigState, cmds: &mut Vec<RigCommand>) -> (String, bool) {
    let line = line.trim();
    if line.is_empty() {
        return (String::new(), false);
    }
    // Extended responses: "+f" answers with names and a closing RPRT.
    let (extended, line) = match line.strip_prefix('+') {
        Some(rest) => (true, rest.trim_start()),
        None => (false, line),
    };
    let mut words = line.split_whitespace();
    let first = words.next().unwrap_or("");
    let mut args: Vec<&str> = words.collect();
    let Some((short, name)) = command(first) else {
        return (rprt(RIG_ENIMPL), false);
    };
    // A client in VFO mode names the VFO first: it is ignored (there is one).
    if args.first().is_some_and(|a| is_vfo(a)) && !matches!(short, 'V' | 'S') {
        args.remove(0);
    }
    let mut values: Vec<(&str, String)> = Vec::new();
    let code = match (short, name) {
        ('f', _) => {
            values.push(("Frequency", format!("{:.0}", s.freq_hz)));
            RIG_OK
        }
        ('F', _) => match args.first().and_then(|a| a.parse::<f64>().ok()) {
            Some(hz) if hz > 0.0 => {
                s.freq_hz = hz;
                cmds.push(RigCommand::SetFreq(hz));
                RIG_OK
            }
            _ => RIG_EINVAL,
        },
        ('m', _) | ('x', _) => {
            let name = s.alias.as_ref().filter(|(m, _)| *m == s.mode).map(|(_, n)| n.clone()).unwrap_or_else(|| mode_name(s.mode).into());
            values.push(("Mode", name));
            values.push(("Passband", format!("{:.0}", s.passband_hz)));
            RIG_OK
        }
        ('M', _) => match args.first().and_then(|a| parse_mode(a)) {
            Some(mode) => {
                let pb = args.get(1).and_then(|a| a.parse::<f64>().ok()).unwrap_or(0.0);
                let (lo, hi) = mode.bandwidth_range();
                let passband = if pb > 0.0 {
                    Some(pb.clamp(lo, hi))
                } else if pb < 0.0 && mode == s.mode {
                    Some(s.passband_hz)
                } else {
                    None
                };
                s.mode = mode;
                s.passband_hz = passband.unwrap_or(mode.default_bandwidth());
                s.alias = Some((mode, args[0].to_ascii_uppercase()));
                cmds.push(RigCommand::SetMode(mode, passband));
                RIG_OK
            }
            None => RIG_EINVAL,
        },
        ('v', _) => {
            values.push(("VFO", "VFOA".into()));
            RIG_OK
        }
        ('V', _) | ('S', _) | ('X', _) | ('J', _) | ('Z', _) => RIG_OK,
        ('I', _) => RIG_ENAVAIL,
        ('t', _) => {
            values.push(("PTT", "0".into()));
            RIG_OK
        }
        // Receive only: PTT off is fine, on is not available.
        ('T', _) => {
            if args.first().is_some_and(|a| *a != "0") {
                RIG_ENAVAIL
            } else {
                RIG_OK
            }
        }
        ('s', _) => {
            values.push(("Split", "0".into()));
            values.push(("TX VFO", "VFOA".into()));
            RIG_OK
        }
        ('i', _) => {
            values.push(("TX Frequency", format!("{:.0}", s.freq_hz)));
            RIG_OK
        }
        ('j', _) => {
            values.push(("RIT", "0".into()));
            RIG_OK
        }
        ('z', _) => {
            values.push(("XIT", "0".into()));
            RIG_OK
        }
        ('l', _) => match args.first().map(|a| a.to_ascii_uppercase()).as_deref() {
            Some("STRENGTH") => {
                values.push(("", format!("{:.0}", s.strength_db)));
                RIG_OK
            }
            Some("AF") => {
                values.push(("", format!("{:.6}", s.af)));
                RIG_OK
            }
            Some("?") => {
                values.push(("", "AF SQL STRENGTH".into()));
                RIG_OK
            }
            _ => RIG_ENAVAIL,
        },
        ('L', _) => match (args.first().map(|a| a.to_ascii_uppercase()).as_deref(), args.get(1).and_then(|a| a.parse::<f64>().ok())) {
            (Some("AF"), Some(v)) => {
                s.af = v.clamp(0.0, 1.0);
                cmds.push(RigCommand::SetVolume(s.af));
                RIG_OK
            }
            _ => RIG_ENAVAIL,
        },
        ('_', _) => {
            values.push(("Info", "SubFloor".into()));
            RIG_OK
        }
        ('q', _) => return (String::new(), true),
        (_, "dump_state") => return (dump_state(), false),
        (_, "chk_vfo") => {
            return (if extended { "chk_vfo:\nCHKVFO: 0\nRPRT 0\n".into() } else { "0\n".into() }, false);
        }
        (_, "get_powerstat") => {
            values.push(("Power Status", "1".into()));
            RIG_OK
        }
        (_, "set_powerstat") | (_, "set_lock_mode") => RIG_OK,
        (_, "get_lock_mode") => {
            values.push(("Locked", "0".into()));
            RIG_OK
        }
        (_, "dump_caps") => {
            values.push((
                "Caps",
                "Model name: SubFloor\nMfg name: SubFloor\nCan get Frequency: Y\nCan set Frequency: Y\nCan get Mode: Y\nCan set Mode: Y"
                    .into(),
            ));
            RIG_OK
        }
        _ => RIG_ENAVAIL,
    };
    let reply = if extended {
        let mut r = format!("{name}:{}\n", if args.is_empty() { String::new() } else { format!(" {}", args.join(" ")) });
        for (k, v) in &values {
            if k.is_empty() {
                r.push_str(&format!("{v}\n"));
            } else {
                r.push_str(&format!("{k}: {v}\n"));
            }
        }
        r.push_str(&rprt(code));
        r
    } else if code != RIG_OK || values.is_empty() {
        rprt(code)
    } else {
        values.iter().map(|(_, v)| format!("{v}\n")).collect()
    };
    (reply, false)
}

fn is_vfo(a: &str) -> bool {
    matches!(a, "VFOA" | "VFOB" | "VFOC" | "currVFO" | "VFO" | "MEM" | "Main" | "Sub" | "TX" | "RX")
}

fn rprt(code: i32) -> String {
    format!("RPRT {code}\n")
}

/// The capabilities Hamlib's network backend reads when it connects (protocol 0).
fn dump_state() -> String {
    let modes = bits::ALL;
    let ssb = bits::USB | bits::LSB | bits::PKTUSB | bits::PKTLSB;
    let am = bits::AM | bits::AMS | bits::SAM;
    let cw = bits::CW | bits::CWR;
    let fm = bits::FM | bits::PKTFM;
    let mut s = String::new();
    s.push_str("0\n"); // protocol version
    s.push_str("2\n"); // the model: Hamlib's NET rigctl
    s.push_str("2\n"); // ITU region
    // Receive: 1 kHz to 2 GHz, every mode. No transmit.
    s.push_str(&format!("1000.000000 2000000000.000000 0x{modes:x} -1 -1 0x10000003 0x3\n"));
    s.push_str("0 0 0 0 0 0 0\n");
    s.push_str("0 0 0 0 0 0 0\n");
    // Tuning steps.
    for step in [1, 10, 100, 1000, 5000, 10000, 100000] {
        s.push_str(&format!("0x{modes:x} {step}\n"));
    }
    s.push_str("0 0\n");
    // Filters: normal, narrow, wide for each mode.
    for (m, widths) in [
        (ssb, [2700, 1800, 3600]),
        (cw, [500, 200, 1000]),
        (am, [8000, 5000, 12000]),
        (fm, [12500, 6000, 25000]),
        (bits::WFM, [180000, 100000, 250000]),
    ] {
        for w in widths {
            s.push_str(&format!("0x{m:x} {w}\n"));
        }
    }
    s.push_str("0 0\n");
    s.push_str("0\n0\n0\n0\n"); // max RIT, XIT, IF shift; announces
    s.push_str("\n\n"); // preamps, attenuators
    s.push_str("0x0\n0x0\n"); // functions: get, set
    s.push_str(&format!("0x{:x}\n", LEVEL_AF | LEVEL_SQL | LEVEL_STRENGTH)); // levels: get
    s.push_str(&format!("0x{:x}\n", LEVEL_AF)); // levels: set
    s.push_str("0x0\n0x0\n"); // parameters: get, set
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(line: &str, s: &mut RigState) -> (String, Vec<RigCommand>) {
        let mut cmds = Vec::new();
        let (r, _) = respond(line, s, &mut cmds);
        (r, cmds)
    }

    #[test]
    fn reads_and_sets_the_frequency() {
        let mut s = RigState::default();
        assert_eq!(ask("f", &mut s).0, "14074000\n");
        let (r, c) = ask("F 7074000", &mut s);
        assert_eq!(r, "RPRT 0\n");
        assert_eq!(c, vec![RigCommand::SetFreq(7_074_000.0)]);
        assert_eq!(ask("\\get_freq", &mut s).0, "7074000\n");
        assert_eq!(ask("F VFOA 7075000", &mut s).0, "RPRT 0\n");
        assert_eq!(ask("+f", &mut s).0, "get_freq:\nFrequency: 7075000\nRPRT 0\n");
        assert_eq!(ask("F nonsense", &mut s).0, "RPRT -1\n");
    }

    #[test]
    fn modes_and_their_aliases() {
        let mut s = RigState::default();
        assert_eq!(ask("m", &mut s).0, "USB\n2700\n");
        // WSJT-X sets PKTUSB, and must read it back while the mode stays USB.
        let (_, c) = ask("M PKTUSB 0", &mut s);
        assert_eq!(c, vec![RigCommand::SetMode(Mode::Usb, None)]);
        assert_eq!(ask("m", &mut s).0, "PKTUSB\n2700\n");
        let (_, c) = ask("\\set_mode CW 300", &mut s);
        assert_eq!(c, vec![RigCommand::SetMode(Mode::Cw, Some(300.0))]);
        assert_eq!(ask("m", &mut s).0, "CW\n300\n");
        assert_eq!(ask("M FM -1", &mut s).0, "RPRT 0\n");
        assert_eq!(ask("m", &mut s).0, "FM\n12500\n");
        assert_eq!(ask("M BOGUS 0", &mut s).0, "RPRT -1\n");
    }

    #[test]
    fn receive_only() {
        let mut s = RigState::default();
        assert_eq!(ask("t", &mut s).0, "0\n");
        assert_eq!(ask("T 0", &mut s).0, "RPRT 0\n");
        assert_eq!(ask("T 1", &mut s).0, "RPRT -11\n");
        assert_eq!(ask("s", &mut s).0, "0\nVFOA\n");
        assert_eq!(ask("v", &mut s).0, "VFOA\n");
        assert_eq!(ask("\\chk_vfo", &mut s).0, "0\n");
        assert_eq!(ask("l STRENGTH", &mut s).0, "-54\n");
        assert_eq!(ask("w FA;", &mut s).0, "RPRT -4\n");
        assert!(respond("q", &mut s, &mut Vec::new()).1);
    }

    #[test]
    fn dump_state_is_what_hamlib_reads() {
        let d = dump_state();
        let lines: Vec<&str> = d.lines().collect();
        assert_eq!(&lines[..3], ["0", "2", "2"]);
        // Ranges end with a line of seven zeros; steps and filters with "0 0".
        assert_eq!(lines.iter().filter(|l| **l == "0 0 0 0 0 0 0").count(), 2);
        assert_eq!(lines.iter().filter(|l| **l == "0 0").count(), 2);
        assert_eq!(lines.last(), Some(&"0x0"));
    }

    #[test]
    fn serves_over_tcp() {
        let port = 45_000 + (std::process::id() % 1000) as u16;
        let server = RigServer::start(port, false, RigState::default());
        let mut stream = None;
        for _ in 0..50 {
            if let Ok(s) = TcpStream::connect(("127.0.0.1", port)) {
                stream = Some(s);
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let stream = stream.expect("connects");
        let mut w = stream.try_clone().unwrap();
        let mut r = BufReader::new(stream);
        let mut line = String::new();
        w.write_all(b"F 10136000\nf\n").unwrap();
        r.read_line(&mut line).unwrap();
        assert_eq!(line, "RPRT 0\n");
        line.clear();
        r.read_line(&mut line).unwrap();
        assert_eq!(line, "10136000\n");
        assert_eq!(server.commands(), vec![RigCommand::SetFreq(10_136_000.0)]);
        assert_eq!(server.status().clients, 1);
    }
}
