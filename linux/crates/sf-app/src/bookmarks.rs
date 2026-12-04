//! Bookmarks: ~/.config/subfloor/bookmarks.json, the file and format the Mac app and the earlier
//! Linux port use (a version and a list; dates in seconds since 2001, as Swift writes them).

use crate::settings::Mode;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Seconds from 1970 to 2001, the epoch Swift's dates count from.
const SWIFT_EPOCH: f64 = 978_307_200.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bookmark {
    pub id: String,
    pub name: String,
    pub frequency_hz: f64,
    pub mode: Mode,
    pub bandwidth_hz: f64,
    #[serde(default)]
    pub upconverter: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_hex: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<f64>,
}

impl Bookmark {
    pub fn new(name: String, frequency_hz: f64, mode: Mode, bandwidth_hz: f64, group: Option<String>) -> Self {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
        Self {
            id: new_id(),
            name,
            frequency_hz,
            mode,
            bandwidth_hz,
            upconverter: false,
            group,
            color_hex: None,
            notes: None,
            added_by: None,
            created: Some(now - SWIFT_EPOCH),
        }
    }

    /// The flag's colour: the bookmark's own, else one picked from its group's name.
    pub fn rgb(&self) -> [f32; 3] {
        if let Some(c) = self.color_hex.as_deref().and_then(crate::bandplan::parse_hex) {
            return c;
        }
        const COLOURS: [[f32; 3]; 8] = [
            [0.40, 0.80, 1.00],
            [1.00, 0.62, 0.26],
            [0.52, 0.92, 0.50],
            [0.95, 0.48, 0.80],
            [1.00, 0.86, 0.36],
            [0.66, 0.58, 1.00],
            [0.40, 0.92, 0.84],
            [1.00, 0.50, 0.46],
        ];
        let key = self.group.as_deref().unwrap_or("").to_lowercase();
        let h = key.bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32);
        COLOURS[h as usize % COLOURS.len()]
    }

    /// Name, group, notes, mode and frequency hold every word of `query`.
    pub fn matches(&self, query: &str) -> bool {
        let hay = format!(
            "{} {} {} {} {:.4} {}",
            self.name,
            self.group.as_deref().unwrap_or(""),
            self.notes.as_deref().unwrap_or(""),
            self.mode.label(),
            self.frequency_hz / 1e6,
            self.frequency_hz.round() as u64
        )
        .to_lowercase();
        query.to_lowercase().split_whitespace().all(|w| hay.contains(w))
    }
}

/// A random UUID (version 4), as Swift writes them.
fn new_id() -> String {
    let mut b = [0u8; 16];
    let ok = std::fs::File::open("/dev/urandom").and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b)).is_ok();
    if !ok {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        b = (t ^ (std::process::id() as u128) << 64).to_le_bytes();
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|v| format!("{v:02X}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    bookmarks: Vec<Bookmark>,
}

pub struct Bookmarks {
    pub list: Vec<Bookmark>,
    path: PathBuf,
    /// Something to tell the user about the file (it was unreadable, or could not be saved).
    pub problem: Option<String>,
}

impl Bookmarks {
    pub fn path() -> PathBuf {
        crate::theme::config_home().join("subfloor/bookmarks.json")
    }

    pub fn load() -> Self {
        Self::load_from(Self::path())
    }

    pub fn load_from(path: PathBuf) -> Self {
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(_) => return Self { list: defaults(), path, problem: None },
        };
        match read(&text) {
            Ok(list) => Self { list, path, problem: None },
            Err(e) => {
                // Keep the unreadable file (never overwrite it), and start from the defaults.
                let problem = match preserve(&path) {
                    Some(kept) => format!("bookmarks.json could not be read ({e}); it was kept as {}", kept.display()),
                    None => format!("bookmarks.json could not be read ({e}) or kept; it was left as it is"),
                };
                let mut b = Self { list: defaults(), path, problem: Some(problem) };
                // Don't overwrite a file we could not move aside.
                if b.path.exists() {
                    b.path = b.path.with_file_name("bookmarks.recovered.json");
                }
                b
            }
        }
    }

    /// Writes the file (atomically: a temporary file, renamed over it).
    pub fn save(&mut self) {
        let result = (|| -> std::io::Result<()> {
            if let Some(dir) = self.path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let file = File { version: 1, bookmarks: self.list.clone() };
            let text = serde_json::to_string_pretty(&file).map_err(std::io::Error::other)?;
            let tmp = self.path.with_extension("json.tmp");
            std::fs::write(&tmp, text)?;
            std::fs::rename(&tmp, &self.path)
        })();
        self.problem = result.err().map(|e| format!("bookmarks could not be saved to {}: {e}", self.path.display()));
    }

    pub fn add(&mut self, b: Bookmark) {
        self.list.push(b);
        self.save();
    }

    pub fn remove(&mut self, id: &str) {
        self.list.retain(|b| b.id != id);
        self.save();
    }

    /// The groups in use, each once (ignoring case), sorted.
    pub fn groups(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for g in self.list.iter().filter_map(|b| b.group.as_deref()).map(str::trim).filter(|g| !g.is_empty()) {
            if !out.iter().any(|o| o.eq_ignore_ascii_case(g)) {
                out.push(g.to_string());
            }
        }
        out.sort_by_key(|g| g.to_lowercase());
        out
    }

    /// `typed` as a group: trimmed, None when empty, spelled like an existing group that matches it.
    pub fn normalized_group(&self, typed: &str) -> Option<String> {
        let t = typed.trim();
        if t.is_empty() {
            return None;
        }
        Some(self.groups().into_iter().find(|g| g.eq_ignore_ascii_case(t)).unwrap_or_else(|| t.to_string()))
    }
}

