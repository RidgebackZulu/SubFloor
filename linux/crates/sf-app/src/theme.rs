//! The active Omarchy theme, read from ~/.config/omarchy/current/theme (colors.toml and
//! alacritty.toml), and the palette SubFloor's panel derives from it. Watched for changes, so a
//! theme switch restyles SubFloor at once.

use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub name: String,
    pub background: [f32; 3],
    pub foreground: [f32; 3],
    pub accent: [f32; 3],
    pub red: [f32; 3],
    pub green: [f32; 3],
    pub yellow: [f32; 3],
    pub blue: [f32; 3],
    pub dim: [f32; 3],
    pub light: bool,
}

impl Theme {
    pub fn fallback() -> Self {
        Self {
            name: "SubFloor".into(),
            background: hex("#0b1020").unwrap(),
            foreground: hex("#d8e2f0").unwrap(),
            accent: hex("#5cd6ff").unwrap(),
            red: hex("#ff5c6c").unwrap(),
            green: hex("#4ddb78").unwrap(),
            yellow: hex("#ffb847").unwrap(),
            blue: hex("#5c8dff").unwrap(),
            dim: hex("#6b7a93").unwrap(),
            light: false,
        }
    }

    pub fn directory() -> PathBuf {
        if let Ok(dir) = std::env::var("SUBFLOOR_THEME_DIR")
            && !dir.is_empty()
        {
            return PathBuf::from(dir);
        }
        config_home().join("omarchy/current/theme")
    }

    /// Identifies the theme on disk: when this changes, the theme is read again.
    pub fn fingerprint() -> String {
        let dir = Self::directory();
        let resolved = std::fs::canonicalize(&dir).map(|p| p.display().to_string()).unwrap_or_default();
        let mut out = resolved;
        for f in ["colors.toml", "alacritty.toml"] {
            let t = std::fs::metadata(dir.join(f)).and_then(|m| m.modified()).ok();
            out.push_str(&format!("|{t:?}"));
        }
        out
    }

    pub fn load() -> Self {
        let dir = Self::directory();
        let mut colours: HashMap<String, [f32; 3]> = HashMap::new();
        for f in ["alacritty.toml", "colors.toml"] {
            if let Ok(text) = std::fs::read_to_string(dir.join(f)) {
                colours.extend(parse(&text));
            }
        }
        let get = |keys: &[&str]| keys.iter().find_map(|k| colours.get(*k).copied());
        let (Some(bg), Some(fg)) = (get(&["primary.background", "background"]), get(&["primary.foreground", "foreground"])) else {
            return Self::fallback();
        };
        let fb = Self::fallback();
        let name = std::fs::canonicalize(&dir)
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "Omarchy".into());
        Self {
            name,
            background: bg,
            foreground: fg,
            accent: get(&["accent", "normal.blue", "color4", "bright.blue"]).unwrap_or(fb.accent),
            red: get(&["normal.red", "color1"]).unwrap_or(fb.red),
            green: get(&["normal.green", "color2"]).unwrap_or(fb.green),
            yellow: get(&["normal.yellow", "color3"]).unwrap_or(fb.yellow),
            blue: get(&["normal.blue", "color4"]).unwrap_or(fb.blue),
            dim: get(&["bright.black", "color8"]).unwrap_or_else(|| mix(fg, bg, 0.5)),
            light: luminance(bg) > 0.5,
        }
    }
}

pub fn config_home() -> PathBuf {
    std::env::var("XDG_CONFIG_HOME").ok().filter(|s| !s.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".config"))
}

pub fn home() -> PathBuf {
    std::env::var("HOME").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from("/tmp"))
}

/// `[section]` + `key = "#hex"` (or `'0xhex'`) → "section.key" (the last part of the section name,
/// so `[colors.primary]` gives "primary.background") and the bare key.
pub fn parse(text: &str) -> HashMap<String, [f32; 3]> {
    let mut out = HashMap::new();
    let mut section = String::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            section = line.trim_matches(|c| c == '[' || c == ']' || c == ' ').rsplit('.').next().unwrap_or("").to_string();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let key = key.trim();
        let value = value.trim().trim_matches(|c| c == '"' || c == '\'' || c == ' ');
        let value = value.split_whitespace().next().unwrap_or("").trim_matches(|c| c == '"' || c == '\'' || c == ',');
        let Some(c) = hex(value) else { continue };
        out.insert(key.to_string(), c);
        if !section.is_empty() {
            out.insert(format!("{section}.{key}"), c);
        }
    }
    out
}

pub fn hex(v: &str) -> Option<[f32; 3]> {
    let digits = v.strip_prefix('#').or_else(|| v.strip_prefix("0x")).or_else(|| v.strip_prefix("0X"))?;
    if !(digits.len() == 6 || digits.len() == 8) || !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(&digits[..6], 16).ok()?;
    Some([((n >> 16) & 255) as f32 / 255.0, ((n >> 8) & 255) as f32 / 255.0, (n & 255) as f32 / 255.0])
}

pub fn luminance(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// `a` moved `t` of the way to `b`.
pub fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

pub fn scale(c: [f32; 3], k: f32) -> [f32; 3] {
    [c[0] * k, c[1] * k, c[2] * k]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_alacritty_sections() {
        let c = parse(
            "[colors.primary]\nbackground = \"#1a1b26\"\nforeground = '0xa9b1d6' # x\n[colors.normal]\nblue = \"#7aa2f7ff\"\nbad = \"no\"\n",
        );
        assert_eq!(c["primary.background"], hex("#1a1b26").unwrap());
        assert_eq!(c["primary.foreground"], hex("#a9b1d6").unwrap());
        assert_eq!(c["normal.blue"], hex("#7aa2f7").unwrap());
        assert!(!c.contains_key("bad"));
    }
}
