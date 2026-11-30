//! Block device throughput from /proc/diskstats and mounted filesystem usage.

use std::collections::HashMap;
use std::ffi::CString;
use std::time::Instant;

use super::util::{rate, read, read_line, read_u64, unescape_octal};

#[derive(Clone, Debug, Default)]
pub struct Disk {
    pub name: String,
    pub model: String,
    pub size: u64,
    pub read_bps: f64,
    pub write_bps: f64,
    /// Share of time the device had requests in flight.
    pub busy: f32,
}

#[derive(Clone, Debug, Default)]
pub struct Mount {
    pub device: String,
    pub path: String,
    pub fs: String,
    pub total: u64,
    pub used: u64,
    pub avail: u64,
}

impl Mount {
    pub fn used_pct(&self) -> f32 {
        if self.total == 0 { 0.0 } else { (self.used as f64 * 100.0 / self.total as f64) as f32 }
    }
}

#[derive(Clone, Copy)]
struct Counters {
    read: u64,
    write: u64,
    ticks: u64,
}

#[derive(Default)]
pub struct DiskSampler {
    prev: HashMap<String, Counters>,
    at: Option<Instant>,
}

/// (name, sectors read, sectors written, ms busy) per line.
fn parse_diskstats(text: &str) -> Vec<(String, u64, u64, u64)> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let n = |i: usize| f.get(i).and_then(|x| x.parse().ok()).unwrap_or(0);
            Some(((*f.get(2)?).to_string(), n(5), n(9), n(12)))
        })
        .collect()
}

fn wanted(name: &str) -> bool {
    !(name.starts_with("loop") || name.starts_with("ram") || name.starts_with("fd"))
        && std::path::Path::new(&format!("/sys/block/{name}")).exists()
}

impl DiskSampler {
    pub fn sample(&mut self) -> Vec<Disk> {
        let now = Instant::now();
        let secs = self.at.map(|t| now.duration_since(t).as_secs_f64()).unwrap_or(0.0);
        self.at = Some(now);
        let mut out = Vec::new();
        let mut next = HashMap::new();
        for (name, rs, ws, ticks) in parse_diskstats(&read("/proc/diskstats").unwrap_or_default()) {
            if !wanted(&name) {
                continue;
            }
            let c = Counters { read: rs * 512, write: ws * 512, ticks };
            let p = self.prev.get(&name).copied().unwrap_or(c);
            let model = read_line(format!("/sys/block/{name}/device/model"))
                .or_else(|| read_line(format!("/sys/block/{name}/dm/name")))
                .unwrap_or_default();
            out.push(Disk {
                size: read_u64(format!("/sys/block/{name}/size")).unwrap_or(0) * 512,
                model,
                read_bps: rate(c.read, p.read, secs),
                write_bps: rate(c.write, p.write, secs),
                busy: if secs > 0.0 { (rate(c.ticks, p.ticks, secs) / 10.0).min(100.0) as f32 } else { 0.0 },
                name: name.clone(),
            });
            next.insert(name, c);
        }
        // Empty card readers and unset zram devices report a size of 0.
        out.retain(|d| d.size > 0);
        self.prev = next;
        out
    }
}

const REAL_FS: &[&str] = &["ext2", "ext3", "ext4", "xfs", "btrfs", "f2fs", "vfat", "exfat", "ntfs", "ntfs3", "zfs", "bcachefs", "jfs", "reiserfs", "fuseblk", "nfs", "nfs4", "cifs", "smb3"];

pub fn mounts() -> Vec<Mount> {
    let mut out: Vec<Mount> = Vec::new();
    for line in read("/proc/self/mounts").unwrap_or_default().lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 3 || !REAL_FS.contains(&f[2]) {
            continue;
        }
        let (device, path) = (unescape_octal(f[0]), unescape_octal(f[1]));
        // btrfs subvolumes mount the same device many times; keep the shortest path.
        if let Some(m) = out.iter_mut().find(|m| m.device == device) {
            if path.len() < m.path.len() {
                m.path = path;
            }
            continue;
        }
        let Some((total, free, avail)) = statvfs(&path) else { continue };
        out.push(Mount { device, path, fs: f[2].to_string(), total, used: total.saturating_sub(free), avail });
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// (total, free, available to unprivileged users) in bytes.
fn statvfs(path: &str) -> Option<(u64, u64, u64)> {
    let c = CString::new(path).ok()?;
    // SAFETY: zeroed statvfs is a valid out-parameter; `c` is NUL-terminated.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let bs = s.f_frsize as u64;
    Some((s.f_blocks as u64 * bs, s.f_bfree as u64 * bs, s.f_bavail as u64 * bs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diskstats() {
        let v = parse_diskstats(" 259       0 nvme0n1 1000 5 2048 300 400 6 4096 500 0 900 800 0 0 0 0\n");
        assert_eq!(v, vec![("nvme0n1".to_string(), 2048, 4096, 900)]);
    }
}
