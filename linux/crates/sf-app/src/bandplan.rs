//! The band plan: named frequency ranges (amateur bands and their sub-bands, broadcast, aviation,
//! marine…) for the strip along the bottom of the spectrum. The built-in plan is bandplan.toml;
//! ~/.config/subfloor/bandplan.toml replaces it when present.

use crate::settings::Mode;
use serde::Deserialize;
use std::path::PathBuf;

pub const BUILT_IN: &str = include_str!("bandplan.toml");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Ham,
    Broadcast,
    Air,
    Marine,
    Cb,
    Ism,
    Satellite,
    Utility,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Band {
    pub name: String,
    pub start: u64,
    pub end: u64,
    pub kind: Kind,
    /// ITU regions (empty: all).
    #[serde(default)]
    pub regions: Vec<u8>,
    #[serde(default)]
    pub mode: Option<Mode>,
    /// Part of a band, shown when zoomed in.
    #[serde(default)]
    pub sub: bool,
    #[serde(default)]
    pub color: Option<String>,
}

impl Band {
    pub fn start_hz(&self) -> f64 {
        self.start as f64
    }
    pub fn end_hz(&self) -> f64 {
        self.end as f64
    }
    pub fn in_region(&self, region: u8) -> bool {
        self.regions.is_empty() || self.regions.contains(&region)
    }
    pub fn contains(&self, hz: f64) -> bool {
        hz >= self.start_hz() && hz < self.end_hz()
    }
    /// The colour: the band's own, else its kind's.
    pub fn rgb(&self) -> [f32; 3] {
        if let Some(c) = self.color.as_deref().and_then(parse_hex) {
            return c;
        }
        match self.kind {
            Kind::Ham => [0.36, 0.86, 0.52],
            Kind::Broadcast => [1.0, 0.72, 0.28],
            Kind::Air => [0.38, 0.78, 1.0],
            Kind::Marine => [0.36, 0.52, 1.0],
            Kind::Cb => [0.78, 0.52, 1.0],
            Kind::Ism => [0.66, 0.68, 0.74],
            Kind::Satellite => [1.0, 0.52, 0.78],
            Kind::Utility => [0.50, 0.92, 0.86],
        }
    }
}

pub fn parse_hex(s: &str) -> Option<[f32; 3]> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some([((v >> 16) & 255) as f32 / 255.0, ((v >> 8) & 255) as f32 / 255.0, (v & 255) as f32 / 255.0])
}

#[derive(Deserialize)]
struct File {
    #[serde(default)]
    band: Vec<Band>,
}

pub struct BandPlan {
    pub bands: Vec<Band>,
    /// Why the user's file was not used, if it was not.
    pub error: Option<String>,
}

impl BandPlan {
    pub fn path() -> PathBuf {
        crate::theme::config_home().join("subfloor/bandplan.toml")
    }

    /// The user's plan if there is one (and it reads), else the built-in one.
    pub fn load() -> Self {
        let built_in = || parse(BUILT_IN).expect("the built-in band plan reads");
        match std::fs::read_to_string(Self::path()) {
            Ok(text) => match parse(&text) {
                Ok(bands) => Self { bands, error: None },
                Err(e) => Self { bands: built_in(), error: Some(format!("{}: {e}", Self::path().display())) },
            },
            Err(_) => Self { bands: built_in(), error: None },
        }
    }

    /// The whole bands (not sub-bands) of `region` that overlap `lo..hi`.
    pub fn bands_in(&self, region: u8, lo: f64, hi: f64) -> impl Iterator<Item = &Band> {
        self.bands.iter().filter(move |b| !b.sub && b.in_region(region) && b.end_hz() > lo && b.start_hz() < hi)
    }

    /// The sub-bands of `band` in `region`.
    pub fn subs_of<'a>(&'a self, region: u8, band: &'a Band) -> impl Iterator<Item = &'a Band> {
        self.bands.iter().filter(move |b| b.sub && b.in_region(region) && b.start >= band.start && b.end <= band.end && b.start < b.end)
    }

    /// The narrowest whole band holding `hz`.
    pub fn band_at(&self, region: u8, hz: f64) -> Option<&Band> {
        self.bands.iter().filter(|b| !b.sub && b.in_region(region) && b.contains(hz)).min_by_key(|b| b.end - b.start)
    }
}

pub fn parse(text: &str) -> Result<Vec<Band>, String> {
    let file: File = toml::from_str(text).map_err(|e| e.message().to_string())?;
    for b in &file.band {
        if b.end <= b.start {
            return Err(format!("\"{}\" ends before it starts", b.name));
        }
        if let Some(r) = b.regions.iter().find(|r| !(1..=3).contains(*r)) {
            return Err(format!("\"{}\" has region {r}: regions are 1, 2 and 3", b.name));
        }
    }
    Ok(file.band)
}

