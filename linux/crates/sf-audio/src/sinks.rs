//! The sound server's outputs (sinks), and SubFloor's own virtual cable: a null sink named
//! `subfloor_cable` whose monitor other programs (WSJT-X, fldigi) take as their input. Both go
//! through `pactl`, which PipeWire's PulseAudio interface serves on Omarchy.

use std::process::Command;

/// The virtual cable's sink name.
pub const CABLE: &str = "subfloor_cable";

#[derive(Clone, Debug, PartialEq)]
pub struct Sink {
    pub name: String,
    pub description: String,
}

/// The outputs the sound server offers, SubFloor's cable excluded. Empty without `pactl`.
pub fn list() -> Vec<Sink> {
    let Ok(out) = Command::new("pactl").args(["-f", "json", "list", "sinks"]).output() else { return Vec::new() };
    if out.status.success()
        && let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout)
    {
        return parse_json(&v);
    }
    // An older pactl: names only.
    let Ok(out) = Command::new("pactl").args(["list", "short", "sinks"]).output() else { return Vec::new() };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split('\t').nth(1))
        .filter(|n| *n != CABLE)
        .map(|n| Sink { name: n.to_string(), description: n.to_string() })
        .collect()
}

fn parse_json(v: &serde_json::Value) -> Vec<Sink> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let name = s.get("name")?.as_str()?.to_string();
            let description = s.get("description").and_then(|d| d.as_str()).unwrap_or(&name).to_string();
            (name != CABLE).then_some(Sink { name, description })
        })
        .collect()
}

fn cable_exists() -> bool {
    Command::new("pactl")
        .args(["list", "short", "sinks"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().any(|l| l.split('\t').nth(1) == Some(CABLE)))
        .unwrap_or(false)
}

/// Makes the cable if it is not there. Returns the module to unload afterwards (None: it was
/// there already, made by someone else, and is left alone).
pub fn ensure_cable() -> Result<Option<u32>, String> {
    if cable_exists() {
        return Ok(None);
    }
    // PulseAudio and PipeWire quote module properties differently: the forms are tried in turn,
    // the last without a description.
    let forms = [
        "sink_properties=\"device.description='SubFloor Cable'\"",
        "sink_properties=device.description=\"SubFloor Cable\"",
        "sink_properties=device.description=SubFloor-Cable",
    ];
    let mut why = String::new();
    for props in forms {
        let out = Command::new("pactl")
            .args(["load-module", "module-null-sink", &format!("sink_name={CABLE}"), "rate=48000", props])
            .output()
            .map_err(|e| format!("cannot make the SubFloor Cable: pactl is needed ({e}); install libpulse"))?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).trim().parse().ok());
        }
        why = String::from_utf8_lossy(&out.stderr).trim().to_string();
    }
    Err(format!("cannot make the SubFloor Cable: {why}"))
}

pub fn remove_cable(module: u32) {
    let _ = Command::new("pactl").args(["unload-module", &module.to_string()]).output();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_pactl_json() {
        let v: serde_json::Value = serde_json::from_str(
            r#"[{"index":56,"name":"alsa_output.pci-0000_00_1f.3.analog-stereo","description":"Built-in Audio Analog Stereo"},
                {"index":60,"name":"subfloor_cable","description":"SubFloor Cable"}]"#,
        )
        .unwrap();
        assert_eq!(
            parse_json(&v),
            vec![Sink { name: "alsa_output.pci-0000_00_1f.3.analog-stereo".into(), description: "Built-in Audio Analog Stereo".into() }]
        );
    }
}
