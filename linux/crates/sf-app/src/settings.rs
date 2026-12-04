//! What SubFloor remembers between runs: ~/.config/subfloor/native.toml.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Am,
    Nfm,
    Wfm,
    Usb,
    Lsb,
    Cw,
}

impl Mode {
    pub const ALL: [Mode; 6] = [Mode::Am, Mode::Nfm, Mode::Wfm, Mode::Usb, Mode::Lsb, Mode::Cw];
    pub fn label(self) -> &'static str {
        match self {
            Mode::Am => "AM",
            Mode::Nfm => "NFM",
            Mode::Wfm => "WFM",
            Mode::Usb => "USB",
            Mode::Lsb => "LSB",
            Mode::Cw => "CW",
        }
    }
    pub fn default_bandwidth(self) -> f64 {
        match self {
            Mode::Am => 8_000.0,
            Mode::Nfm => 12_500.0,
            Mode::Wfm => 180_000.0,
            Mode::Usb | Mode::Lsb => 2_700.0,
            Mode::Cw => 500.0,
        }
    }
    pub fn bandwidth_range(self) -> (f64, f64) {
        match self {
            Mode::Am => (1_000.0, 20_000.0),
            Mode::Nfm => (3_000.0, 40_000.0),
            Mode::Wfm => (50_000.0, 250_000.0),
            Mode::Usb | Mode::Lsb => (500.0, 6_000.0),
            Mode::Cw => (50.0, 3_000.0),
        }
    }
    /// The passband relative to the VFO, Hz.
    pub fn passband(self, bw: f64) -> (f64, f64) {
        match self {
            Mode::Usb => (100.0, 100.0 + bw),
            Mode::Lsb => (-100.0 - bw, -100.0),
            _ => (-bw / 2.0, bw / 2.0),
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
        }
    }
}

impl Settings {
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
