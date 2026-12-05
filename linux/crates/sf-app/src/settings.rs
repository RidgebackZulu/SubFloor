//! What SubFloor remembers between runs: ~/.config/subfloor/native.toml.

use serde::{Deserialize, Serialize};
use sf_record::{AutoTiming, FileFormat, SampleFormat};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Am,
    Sam,
    Nfm,
    Wfm,
    Usb,
    Lsb,
    Cw,
}

impl Mode {
    pub const ALL: [Mode; 7] = [Mode::Am, Mode::Sam, Mode::Nfm, Mode::Wfm, Mode::Usb, Mode::Lsb, Mode::Cw];
    pub fn label(self) -> &'static str {
        match self {
            Mode::Am => "AM",
            Mode::Sam => "SAM",
            Mode::Nfm => "NFM",
            Mode::Wfm => "WFM",
            Mode::Usb => "USB",
            Mode::Lsb => "LSB",
            Mode::Cw => "CW",
        }
    }
    pub fn default_bandwidth(self) -> f64 {
        match self {
            Mode::Am | Mode::Sam => 8_000.0,
            Mode::Nfm => 12_500.0,
            Mode::Wfm => 180_000.0,
            Mode::Usb | Mode::Lsb => 2_700.0,
            Mode::Cw => 500.0,
        }
    }
    pub fn bandwidth_range(self) -> (f64, f64) {
        match self {
            Mode::Am | Mode::Sam => (1_000.0, 20_000.0),
            Mode::Nfm => (3_000.0, 40_000.0),
            Mode::Wfm => (50_000.0, 250_000.0),
            Mode::Usb | Mode::Lsb => (500.0, 6_000.0),
            Mode::Cw => (50.0, 3_000.0),
        }
    }
    /// The passband relative to the VFO, Hz.
    /// The receiver's mode.
    pub fn rx(self) -> sf_dsp::rx::Mode {
        use sf_dsp::rx::Mode as R;
        match self {
            Mode::Am => R::Am,
            Mode::Sam => R::Sam,
            Mode::Nfm => R::Nfm,
            Mode::Wfm => R::Wfm,
            Mode::Usb => R::Usb,
            Mode::Lsb => R::Lsb,
            Mode::Cw => R::Cw,
        }
    }

    pub fn passband(self, bw: f64) -> (f64, f64) {
        match self {
            Mode::Usb => (100.0, 100.0 + bw),
            Mode::Lsb => (-100.0 - bw, -100.0),
            _ => (-bw / 2.0, bw / 2.0),
        }
    }
}

/// The receiver's audio AGC.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RxAgc {
    Off,
    Fast,
    Medium,
    Slow,
}

impl RxAgc {
    pub const ALL: [RxAgc; 4] = [RxAgc::Off, RxAgc::Fast, RxAgc::Medium, RxAgc::Slow];
    pub fn label(self) -> &'static str {
        match self {
            RxAgc::Off => "OFF",
            RxAgc::Fast => "FAST",
            RxAgc::Medium => "MED",
            RxAgc::Slow => "SLOW",
        }
    }
    pub fn dsp(self) -> sf_dsp::rx::agc::AgcSpeed {
        use sf_dsp::rx::agc::AgcSpeed as A;
        match self {
            RxAgc::Off => A::Off,
            RxAgc::Fast => A::Fast,
            RxAgc::Medium => A::Medium,
            RxAgc::Slow => A::Slow,
        }
    }
}

/// The side panel's tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SideTab {
    #[default]
    Radio,
    Display,
    List,
    Scan,
    Rec,
    Decode,
}

impl SideTab {
    pub const ALL: [SideTab; 6] = [Self::Radio, Self::Display, Self::List, Self::Scan, Self::Rec, Self::Decode];

    pub fn label(self) -> &'static str {
        match self {
            Self::Radio => "RADIO",
            Self::Display => "DISPLAY",
            Self::List => "LIST",
            Self::Scan => "SCAN",
            Self::Rec => "REC",
            Self::Decode => "DECODE",
        }
    }
}

