//! SubFloor's RSP code against a mock SDRplay library (tests/mock_sdrplay.c, built here with the
//! real header). Skipped where the header or a C compiler is missing.

use sf_dsp::IqBlock;
use sf_sdrplay::{Model, Rsp, RspConfig, RspState};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, sync_channel};
use std::time::{Duration, Instant};

fn build_mock() -> Option<PathBuf> {
    if !std::path::Path::new("/usr/local/include/sdrplay_api.h").exists() {
        eprintln!("skipped: the SDRplay API header is not installed");
        return None;
    }
    let dir = std::env::temp_dir().join(format!("sf-mock-sdrplay-{}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    let lib = dir.join("libsdrplay_api.so.3");
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/mock_sdrplay.c");
    let ok = std::process::Command::new("cc")
        .args(["-shared", "-fPIC", "-O2", "-I/usr/local/include", "-o"])
        .arg(&lib)
        .arg(&src)
        .args(["-lm", "-lpthread"])
        .status()
        .ok()?
        .success();
    ok.then_some(lib)
}

fn wait_for(rsp: &Rsp, what: impl Fn(&RspState) -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if what(&rsp.status().state) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// The tone's frequency in a block, from the mean phase step between samples.
fn tone_offset(b: &IqBlock) -> f64 {
    let mut acc = sf_dsp::C32::new(0.0, 0.0);
    for w in b.samples.windows(2) {
        acc += w[1] * w[0].conj();
    }
    acc.arg() as f64 * b.rate_hz / (2.0 * std::f64::consts::PI)
}

fn drain(rx: &Receiver<IqBlock>, for_ms: u64) -> Vec<IqBlock> {
    let end = Instant::now() + Duration::from_millis(for_ms);
    let mut out = Vec::new();
    while Instant::now() < end {
        if let Ok(b) = rx.recv_timeout(Duration::from_millis(20)) {
            out.push(b);
        }
    }
    out
}

#[test]
fn streams_retunes_and_reports_through_the_mock() {
    let Some(lib) = build_mock() else { return };
    // SAFETY: set before any thread of this test reads it (the test runs alone in its process).
    unsafe {
        std::env::set_var("SUBFLOOR_SDRPLAY_LIB", &lib);
        std::env::set_var("MOCK_SDRPLAY_OVERLOAD", "1");
    }
    let (tx, rx) = sync_channel::<IqBlock>(4096);
    let config = RspConfig { center_hz: 14.1e6, sample_rate: 2e6, ..Default::default() };
    let rsp = Rsp::spawn(config.clone(), tx);
    assert!(wait_for(&rsp, |s| *s == RspState::Streaming), "never streamed: {:?}", rsp.status().state);
    let st = rsp.status();
    let info = st.info.clone().expect("device info");
    assert_eq!(info.model, Model::Rsp1b);
    assert_eq!(info.serial, "MOCK0001");

    // 10 ms blocks at 2 MS/s, tagged 14.1 MHz, carrying the 14.2 MHz tone at +100 kHz.
    let blocks = drain(&rx, 400);
    assert!(blocks.len() >= 20, "only {} blocks", blocks.len());
    for b in &blocks[1..] {
        assert_eq!(b.center_hz, 14.1e6);
        assert_eq!(b.rate_hz, 2e6);
        assert!((tone_offset(b) - 100e3).abs() < 50.0, "tone at {}", tone_offset(b));
    }
    assert!(blocks.iter().all(|b| b.samples.len() <= 20_000));
    let st = rsp.status();
    assert!(st.gain_db.is_some(), "no gain report");
    assert!(st.overload, "the overload event was not seen");

    // Retune: every block is tagged with the frequency its samples were taken at.
    rsp.apply(RspConfig { center_hz: 14.15e6, ..config.clone() });
    let blocks = drain(&rx, 500);
    let mut switched = false;
    for b in &blocks {
        let expected = 14.2e6 - b.center_hz;
        assert!((tone_offset(b) - expected).abs() < 50.0, "block tagged {} holds a tone at {:+}", b.center_hz, tone_offset(b));
        switched |= b.center_hz == 14.15e6;
    }
    assert!(switched, "the retune never reached the blocks");

    // Gain: a new IF gain reduction is reported back.
    rsp.apply(RspConfig { center_hz: 14.15e6, gr_db: 30, lna_state: 0, ..config.clone() });
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(rsp.status().gr_db, Some(30));

    // Switched off: the stream stops; on again: it resumes.
    rsp.apply(RspConfig { running: false, ..config.clone() });
    assert!(wait_for(&rsp, |s| *s == RspState::Idle));
    let _ = drain(&rx, 100);
    assert!(drain(&rx, 200).is_empty(), "still streaming while off");
    rsp.apply(config);
    assert!(wait_for(&rsp, |s| *s == RspState::Streaming));
    assert!(!drain(&rx, 200).is_empty());
    drop(rsp);

    // No RSP plugged in: unavailable, with the reason; plugged in later: found within seconds.
    unsafe { std::env::set_var("MOCK_SDRPLAY_NO_DEVICE", "1") };
    let (tx, rx) = sync_channel::<IqBlock>(4096);
    let rsp = Rsp::spawn(RspConfig::default(), tx);
    assert!(wait_for(&rsp, |s| matches!(s, RspState::Unavailable { reason, .. } if reason == "No RSP found")));
    unsafe { std::env::remove_var("MOCK_SDRPLAY_NO_DEVICE") };
    assert!(wait_for(&rsp, |s| *s == RspState::Streaming), "not picked up after plugging in");
    assert!(!drain(&rx, 200).is_empty());
    drop(rsp);

    // No service: says so.
    unsafe { std::env::set_var("MOCK_SDRPLAY_NO_SERVICE", "1") };
    let (tx, _rx) = sync_channel::<IqBlock>(16);
    let rsp = Rsp::spawn(RspConfig::default(), tx);
    assert!(wait_for(&rsp, |s| matches!(s, RspState::Unavailable { reason, .. } if reason.contains("not running"))));
    drop(rsp);
    let _ = std::fs::remove_dir_all(lib.parent().unwrap());
}
