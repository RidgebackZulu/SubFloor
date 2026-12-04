//! Temperatures, clocks and fans from sysfs, for the stats overlay: a GPU that is throttling (or
//! a fan that never spins up, as can happen on MacBooks under Linux) shows here.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub struct HwMonitor {
    gpu: Option<PathBuf>,
    gpu_hwmon: Option<PathBuf>,
    cpu_hwmon: Option<PathBuf>,
    fans: Vec<PathBuf>,
    /// The package throttle count when SubFloor started.
    throttle_start: Option<u64>,
    last: Option<Instant>,
    pub line: String,
}

const THROTTLE: &str = "/sys/devices/system/cpu/cpu0/thermal_throttle/package_throttle_count";

/// A directory named `name` under `root`, at most `depth` levels down (no symlinks followed).
fn find_dir(root: &Path, name: &str, depth: usize) -> Option<PathBuf> {
    let entries = std::fs::read_dir(root).ok()?;
    let mut subdirs = Vec::new();
    for e in entries.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        if !ft.is_dir() {
            continue;
        }
        if e.file_name().to_string_lossy() == name {
            return Some(e.path());
        }
        subdirs.push(e.path());
    }
    if depth == 0 {
        return None;
    }
    subdirs.into_iter().find_map(|d| find_dir(&d, name, depth - 1))
}

fn read(p: &Path) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

fn hwmons(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir).map(|it| it.filter_map(|e| e.ok().map(|e| e.path())).collect()).unwrap_or_default()
}

impl HwMonitor {
    pub fn new() -> Self {
        // The AMD GPU (vendor 0x1002), else the first DRM card with a busy counter.
        let mut gpu = None;
        let mut cards: Vec<PathBuf> = hwmons(Path::new("/sys/class/drm"))
            .into_iter()
            .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("card") && !n.to_string_lossy().contains('-')))
            .collect();
        cards.sort();
        for c in &cards {
            let dev = c.join("device");
            if read(&dev.join("vendor")).as_deref() == Some("0x1002") {
                gpu = Some(dev);
                break;
            }
        }
        let gpu_hwmon = gpu.as_ref().and_then(|g| hwmons(&g.join("hwmon")).into_iter().next());
        let mut cpu_hwmon = None;
        let mut fans = Vec::new();
        for h in hwmons(Path::new("/sys/class/hwmon")) {
            let name = read(&h.join("name")).unwrap_or_default();
            if name == "coretemp" || name == "k10temp" {
                cpu_hwmon.get_or_insert(h.clone());
            }
            for i in 1..=4 {
                let f = h.join(format!("fan{i}_input"));
                if f.exists() {
                    fans.push(f);
                }
            }
        }
        // On Macs the fans are read through the Apple SMC: on T2 machines the ACPI device APP0001
        // (under the PCI tree, and linked from the ACPI bus), on older ones applesmc. A Radeon's own
        // hwmon fan reads 0 on a MacBook, so the SMC's come first.
        let mut smc_dirs: Vec<PathBuf> = Vec::new();
        smc_dirs.extend(std::fs::canonicalize("/sys/bus/acpi/devices/APP0001:00").ok());
        smc_dirs.extend(find_dir(Path::new("/sys/devices/pci0000:00"), "APP0001:00", 6));
        smc_dirs.push(PathBuf::from("/sys/devices/platform/applesmc.768"));
        let mut smc_fans = Vec::new();
        for dir in smc_dirs {
            for i in 1..=4 {
                let f = dir.join(format!("fan{i}_input"));
                if f.exists() && !smc_fans.contains(&f) {
                    smc_fans.push(f);
                }
            }
        }
        smc_fans.append(&mut fans);
        let fans = smc_fans;
        let throttle_start = read(Path::new(THROTTLE)).and_then(|n| n.parse().ok());
        Self { gpu, gpu_hwmon, cpu_hwmon, fans, throttle_start, last: None, line: String::new() }
    }

    /// Reads the sensors at most once a second.
    pub fn update(&mut self) {
        if self.last.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        self.last = Some(Instant::now());
        let mut parts = Vec::new();
        if let Some(g) = &self.gpu {
            let busy = read(&g.join("gpu_busy_percent")).map(|b| format!("{b} % busy")).unwrap_or_default();
            let clock = read(&g.join("pp_dpm_sclk"))
                .and_then(|s| s.lines().find(|l| l.contains('*')).map(|l| l.split_whitespace().nth(1).unwrap_or("").to_string()))
                .unwrap_or_default();
            let temp = self
                .gpu_hwmon
                .as_ref()
                .and_then(|h| read(&h.join("temp1_input")))
                .and_then(|t| t.parse::<f32>().ok())
                .map(|t| format!("{:.0}°C", t / 1000.0))
                .unwrap_or_default();
            let power = self
                .gpu_hwmon
                .as_ref()
                .and_then(|h| read(&h.join("power1_average")).or_else(|| read(&h.join("power1_input"))))
                .and_then(|p| p.parse::<f32>().ok())
                .map(|p| format!("{:.0} W", p / 1e6))
                .unwrap_or_default();
            parts.push(format!("GPU {temp} {clock} {busy} {power}").split_whitespace().collect::<Vec<_>>().join(" "));
        }
        let mut cpu = Vec::new();
        if let Some(c) = &self.cpu_hwmon
            && let Some(t) = read(&c.join("temp1_input")).and_then(|t| t.parse::<f32>().ok())
        {
            cpu.push(format!("{:.0}°C", t / 1000.0));
        }
        // The cores' clock, averaged: far below its usual value means the CPU is throttling.
        let mut mhz = Vec::new();
        for i in 0..64 {
            match read(Path::new(&format!("/sys/devices/system/cpu/cpu{i}/cpufreq/scaling_cur_freq"))) {
                Some(k) => mhz.extend(k.parse::<f64>().ok()),
                None => break,
            }
        }
        if !mhz.is_empty() {
            cpu.push(format!("{:.0} MHz", mhz.iter().sum::<f64>() / mhz.len() as f64 / 1000.0));
        }
        if let (Some(start), Some(now)) = (self.throttle_start, read(Path::new(THROTTLE)).and_then(|n| n.parse::<u64>().ok())) {
            cpu.push(format!("throttled {}× since start", now.saturating_sub(start)));
        }
        if !cpu.is_empty() {
            parts.push(format!("CPU {}", cpu.join(" ")));
        }
        let rpm: Vec<u64> = self.fans.iter().filter_map(|f| read(f)).filter_map(|r| r.parse().ok()).collect();
        // A fan sensor that reads 0 next to one that spins is a different (unused) sensor.
        let spinning: Vec<String> = rpm.iter().filter(|&&r| r > 0).map(|r| format!("{r} rpm")).collect();
        if !spinning.is_empty() {
            parts.push(format!("fans {}", spinning.join(" / ")));
        } else if !rpm.is_empty() {
            parts.push("fans: no reading".into());
        }
        self.line = if parts.is_empty() { "no sensors readable".into() } else { parts.join("   ") };
    }
}