/// Where the IQ comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// The RSP (with the demo band standing in while it is unavailable).
    Rsp,
    Demo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Agc {
    Off,
    Hz5,
    Hz50,
    Hz100,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub running: bool,
    pub source: Source,
    /// The RSP to open (None: the first one found).
    pub rsp_serial: Option<String>,
    pub center_hz: f64,
    pub vfo_hz: f64,
    pub mode: Mode,
    pub bandwidth_hz: f64,
    pub step_hz: f64,
    // The RSP's front end.
    pub sample_rate: f64,
    pub decimation: u32,
    pub if_bandwidth_khz: u32,
    pub lna_state: u32,
    pub if_gain_reduction: f64,
    pub agc: Agc,
    pub agc_setpoint: f64,
    pub bias_t: bool,
    pub rf_notch: bool,
    pub dab_notch: bool,
    pub ppm: f64,
    /// The antenna input (RSP2, RSPduo, RSPdx), as an index into the model's inputs.
    pub antenna: usize,
    /// High dynamic range mode (RSPdx, below 2 MHz).
    pub hdr: bool,
    pub dc_correction: bool,
    pub iq_correction: bool,
    // The receiver.
    /// AF gain, 0–1.
    pub volume: f64,
    pub mute: bool,
    pub squelch_on: bool,
    /// Squelch threshold: channel power, dBFS.
    pub squelch_db: f64,
    pub rx_agc: RxAgc,
    pub nb_on: bool,
    pub nb_level: f64,
    pub nr_on: bool,
    pub nr_strength: f64,
    pub notch: bool,
    pub cw_pitch: f64,
    /// FM de-emphasis, µs (0: none): 50 in Europe, 75 in the Americas.
    pub deemphasis_us: f64,
    // The display.
    pub fft_size: usize,
    pub window: String,
    pub averaging: f64,
    pub rows_per_sec: f64,
    pub auto_levels: bool,
    pub floor_db: f64,
    pub range_db: f64,
    pub gamma: f64,
    pub colormap: String,
    pub peak_hold: bool,
    pub fill: bool,
    pub persistence: bool,
    pub persistence_s: f64,
    /// The share of the display height given to the spectrum.
    pub split: f64,
    /// The view, relative to the centre frequency (None: the whole span).
    pub view: Option<(f64, f64)>,
    pub show_perf: bool,
    // Overlays.
    pub show_bands: bool,
    /// The ITU region for the band plan: 1, 2 or 3 (0: from the time zone).
    pub band_region: u8,
    pub show_bookmarks: bool,
    pub show_times: bool,
    /// "auto" (10-bit when the desktop shows 10 bits), "8" or "10".
    pub color_depth: String,
    // Recording.
    /// Where recordings go (None: ~/Music/SubFloor).
    pub rec_folder: Option<String>,
    pub rec_audio_format: FileFormat,
    pub rec_audio_sample: SampleFormat,
    pub rec_iq_format: FileFormat,
    pub rec_iq_sample: SampleFormat,
    /// How far back a recording reaches when started, seconds (5–120).
    pub rec_pre_roll_s: f64,
    /// The most memory IQ pre-roll may take, MB.
    pub rec_iq_memory_mb: u64,
    /// Record audio whenever the squelch opens.
    pub auto_record: bool,
    pub auto_timing: AutoTiming,
    /// The digital-mode decoder (None: off).
    pub decoder: Option<sf_modem::ModeId>,
    /// The side panel's open tab.
    pub side_tab: SideTab,
    // Links to other programs.
    /// The rigctld-compatible server.
    pub rigctl_on: bool,
    pub rigctl_port: u16,
    /// Listen on every interface, not only this computer's.
    pub rigctl_any: bool,
    /// The second audio output, for digital-mode programs: before the mute, at its own level.
    pub digi_on: bool,
    /// Where it goes: "cable" (SubFloor's virtual cable), "default", or a sink's name.
    pub digi_target: String,
    pub digi_level: f64,
    pub scan: crate::scanner::ScanSettings,
    /// Two fingers on a trackpad zoom (up and down) and pan (sideways) the display.
    pub trackpad_zoom: bool,
    /// Zoom the other way round.
    pub trackpad_invert: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            running: true,
            source: Source::Rsp,
            rsp_serial: None,
            center_hz: 14_100_000.0,
            vfo_hz: 14_074_000.0,
            mode: Mode::Usb,
            bandwidth_hz: 2_700.0,
            step_hz: 100.0,
            sample_rate: 2e6,
            decimation: 1,
            if_bandwidth_khz: 1536,
            lna_state: 3,
            if_gain_reduction: 40.0,
            agc: Agc::Off,
            agc_setpoint: -30.0,
            bias_t: false,
            rf_notch: false,
            dab_notch: false,
            ppm: 0.0,
            antenna: 0,
            hdr: false,
            dc_correction: true,
            iq_correction: true,
            volume: 0.6,
            mute: false,
            squelch_on: false,
            squelch_db: -90.0,
            rx_agc: RxAgc::Medium,
            nb_on: false,
            nb_level: 0.5,
            nr_on: false,
            nr_strength: 0.5,
            notch: false,
            cw_pitch: 700.0,
            deemphasis_us: 50.0,
            fft_size: 65_536,
            window: "B-HARRIS".into(),
            averaging: 0.55,
            rows_per_sec: 30.0,
            auto_levels: true,
            floor_db: -118.0,
            range_db: 60.0,
            gamma: 1.0,
            colormap: "SUBFLOOR".into(),
            peak_hold: false,
            fill: true,
            persistence: false,
            persistence_s: 1.5,
            split: 0.36,
            view: None,
            show_perf: false,
            show_bands: true,
            band_region: 0,
            show_bookmarks: true,
            show_times: true,
            color_depth: "auto".into(),
            rec_folder: None,
            rec_audio_format: FileFormat::Flac,
            rec_audio_sample: SampleFormat::Int24,
            rec_iq_format: FileFormat::Wav,
            rec_iq_sample: SampleFormat::Int16,
            rec_pre_roll_s: 30.0,
            rec_iq_memory_mb: 1024,
            auto_record: false,
            auto_timing: AutoTiming::default(),
            decoder: None,
            side_tab: SideTab::Radio,
            rigctl_on: false,
            rigctl_port: crate::rigctl::DEFAULT_PORT,
            rigctl_any: false,
            digi_on: false,
            digi_target: "cable".into(),
            digi_level: 0.7,
            scan: Default::default(),
            trackpad_zoom: true,
            trackpad_invert: false,
        }
    }
}

