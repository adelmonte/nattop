//! Temperatures and fans (hwmon), battery (power_supply) and pressure stall
//! information (/proc/pressure).

use std::path::{Path, PathBuf};

use super::util::{read, read_i64, read_line, read_u64};

#[derive(Clone, Debug)]
pub struct Temp {
    pub chip: String,
    pub label: String,
    pub celsius: f32,
    pub high: Option<f32>,
    pub crit: Option<f32>,
}

#[derive(Clone, Debug)]
pub struct Fan {
    pub chip: String,
    pub label: String,
    pub rpm: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Battery {
    pub percent: f32,
    pub status: String,
    /// Positive while discharging, negative while charging.
    pub watts: Option<f64>,
    pub health: Option<f32>,
    pub cycles: Option<u64>,
    /// Seconds until empty (discharging) or full (charging).
    pub time_left: Option<u64>,
    pub charge_limit: Option<u8>,
}

/// One PSI line: share of time some (or all) tasks were stalled.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stall {
    pub avg10: f32,
    pub avg60: f32,
    pub avg300: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Pressure {
    pub some: Stall,
    pub full: Option<Stall>,
}

#[derive(Clone, Debug, Default)]
pub struct Sensors {
    pub temps: Vec<Temp>,
    pub fans: Vec<Fan>,
    pub battery: Option<Battery>,
    pub on_ac: Option<bool>,
    pub cpu: Option<Pressure>,
    pub memory: Option<Pressure>,
    pub io: Option<Pressure>,
}

impl Sensors {
    /// The single most representative CPU temperature.
    pub fn cpu_temp(&self) -> Option<f32> {
        let pick = |chip: &str, label: &str| self.temps.iter().find(|t| t.chip == chip && t.label.starts_with(label)).map(|t| t.celsius);
        pick("coretemp", "Package")
            .or_else(|| pick("k10temp", "Tctl"))
            .or_else(|| pick("zenpower", "Tdie"))
            .or_else(|| pick("cpu_thermal", ""))
            .or_else(|| pick("acpitz", ""))
    }
}

fn milli(p: &Path) -> Option<f32> {
    read_i64(p).map(|v| v as f32 / 1000.0)
}

/// Chips that answer instantly; the rest (ACPI, WMI, SMM, drive firmware)
/// can take tens of milliseconds per read, so they're polled less often.
const FAST_CHIPS: &[&str] = &["coretemp", "k10temp", "zenpower", "cpu_thermal", "soc_thermal", "amdgpu", "xe", "i915"];

fn chips() -> Vec<(String, PathBuf)> {
    let mut v: Vec<(String, PathBuf)> = std::fs::read_dir("/sys/class/hwmon")
        .map(|d| d.flatten().map(|e| e.path()).map(|p| (read_line(p.join("name")).unwrap_or_else(|| "hwmon".into()), p)).collect())
        .unwrap_or_default();
    v.sort_by(|a, b| a.1.cmp(&b.1));
    v
}

fn read_chip(chip: &str, c: &Path, temps: &mut Vec<Temp>, fans: &mut Vec<Fan>) {
    let Ok(files) = std::fs::read_dir(c) else { return };
    let mut names: Vec<String> = files.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort_by_key(|n| (n.len(), n.clone()));
    for n in names {
        if let Some(id) = n.strip_prefix("temp").and_then(|r| r.strip_suffix("_input")) {
            let Some(celsius) = milli(&c.join(&n)) else { continue };
            if celsius <= -40.0 || celsius >= 200.0 {
                continue;
            }
            let label = read_line(c.join(format!("temp{id}_label"))).unwrap_or_else(|| if id == "1" { chip.to_string() } else { format!("temp{id}") });
            temps.push(Temp {
                label,
                celsius,
                high: milli(&c.join(format!("temp{id}_max"))).filter(|v| *v > 0.0),
                crit: milli(&c.join(format!("temp{id}_crit"))).filter(|v| *v > 0.0),
                chip: chip.to_string(),
            });
        } else if let Some(id) = n.strip_prefix("fan").and_then(|r| r.strip_suffix("_input")) {
            let Some(rpm) = read_u64(c.join(&n)) else { continue };
            let label = read_line(c.join(format!("fan{id}_label"))).unwrap_or_else(|| format!("Fan {id}"));
            fans.push(Fan { chip: chip.to_string(), label, rpm: rpm as u32 });
        }
    }
}

fn battery() -> (Option<Battery>, Option<bool>) {
    let mut bat = None;
    let mut ac = None;
    let Ok(dir) = std::fs::read_dir("/sys/class/power_supply") else { return (None, None) };
    for e in dir.flatten() {
        let p = e.path();
        match read_line(p.join("type")).as_deref() {
            Some("Mains") => ac = read_u64(p.join("online")).map(|v| v == 1),
            Some("Battery") if bat.is_none() && read_line(p.join("scope")).as_deref() != Some("Device") => {
                let status = read_line(p.join("status")).unwrap_or_default();
                let g = |f: &str| read_u64(p.join(f));
                // Batteries report either charge (µAh, µA) or energy (µWh, µW).
                let volts = g("voltage_now").map(|v| v as f64 / 1e6);
                let watts = g("power_now").map(|v| v as f64 / 1e6).or_else(|| Some(g("current_now")? as f64 / 1e6 * volts?));
                let (now, full, design) = match g("energy_now") {
                    Some(n) => (Some(n), g("energy_full"), g("energy_full_design")),
                    None => (g("charge_now"), g("charge_full"), g("charge_full_design")),
                };
                let rate = g("power_now").or(g("current_now")).filter(|&r| r > 0);
                let time_left = match (status.as_str(), now, full, rate) {
                    ("Discharging", Some(n), _, Some(r)) => Some(n * 3600 / r),
                    ("Charging", Some(n), Some(f), Some(r)) => Some(f.saturating_sub(n) * 3600 / r),
                    _ => None,
                };
                let charging = status == "Charging";
                bat = Some(Battery {
                    percent: g("capacity").map(|v| v as f32).or_else(|| Some(now? as f32 * 100.0 / full? as f32)).unwrap_or(0.0),
                    watts: watts.filter(|w| *w > 0.05).map(|w| if charging { -w } else { w }),
                    health: match (full, design) {
                        (Some(f), Some(d)) if d > 0 => Some(f as f32 * 100.0 / d as f32),
                        _ => None,
                    },
                    cycles: g("cycle_count").filter(|&c| c > 0),
                    time_left,
                    charge_limit: g("charge_control_end_threshold").map(|v| v as u8).filter(|&v| v < 100),
                    status,
                });
            }
            _ => {}
        }
    }
    (bat, ac)
}

pub fn parse_pressure(text: &str) -> Option<Pressure> {
    let line = |kind: &str| -> Option<Stall> {
        let l = text.lines().find(|l| l.starts_with(kind))?;
        let get = |k: &str| l.split_whitespace().find_map(|f| f.strip_prefix(k)).and_then(|v| v.parse().ok()).unwrap_or(0.0);
        Some(Stall { avg10: get("avg10="), avg60: get("avg60="), avg300: get("avg300=") })
    };
    Some(Pressure { some: line("some")?, full: line("full") })
}

/// Slow-to-read sensors: firmware temperatures and fans, battery, AC.
type Slow = (Vec<Temp>, Vec<Fan>, Option<Battery>, Option<bool>);

/// Reads sensors, refreshing the slow ones only every `SLOW_EVERY` calls.
#[derive(Default)]
pub struct SensorSampler {
    chips: Vec<(String, PathBuf)>,
    slow: Option<Slow>,
    calls: u64,
}

const SLOW_EVERY: u64 = 5;

impl SensorSampler {
    pub fn sample(&mut self) -> Sensors {
        if self.chips.is_empty() {
            self.chips = chips();
        }
        if self.slow.is_none() || self.calls.is_multiple_of(SLOW_EVERY) {
            let (mut temps, mut fans) = (Vec::new(), Vec::new());
            for (name, path) in self.chips.iter().filter(|(n, _)| !FAST_CHIPS.contains(&n.as_str())) {
                read_chip(name, path, &mut temps, &mut fans);
            }
            let (bat, ac) = battery();
            self.slow = Some((temps, fans, bat, ac));
        }
        self.calls += 1;
        let (mut temps, mut fans) = (Vec::new(), Vec::new());
        for (name, path) in self.chips.iter().filter(|(n, _)| FAST_CHIPS.contains(&n.as_str())) {
            read_chip(name, path, &mut temps, &mut fans);
        }
        let (st, sf, battery, on_ac) = self.slow.clone().unwrap_or_default();
        temps.extend(st);
        fans.extend(sf);
        let psi = |f: &str| read(format!("/proc/pressure/{f}")).and_then(|t| parse_pressure(&t));
        Sensors { temps, fans, battery, on_ac, cpu: psi("cpu"), memory: psi("memory"), io: psi("io") }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn psi() {
        let p = parse_pressure("some avg10=1.50 avg60=0.01 avg300=0.00 total=499159816\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=0\n").unwrap();
        assert_eq!(p.some.avg10, 1.5);
        assert!(p.full.is_some());
    }
}
