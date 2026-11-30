//! Memory and swap from /proc/meminfo. "Used" follows htop: everything that
//! is not free, not buffers and not reclaimable cache.

use std::collections::HashMap;

use super::util::read;

/// All values in bytes.
#[derive(Clone, Debug, Default)]
pub struct Mem {
    pub total: u64,
    pub used: u64,
    pub buffers: u64,
    pub cache: u64,
    pub shared: u64,
    pub available: u64,
    pub swap_total: u64,
    pub swap_used: u64,
    pub zswap: u64,
    pub zswapped: u64,
    pub dirty: u64,
    pub writeback: u64,
}

impl Mem {
    pub fn used_pct(&self) -> f32 {
        if self.total == 0 { 0.0 } else { (self.used as f64 * 100.0 / self.total as f64) as f32 }
    }
    pub fn swap_pct(&self) -> f32 {
        if self.swap_total == 0 { 0.0 } else { (self.swap_used as f64 * 100.0 / self.swap_total as f64) as f32 }
    }
}

pub fn parse(text: &str) -> Mem {
    let mut m: HashMap<&str, u64> = HashMap::new();
    for line in text.lines() {
        if let Some((k, v)) = line.split_once(':') {
            let kb: u64 = v.split_whitespace().next().and_then(|x| x.parse().ok()).unwrap_or(0);
            m.insert(k.trim(), kb * 1024);
        }
    }
    let g = |k: &str| m.get(k).copied().unwrap_or(0);
    let total = g("MemTotal");
    let free = g("MemFree");
    let buffers = g("Buffers");
    let shared = g("Shmem");
    let cache = (g("Cached") + g("SReclaimable")).saturating_sub(shared);
    let used = total.saturating_sub(free + buffers + cache);
    let swap_total = g("SwapTotal");
    Mem {
        total,
        used,
        buffers,
        cache,
        shared,
        available: g("MemAvailable"),
        swap_total,
        swap_used: swap_total.saturating_sub(g("SwapFree") + g("SwapCached")),
        zswap: g("Zswap"),
        zswapped: g("Zswapped"),
        dirty: g("Dirty"),
        writeback: g("Writeback"),
    }
}

pub fn sample() -> Mem {
    parse(&read("/proc/meminfo").unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn htop_style_used() {
        let m = parse("MemTotal: 1000 kB\nMemFree: 100 kB\nBuffers: 50 kB\nCached: 300 kB\nSReclaimable: 50 kB\nShmem: 100 kB\nSwapTotal: 200 kB\nSwapFree: 150 kB\n");
        assert_eq!(m.cache, 250 * 1024);
        assert_eq!(m.used, 600 * 1024);
        assert_eq!(m.swap_used, 50 * 1024);
    }
}
