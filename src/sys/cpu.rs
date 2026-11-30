//! CPU usage from /proc/stat, per-core clock speed from cpufreq.

use super::util::{read, read_u64};

#[derive(Clone, Copy, Debug, Default)]
struct Times {
    user: u64,
    nice: u64,
    system: u64,
    idle: u64,
    iowait: u64,
    irq: u64,
    softirq: u64,
    steal: u64,
}

impl Times {
    fn total(&self) -> u64 {
        self.user + self.nice + self.system + self.idle + self.iowait + self.irq + self.softirq + self.steal
    }
}

/// Percentages are 0–100.
#[derive(Clone, Debug, Default)]
pub struct Cpu {
    pub total: f32,
    pub user: f32,
    pub system: f32,
    pub iowait: f32,
    pub cores: Vec<f32>,
    /// Current clock per core in MHz (0 when cpufreq is unavailable).
    pub freqs: Vec<u32>,
    pub model: String,
    pub running: u32,
    pub blocked: u32,
}

impl Cpu {
    pub fn avg_freq(&self) -> u32 {
        let live: Vec<u32> = self.freqs.iter().copied().filter(|&f| f > 0).collect();
        if live.is_empty() { 0 } else { live.iter().sum::<u32>() / live.len() as u32 }
    }
}

#[derive(Default)]
pub struct CpuSampler {
    prev: Vec<Times>,
    model: String,
}

struct Parsed {
    times: Vec<Times>,
    running: u32,
    blocked: u32,
}

fn parse_stat(text: &str) -> Parsed {
    let mut times = Vec::new();
    let (mut running, mut blocked) = (0, 0);
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let Some(key) = it.next() else { continue };
        if key.starts_with("cpu") {
            let v: Vec<u64> = it.map(|x| x.parse().unwrap_or(0)).collect();
            let g = |i: usize| v.get(i).copied().unwrap_or(0);
            times.push(Times {
                user: g(0),
                nice: g(1),
                system: g(2),
                idle: g(3),
                iowait: g(4),
                irq: g(5),
                softirq: g(6),
                steal: g(7),
            });
        } else if key == "procs_running" {
            running = it.next().and_then(|x| x.parse().ok()).unwrap_or(0);
        } else if key == "procs_blocked" {
            blocked = it.next().and_then(|x| x.parse().ok()).unwrap_or(0);
        }
    }
    Parsed { times, running, blocked }
}

fn pct(part: u64, total: u64) -> f32 {
    if total == 0 { 0.0 } else { (part as f64 * 100.0 / total as f64).clamp(0.0, 100.0) as f32 }
}

fn model_name() -> String {
    read("/proc/cpuinfo")
        .and_then(|t| t.lines().find(|l| l.starts_with("model name")).and_then(|l| l.split_once(':')).map(|(_, v)| v.trim().to_string()))
        .unwrap_or_default()
}

impl CpuSampler {
    pub fn sample(&mut self) -> Cpu {
        if self.model.is_empty() {
            self.model = model_name();
        }
        let p = parse_stat(&read("/proc/stat").unwrap_or_default());
        let mut out = Cpu { model: self.model.clone(), running: p.running, blocked: p.blocked, ..Default::default() };
        for (i, now) in p.times.iter().enumerate() {
            let prev = self.prev.get(i).copied().unwrap_or_default();
            let total = now.total().saturating_sub(prev.total());
            let idle = (now.idle + now.iowait).saturating_sub(prev.idle + prev.iowait);
            let busy = pct(total.saturating_sub(idle), total);
            if i == 0 {
                out.total = busy;
                out.user = pct((now.user + now.nice).saturating_sub(prev.user + prev.nice), total);
                out.system = pct((now.system + now.irq + now.softirq).saturating_sub(prev.system + prev.irq + prev.softirq), total);
                out.iowait = pct(now.iowait.saturating_sub(prev.iowait), total);
            } else {
                out.cores.push(busy);
                let f = read_u64(format!("/sys/devices/system/cpu/cpu{}/cpufreq/scaling_cur_freq", i - 1)).unwrap_or(0);
                out.freqs.push((f / 1000) as u32);
            }
        }
        self.prev = p.times;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "cpu  100 0 100 800 0 0 0 0 0 0\ncpu0 50 0 50 400 0 0 0 0 0 0\ncpu1 50 0 50 400 0 0 0 0 0 0\nprocs_running 3\nprocs_blocked 1\n";
    const B: &str = "cpu  200 0 200 1000 0 0 0 0 0 0\ncpu0 150 0 50 500 0 0 0 0 0 0\ncpu1 50 0 150 500 0 0 0 0 0 0\n";

    #[test]
    fn parses_and_diffs() {
        let a = parse_stat(A);
        assert_eq!(a.times.len(), 3);
        assert_eq!((a.running, a.blocked), (3, 1));
        let b = parse_stat(B);
        let total = b.times[0].total() - a.times[0].total();
        let idle = b.times[0].idle - a.times[0].idle;
        assert_eq!(pct(total - idle, total), 50.0);
    }
}