/// The ITU region, from the time zone: 1 (Europe, Africa, the Middle East, the former USSR),
/// 2 (the Americas) or 3 (the rest of Asia, and the Pacific).
pub fn region_from_timezone() -> u8 {
    static REGION: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *REGION.get_or_init(read_region)
}

fn read_region() -> u8 {
    let tz = std::env::var("TZ")
        .ok()
        .map(|t| t.trim_start_matches(':').to_string())
        .or_else(|| std::fs::read_link("/etc/localtime").ok().map(|p| p.to_string_lossy().into_owned()))
        .or_else(|| std::fs::read_to_string("/etc/timezone").ok())
        .unwrap_or_default();
    let tz = tz.split("zoneinfo/").last().unwrap_or("").trim().to_string();
    region_of(&tz)
}

pub fn region_of(tz: &str) -> u8 {
    const REGION1_ASIA: [&str; 30] = [
        "Dubai",
        "Riyadh",
        "Tehran",
        "Jerusalem",
        "Tel_Aviv",
        "Baghdad",
        "Beirut",
        "Damascus",
        "Amman",
        "Kuwait",
        "Qatar",
        "Bahrain",
        "Muscat",
        "Aden",
        "Tbilisi",
        "Yerevan",
        "Baku",
        "Nicosia",
        "Famagusta",
        "Gaza",
        "Hebron",
        "Almaty",
        "Tashkent",
        "Bishkek",
        "Dushanbe",
        "Ashgabat",
        "Ulaanbaatar",
        "Yekaterinburg",
        "Novosibirsk",
        "Vladivostok",
    ];
    const REGION1_SIBERIA: [&str; 9] =
        ["Omsk", "Krasnoyarsk", "Irkutsk", "Yakutsk", "Magadan", "Kamchatka", "Chita", "Sakhalin", "Barnaul"];
    let (area, city) = tz.split_once('/').unwrap_or((tz, ""));
    match area {
        "America" | "US" | "Canada" | "Brazil" | "Chile" | "Mexico" => 2,
        "Europe" | "Africa" => 1,
        "Asia" if REGION1_ASIA.contains(&city) || REGION1_SIBERIA.contains(&city) => 1,
        "Asia" | "Australia" | "Indian" => 3,
        "Pacific" if city == "Honolulu" || city == "Galapagos" || city == "Easter" => 2,
        "Pacific" => 3,
        "Atlantic" if city == "Bermuda" || city == "Stanley" || city == "South_Georgia" => 2,
        "Atlantic" => 1,
        _ => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_plan_reads_and_is_consistent() {
        let bands = parse(BUILT_IN).unwrap();
        assert!(bands.len() > 80);
        let plan = BandPlan { bands, error: None };
        for region in 1..=3 {
            // Every sub-band sits inside a whole band of its region.
            for sub in plan.bands.iter().filter(|b| b.sub && b.in_region(region)) {
                assert!(
                    plan.bands.iter().any(|b| !b.sub && b.in_region(region) && b.start <= sub.start && b.end >= sub.end),
                    "{} {} in region {region}",
                    sub.name,
                    sub.start
                );
            }
        }
        assert_eq!(plan.band_at(2, 14_074_000.0).unwrap().name, "20m");
        assert_eq!(plan.band_at(2, 7_250_000.0).unwrap().name, "40m");
        assert_eq!(plan.band_at(1, 7_250_000.0).unwrap().name, "41m BC");
        assert_eq!(plan.band_at(2, 97_100_000.0).unwrap().mode, Some(Mode::Wfm));
        let subs: Vec<_> = plan.subs_of(2, plan.band_at(2, 14_200_000.0).unwrap()).map(|b| b.name.as_str()).collect();
        assert_eq!(subs, ["CW · DATA", "PHONE"]);
    }

    #[test]
    fn mistakes_in_a_users_plan_are_reported() {
        assert!(parse("[[band]]\nname = \"x\"\nstart = 10\nend = 5\nkind = \"ham\"").unwrap_err().contains("ends before"));
        assert!(parse("[[band]]\nname = \"x\"\nstart = 1\nend = 5\nkind = \"spaceship\"").is_err());
        assert!(parse("[[band]]\nname = \"x\"\nstart = 1\nend = 5\nkind = \"ham\"\nregions = [4]").unwrap_err().contains("region 4"));
    }

    #[test]
    fn regions_follow_the_time_zone() {
        assert_eq!(region_of("America/Chicago"), 2);
        assert_eq!(region_of("Europe/London"), 1);
        assert_eq!(region_of("Asia/Tokyo"), 3);
        assert_eq!(region_of("Asia/Dubai"), 1);
        assert_eq!(region_of("Australia/Sydney"), 3);
        assert_eq!(region_of("Pacific/Honolulu"), 2);
        assert_eq!(region_of(""), 2);
    }
}
