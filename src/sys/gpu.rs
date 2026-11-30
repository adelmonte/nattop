//! GPU usage for Intel (xe, i915) and AMD (amdgpu).
//!
//! Whole-GPU busy comes from sysfs (idle residency or gpu_busy_percent),
//! which is cheap enough to read every tick. Per-engine and per-process use
//! comes from DRM fdinfo, which needs a walk over every process's open files,
//! so it is only done while something on screen needs it.
//!
//! fdinfo has two formats: i915/amdgpu report `drm-engine-<name>: <ns>` busy
//! time, while xe reports `drm-cycles-<name>` against `drm-total-cycles-<name>`.
//! htop only understands the first, which is why its GPU meter reads 0% on xe.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use super::util::{read, read_line, read_u64};

#[derive(Clone, Debug, Default)]
pub struct Gpu {
    pub name: String,
    pub driver: String,
    pub busy: f32,
    pub freq_mhz: Option<u32>,
    pub max_freq_mhz: Option<u32>,
    pub vram_used: Option<u64>,
    pub vram_total: Option<u64>,
    /// (engine label, busy %), only filled while fdinfo is being read.
    pub engines: Vec<(String, f32)>,
}

/// Per-process GPU use: pid → (busiest engine %, memory bytes).
pub type GpuProcs = HashMap<i32, (f32, u64)>;

enum Busy {
    /// Directories with idle_residency_ms / rc6_residency_ms files.
    Residency(Vec<PathBuf>),
    Percent(PathBuf),
    None,
}

pub struct GpuSampler {
    card: PathBuf,
    name: String,
    driver: String,
    busy: Busy,
    prev_idle: Option<(Vec<u64>, Instant)>,
    /// (pid, client id, engine) → (busy counter, total counter or timestamp ns)
    prev_clients: HashMap<(i32, u64, String), (u64, u64)>,
    last_busy: f32,
}

fn find_card() -> Option<PathBuf> {
    let mut cards: Vec<PathBuf> = std::fs::read_dir("/sys/class/drm")
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("card") && !n.contains('-')))
        .collect();
    cards.sort();
    // Prefer the card that drives the boot display; otherwise the first one.
    cards.iter().find(|c| read_u64(c.join("device/boot_vga")) == Some(1)).cloned().or_else(|| cards.first().cloned())
}

fn pci_name(dev: &Path) -> String {
    let id = |f: &str| read_line(dev.join(f)).map(|s| s.trim_start_matches("0x").to_lowercase());
    let (Some(v), Some(d)) = (id("vendor"), id("device")) else { return String::new() };
    let vendor = match v.as_str() {
        "8086" => "Intel",
        "1002" => "AMD",
        "10de" => "NVIDIA",
        _ => "",
    };
    for db in ["/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids"] {
        let Some(text) = read(db) else { continue };
        let mut in_vendor = false;
        for line in text.lines() {
            if !line.starts_with('\t') {
                in_vendor = line.starts_with(&v);
            } else if in_vendor && !line.starts_with("\t\t") && line[1..].starts_with(&d) {
                let model = line[1 + d.len()..].trim();
                return format!("{vendor} {model}").trim().to_string();
            }
        }
    }
    format!("{vendor} GPU {d}").trim().to_string()
}

