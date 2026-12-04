//! Where recordings go and what they are called.

use std::path::{Path, PathBuf};

/// `SubFloor_20261204_201500Z_14074000Hz_USB`: SDR#'s shape, so other software (and SubFloor's IQ
/// player) can read the frequency from the name.
pub fn base(first_sample_unix: f64, frequency_hz: f64, label: &str) -> String {
    let t = crate::time::utc(first_sample_unix);
    format!(
        "SubFloor_{:04}{:02}{:02}_{:02}{:02}{:02}Z_{}Hz_{}",
        t.year,
        t.month,
        t.day,
        t.hour,
        t.minute,
        t.second,
        frequency_hz.round() as i64,
        label
    )
}

/// `dir/base.ext`, or `base_2.ext`, `base_3.ext`… if that exists. For SigMF the pair (.sigmf-data,
/// .sigmf-meta) must both be free.
pub fn unique(dir: &Path, base: &str, ext: &str) -> PathBuf {
    let taken =
        |stem: &str| dir.join(format!("{stem}.{ext}")).exists() || (ext == "sigmf-data" && dir.join(format!("{stem}.sigmf-meta")).exists());
    let mut stem = base.to_string();
    let mut n = 1;
    while taken(&stem) {
        n += 1;
        stem = format!("{base}_{n}");
    }
    dir.join(format!("{stem}.{ext}"))
}

/// The frequency in a name like the above (or SDR#'s `…_14074000Hz_…`).
pub fn frequency_in(name: &str) -> Option<f64> {
    name.split(['_', '.', '-', ' '])
        .filter_map(|part| part.strip_suffix("Hz").or_else(|| part.strip_suffix("hz")))
        .filter_map(|digits| digits.parse::<f64>().ok())
        .find(|f| *f > 0.0)
}

/// ~/Music/SubFloor, with Music as XDG names it (~/.config/user-dirs.dirs).
pub fn default_folder() -> PathBuf {
    let home = std::env::var("HOME").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("/tmp"));
    let config = std::env::var("XDG_CONFIG_HOME").ok().filter(|s| !s.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
    let music = std::fs::read_to_string(config.join("user-dirs.dirs"))
        .ok()
        .and_then(|text| {
            text.lines().find_map(|l| {
                let v = l.trim().strip_prefix("XDG_MUSIC_DIR=")?.trim().trim_matches('"');
                Some(PathBuf::from(v.replace("$HOME", &home.to_string_lossy())))
            })
        })
        .unwrap_or_else(|| home.join("Music"));
    music.join("SubFloor")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_carry_time_and_frequency() {
        let t = crate::time::days_from_civil(2026, 12, 4) as f64 * 86_400.0 + 20.0 * 3600.0 + 15.0 * 60.0;
        let b = base(t, 14_074_000.4, "USB");
        assert_eq!(b, "SubFloor_20261204_201500Z_14074000Hz_USB");
        assert_eq!(frequency_in(&format!("{b}.flac")), Some(14_074_000.0));
        assert_eq!(frequency_in("SDRuno_20200101_120000Z_7100kHz.wav"), None);
        assert_eq!(frequency_in("HDSDR_20200101_120000Z_7100000Hz_RF.wav"), Some(7_100_000.0));
        let dir = std::env::temp_dir().join(format!("sf-names-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = unique(&dir, "x", "wav");
        std::fs::write(&first, b"").unwrap();
        assert_eq!(unique(&dir, "x", "wav"), dir.join("x_2.wav"));
        std::fs::write(dir.join("y.sigmf-meta"), b"").unwrap();
        assert_eq!(unique(&dir, "y", "sigmf-data"), dir.join("y_2.sigmf-data"));
    }
}