impl Settings {
    /// The decoder's USB dial: the VFO, or in CW mode the VFO less the pitch (so a signal tuned in CW
    /// sits at the pitch in the decoder's audio).
    pub fn decoder_dial(&self) -> f64 {
        if self.mode == Mode::Cw { self.vfo_hz - self.cw_pitch } else { self.vfo_hz }
    }

    /// The recordings folder.
    pub fn rec_folder(&self) -> std::path::PathBuf {
        self.rec_folder
            .as_deref()
            .filter(|f| !f.trim().is_empty())
            .map(std::path::PathBuf::from)
            .unwrap_or_else(sf_record::names::default_folder)
    }

    /// The band plan's region: the chosen one, else the time zone's.
    pub fn region(&self) -> u8 {
        if (1..=3).contains(&self.band_region) { self.band_region } else { crate::bandplan::region_from_timezone() }
    }

    pub fn path() -> PathBuf {
        crate::theme::config_home().join("subfloor/native.toml")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::path()).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match toml::to_string_pretty(self) {
            Ok(text) => {
                let tmp = path.with_extension("toml.tmp");
                if std::fs::write(&tmp, text).is_ok() {
                    let _ = std::fs::rename(&tmp, &path);
                }
            }
            Err(e) => eprintln!("subfloor: could not save settings: {e}"),
        }
    }

    /// Applies `key=value` (a TOML value), for the command line's `--set`.
    pub fn set(&mut self, assignment: &str) -> Result<(), String> {
        let (key, value) = assignment.split_once('=').ok_or("expected key=value")?;
        let mut table = toml::Table::try_from(&*self).map_err(|e| e.to_string())?;
        let parsed: toml::Value = format!("v = {value}").parse::<toml::Table>().map_err(|e| e.to_string())?.remove("v").unwrap();
        table.insert(key.trim().to_string(), parsed);
        *self = table.try_into().map_err(|e: toml::de::Error| e.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_sets() {
        let mut s = Settings::default();
        s.set("fft_size=16384").unwrap();
        s.set("mode=\"cw\"").unwrap();
        assert_eq!(s.fft_size, 16384);
        assert_eq!(s.mode, Mode::Cw);
        let text = toml::to_string_pretty(&s).unwrap();
        let back: Settings = toml::from_str(&text).unwrap();
        assert_eq!(back, s);
        let partial: Settings = toml::from_str("vfo_hz = 7074000.0").unwrap();
        assert_eq!(partial.vfo_hz, 7_074_000.0);
        assert_eq!(partial.fft_size, 65_536);
    }
}