impl GpuSampler {
    pub fn detect() -> Option<Self> {
        let card = find_card()?;
        let dev = card.join("device");
        let driver = std::fs::read_link(dev.join("driver")).ok()?.file_name()?.to_string_lossy().into_owned();
        let busy = match driver.as_str() {
            "xe" => {
                let mut dirs = Vec::new();
                for tile in std::fs::read_dir(&dev).ok()?.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("tile")) {
                    for gt in std::fs::read_dir(tile.path()).into_iter().flatten().flatten() {
                        let d = gt.path().join("gtidle");
                        if d.join("idle_residency_ms").exists() {
                            dirs.push(gt.path());
                        }
                    }
                }
                dirs.sort();
                Busy::Residency(dirs)
            }
            "i915" => {
                let gts: Vec<PathBuf> = std::fs::read_dir(card.join("gt")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.join("rc6_residency_ms").exists()).collect();
                if gts.is_empty() && card.join("power/rc6_residency_ms").exists() { Busy::Residency(vec![card.join("power")]) } else { Busy::Residency(gts) }
            }
            "amdgpu" => Busy::Percent(dev.join("gpu_busy_percent")),
            _ => Busy::None,
        };
        Some(Self { name: pci_name(&dev), card, driver, busy, prev_idle: None, prev_clients: HashMap::new(), last_busy: 0.0 })
    }

    fn idle_ms(&self) -> Option<Vec<u64>> {
        let Busy::Residency(dirs) = &self.busy else { return None };
        dirs.iter()
            .map(|d| read_u64(d.join("gtidle/idle_residency_ms")).or_else(|| read_u64(d.join("rc6_residency_ms"))))
            .collect()
    }

    fn freqs(&self) -> (Option<u32>, Option<u32>) {
        let dev = self.card.join("device");
        let r = |p: PathBuf| read_u64(p).map(|v| v as u32);
        match self.driver.as_str() {
            "xe" => (r(dev.join("tile0/gt0/freq0/act_freq")), r(dev.join("tile0/gt0/freq0/rp0_freq")).or_else(|| r(dev.join("tile0/gt0/freq0/max_freq")))),
            "i915" => (r(self.card.join("gt_act_freq_mhz")), r(self.card.join("gt_RP0_freq_mhz")).or_else(|| r(self.card.join("gt_max_freq_mhz")))),
            "amdgpu" => {
                let cur = read(dev.join("pp_dpm_sclk")).and_then(|t| {
                    t.lines().find(|l| l.ends_with('*')).and_then(|l| l.split_whitespace().nth(1)).and_then(|f| f.trim_end_matches("Mhz").trim_end_matches("MHz").parse().ok())
                });
                (cur, None)
            }
            _ => (None, None),
        }
    }

    /// Whole-GPU numbers; `clients` (open DRM files) adds per-engine and per-process detail.
    pub fn sample(&mut self, clients: Option<&[(i32, String)]>) -> (Gpu, Option<GpuProcs>) {
        let now = Instant::now();
        let (freq_mhz, max_freq_mhz) = self.freqs();
        let mut busy = match &self.busy {
            Busy::Percent(p) => read_u64(p).map(|v| v as f32),
            Busy::Residency(_) => self.idle_ms().and_then(|idle| {
                // Each GT (render, media) idles separately; report the busiest.
                let out = self.prev_idle.as_ref().map(|(prev, at)| {
                    let wall = now.duration_since(*at).as_secs_f64() * 1000.0;
                    idle.iter()
                        .zip(prev)
                        .map(|(i, p)| if wall <= 0.0 { 0.0 } else { (100.0 * (1.0 - i.saturating_sub(*p) as f64 / wall)).clamp(0.0, 100.0) as f32 })
                        .fold(0.0, f32::max)
                });
                self.prev_idle = Some((idle, now));
                out
            }),
            Busy::None => None,
        };
        let dev = self.card.join("device");
        let mut gpu = Gpu {
            name: self.name.clone(),
            driver: self.driver.clone(),
            busy: 0.0,
            freq_mhz,
            max_freq_mhz,
            vram_used: read_u64(dev.join("mem_info_vram_used")),
            vram_total: read_u64(dev.join("mem_info_vram_total")),
            engines: Vec::new(),
        };
        let procs = clients.map(|c| {
            let (engines, procs) = self.read_clients(c);
            gpu.engines = engines;
            procs
        });
        // Engine time from fdinfo is what's actually doing work; idle residency
        // also counts the GPU's wake-up overhead, so it reads high on a quiet desktop.
        if !gpu.engines.is_empty() {
            busy = gpu.engines.iter().map(|e| e.1).reduce(f32::max);
        }
        gpu.busy = busy.unwrap_or(self.last_busy);
        self.last_busy = gpu.busy;
        (gpu, procs)
    }

    /// `fds` are (pid, "/proc/<pid>/fdinfo/<fd>") for every open DRM file.
    fn read_clients(&mut self, fds: &[(i32, String)]) -> (Vec<(String, f32)>, GpuProcs) {
        let now_ns = monotonic_ns();
        let mut next = HashMap::new();
        let mut engines: HashMap<String, f32> = HashMap::new();
        let mut procs: GpuProcs = HashMap::new();
        let mut seen = std::collections::HashSet::new();
        for (pid, path) in fds {
            let Some(text) = read(path) else { continue };
            let info = parse_fdinfo(&text);
            if info.pdev.is_empty() && info.client == 0 {
                continue;
            }
            // Several fds can share one client (dup, fork); count it once per process.
            if !seen.insert((*pid, info.client)) {
                continue;
            }
            let entry = procs.entry(*pid).or_insert((0.0, 0));
            entry.1 += info.mem;
            let mut best = 0.0f32;
            for (eng, busy, total) in info.engines {
                let total = total.unwrap_or(now_ns);
                let key = (*pid, info.client, eng.clone());
                let pct = match self.prev_clients.get(&key) {
                    Some(&(pb, pt)) if total > pt => (busy.saturating_sub(pb) as f64 * 100.0 / (total - pt) as f64).clamp(0.0, 100.0) as f32,
                    _ => 0.0,
                };
                next.insert(key, (busy, total));
                *engines.entry(eng).or_insert(0.0) += pct;
                best = best.max(pct);
            }
            entry.0 += best;
        }
        self.prev_clients = next;
        let mut e: Vec<(String, f32)> = engines.into_iter().map(|(k, v)| (k, v.min(100.0))).collect();
        e.sort_by_key(|(k, _)| engine_order(k));
        let e = e.into_iter().map(|(k, v)| (engine_label(&k).to_string(), v)).collect();
        for v in procs.values_mut() {
            v.0 = v.0.min(100.0);
        }
        (e, procs)
    }
}