fn read(text: &str) -> Result<Vec<Bookmark>, String> {
    let file: File = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let valid = |v: f64| v.is_finite() && v > 0.0 && v <= 100e9;
    Ok(file.bookmarks.into_iter().filter(|b| valid(b.frequency_hz) && valid(b.bandwidth_hz)).collect())
}

/// Moves (or copies) an unreadable file to bookmarks.corrupt-<time>.json.
fn preserve(path: &Path) -> Option<PathBuf> {
    let dir = path.parent()?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let mut target = dir.join(format!("bookmarks.corrupt-{stamp}.json"));
    let mut n = 1;
    while target.exists() {
        target = dir.join(format!("bookmarks.corrupt-{stamp}-{n}.json"));
        n += 1;
    }
    if std::fs::rename(path, &target).is_ok() || std::fs::copy(path, &target).is_ok() { Some(target) } else { None }
}

pub fn defaults() -> Vec<Bookmark> {
    let b = |n: u8, name: &str, hz: f64, mode: Mode, bw: f64, group: &str| Bookmark {
        id: format!("00000000-0000-0000-0000-{n:012}"),
        name: name.into(),
        frequency_hz: hz,
        mode,
        bandwidth_hz: bw,
        upconverter: false,
        group: Some(group.into()),
        color_hex: None,
        notes: None,
        added_by: None,
        created: None,
    };
    vec![
        b(1, "WWV 10 MHz", 10_000_000.0, Mode::Am, 8_000.0, "Time"),
        b(2, "20m FT8", 14_074_000.0, Mode::Usb, 2_700.0, "Digital"),
        b(3, "40m FT8", 7_074_000.0, Mode::Usb, 2_700.0, "Digital"),
        b(4, "20m CW", 14_030_000.0, Mode::Cw, 500.0, "CW"),
        b(5, "2m APRS", 144_390_000.0, Mode::Nfm, 12_500.0, "VHF"),
        b(6, "FM Broadcast 98.1", 98_100_000.0, Mode::Wfm, 180_000.0, "Broadcast"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sf-bookmarks-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn reads_the_mac_apps_file() {
        let d = dir("mac");
        let path = d.join("bookmarks.json");
        std::fs::write(
            &path,
            r##"{
  "bookmarks" : [
    {
      "addedBy" : "Claude Code 2.1",
      "bandwidthHz" : 2700,
      "colorHex" : "#FF9F43",
      "created" : 786000000.5,
      "frequencyHz" : 7200000,
      "group" : "HF via HamItUp",
      "id" : "00000000-0000-0000-0000-000000000007",
      "mode" : "lsb",
      "name" : "40m SSB",
      "notes" : "evenings",
      "upconverter" : true
    },
    { "bandwidthHz" : 8000, "frequencyHz" : 10000000, "id" : "A", "mode" : "am", "name" : "WWV" },
    { "bandwidthHz" : 8000, "frequencyHz" : -5, "id" : "B", "mode" : "am", "name" : "bad" }
  ],
  "version" : 1
}"##,
        )
        .unwrap();
        let b = Bookmarks::load_from(path.clone());
        assert!(b.problem.is_none());
        assert_eq!(b.list.len(), 2, "the invalid one is dropped");
        assert_eq!(b.list[0].mode, Mode::Lsb);
        assert_eq!(b.list[0].notes.as_deref(), Some("evenings"));
        assert_eq!(b.list[0].rgb(), crate::bandplan::parse_hex("#FF9F43").unwrap());
        // Saved and read back, nothing is lost; the Mac's field names are kept.
        let mut b = b;
        b.save();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"frequencyHz\"") && text.contains("\"addedBy\"") && !text.contains("\"group\": null"));
        assert_eq!(Bookmarks::load_from(path).list, b.list);
    }

    #[test]
    fn an_unreadable_file_is_kept_aside() {
        let d = dir("corrupt");
        let path = d.join("bookmarks.json");
        std::fs::write(&path, "{ not json").unwrap();
        let b = Bookmarks::load_from(path.clone());
        assert!(b.problem.as_deref().unwrap().contains("bookmarks.corrupt-"));
        assert_eq!(b.list, defaults());
        assert!(!path.exists());
        let kept: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().collect();
        assert_eq!(std::fs::read_to_string(kept[0].path()).unwrap(), "{ not json");
    }

    #[test]
    fn search_groups_and_ids() {
        let mut b = Bookmarks { list: defaults(), path: dir("groups").join("bookmarks.json"), problem: None };
        assert_eq!(b.groups(), ["Broadcast", "CW", "Digital", "Time", "VHF"]);
        assert_eq!(b.normalized_group("  digital "), Some("Digital".into()));
        assert_eq!(b.normalized_group(" "), None);
        assert!(b.list[1].matches("ft8 14.074"));
        assert!(!b.list[1].matches("ft8 cw"));
        let n = Bookmark::new("x".into(), 1e6, Mode::Am, 8e3, None);
        assert_eq!(n.id.len(), 36);
        assert_eq!(&n.id[14..15], "4");
        b.add(n.clone());
        b.remove(&n.id);
        assert_eq!(b.list, defaults());
    }
}