fn monotonic_ns() -> u64 {
    // SAFETY: zeroed timespec is a valid out-parameter.
    let mut ts: libc::timespec = unsafe { std::mem::zeroed() };
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

#[derive(Debug, Default)]
pub struct FdInfo {
    pub pdev: String,
    pub client: u64,
    /// (engine, busy counter, Some(total cycles) for xe / None for ns counters)
    pub engines: Vec<(String, u64, Option<u64>)>,
    pub mem: u64,
}

pub fn parse_fdinfo(text: &str) -> FdInfo {
    let mut info = FdInfo::default();
    let mut cycles: HashMap<&str, u64> = HashMap::new();
    let mut totals: HashMap<&str, u64> = HashMap::new();
    let mut capacity: HashMap<&str, u64> = HashMap::new();
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else { continue };
        let v = v.trim();
        let num = || v.split_whitespace().next().and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
        if k == "drm-pdev" {
            info.pdev = v.to_string();
        } else if k == "drm-client-id" {
            info.client = num();
        } else if let Some(e) = k.strip_prefix("drm-engine-capacity-") {
            capacity.insert(e, num());
        } else if let Some(e) = k.strip_prefix("drm-engine-") {
            info.engines.push((e.to_string(), num(), None));
        } else if let Some(e) = k.strip_prefix("drm-total-cycles-") {
            totals.insert(e, num());
        } else if let Some(e) = k.strip_prefix("drm-cycles-") {
            cycles.insert(e, num());
        } else if k.starts_with("drm-resident-") || k.starts_with("drm-memory-") {
            let unit = match v.split_whitespace().nth(1) {
                Some("KiB") => 1024,
                Some("MiB") => 1024 * 1024,
                Some("GiB") => 1024 * 1024 * 1024,
                _ => 1,
            };
            info.mem += num() * unit;
        }
    }
    for (e, c) in cycles {
        info.engines.push((e.to_string(), c, totals.get(e).copied()));
    }
    // Engines with several instances report summed busy time; scale it back.
    for (e, busy, total) in &mut info.engines {
        if total.is_none()
            && let Some(&cap) = capacity.get(e.as_str())
            && cap > 1
        {
            *busy /= cap;
        }
    }
    info.engines.sort();
    info
}

fn engine_order(e: &str) -> u8 {
    match e {
        "rcs" | "render" | "gfx" => 0,
        "ccs" | "compute" => 1,
        "vcs" | "video" | "dec" => 2,
        "vecs" | "video-enhance" | "enc" => 3,
        "bcs" | "copy" => 4,
        _ => 5,
    }
}

pub fn engine_label(e: &str) -> &str {
    match e {
        "rcs" | "render" | "gfx" => "3D / render",
        "ccs" | "compute" => "Compute",
        "vcs" | "video" | "dec" => "Video decode",
        "vecs" | "video-enhance" => "Video enhance",
        "enc" => "Video encode",
        "bcs" | "copy" => "Copy (blitter)",
        "jpeg" => "JPEG",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XE: &str = "pos:\t0\ndrm-driver:\txe\ndrm-client-id:\t7\ndrm-pdev:\t0000:00:02.0\ndrm-total-system:\t0\ndrm-resident-system:\t0\ndrm-total-gtt:\t574948 KiB\ndrm-resident-gtt:\t574948 KiB\ndrm-cycles-rcs:\t13371680622\ndrm-total-cycles-rcs:\t202184220570\ndrm-cycles-bcs:\t416\ndrm-total-cycles-bcs:\t202184220570\n";

    #[test]
    fn xe_cycles_format() {
        let i = parse_fdinfo(XE);
        assert_eq!(i.client, 7);
        assert_eq!(i.mem, 574948 * 1024);
        assert_eq!(i.engines, vec![("bcs".into(), 416, Some(202184220570)), ("rcs".into(), 13371680622, Some(202184220570))]);
    }

    #[test]
    fn i915_ns_format() {
        let i = parse_fdinfo("drm-pdev:\t0000:00:02.0\ndrm-client-id:\t3\ndrm-engine-render:\t1000 ns\ndrm-engine-capacity-video:\t2\ndrm-engine-video:\t400 ns\n");
        assert_eq!(i.engines, vec![("render".into(), 1000, None), ("video".into(), 200, None)]);
    }
}
