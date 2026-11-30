//! Everything about one process, read on demand for the details popup.

use std::collections::HashMap;

use super::util::read;

#[derive(Clone, Debug, Default)]
pub struct Details {
    pub exe: String,
    pub cwd: String,
    pub cgroup: String,
    /// (key, value) from /proc/<pid>/status, in file order.
    pub status: Vec<(String, String)>,
    pub env: Vec<String>,
    /// (fd, what it points to)
    pub files: Vec<(String, String)>,
    /// (mapped file or region, resident bytes), largest first.
    pub maps: Vec<(String, u64)>,
    pub limits: Vec<String>,
    pub sched: String,
    pub errors: Vec<String>,
}

impl Details {
    pub fn status(&self, key: &str) -> Option<&str> {
        self.status.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
}

fn link(path: String) -> String {
    std::fs::read_link(&path).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| "—".into())
}

pub fn read_details(pid: i32) -> Details {
    let base = format!("/proc/{pid}");
    let mut d = Details { exe: link(format!("{base}/exe")), cwd: link(format!("{base}/cwd")), ..Default::default() };
    d.cgroup = read(format!("{base}/cgroup")).map(|t| t.lines().map(|l| l.splitn(3, ':').nth(2).unwrap_or(l).to_string()).collect::<Vec<_>>().join(" ")).unwrap_or_default();
    d.status = read(format!("{base}/status"))
        .map(|t| t.lines().filter_map(|l| l.split_once(':')).map(|(k, v)| (k.to_string(), v.trim().replace('\t', " "))).collect())
        .unwrap_or_default();
    match std::fs::read(format!("{base}/environ")) {
        Ok(b) => {
            d.env = String::from_utf8_lossy(&b).split('\0').filter(|s| !s.is_empty()).map(String::from).collect();
            d.env.sort();
        }
        Err(_) => d.errors.push("environment: permission denied".into()),
    }
    match std::fs::read_dir(format!("{base}/fd")) {
        Ok(dir) => {
            let mut files: Vec<(u32, String)> = dir
                .flatten()
                .filter_map(|e| {
                    let n: u32 = e.file_name().to_str()?.parse().ok()?;
                    Some((n, link(format!("{base}/fd/{n}"))))
                })
                .collect();
            files.sort();
            d.files = files.into_iter().map(|(n, t)| (n.to_string(), t)).collect();
        }
        Err(_) => d.errors.push("open files: permission denied".into()),
    }
    if let Some(t) = read(format!("{base}/smaps_rollup")).filter(|t| !t.is_empty()) {
        d.status.push(("Rss (rollup)".into(), t.lines().find(|l| l.starts_with("Rss:")).map(|l| l[4..].trim().to_string()).unwrap_or_default()));
    }
    d.maps = maps(pid);
    d.limits = read(format!("{base}/limits")).map(|t| t.lines().map(String::from).collect()).unwrap_or_default();
    d.sched = read(format!("{base}/sched")).and_then(|t| t.lines().find(|l| l.starts_with("policy")).map(|l| l.split(':').nth(1).unwrap_or("").trim().to_string())).map(|p| match p.as_str() {
        "0" => "normal (CFS/EEVDF)".into(),
        "1" => "FIFO (realtime)".into(),
        "2" => "round-robin (realtime)".into(),
        "3" => "batch".into(),
        "5" => "idle".into(),
        "6" => "deadline".into(),
        "7" => "sched_ext".into(),
        other => other.to_string(),
    }).unwrap_or_default();
    d
}

/// Resident memory grouped by mapping, from /proc/<pid>/smaps.
fn maps(pid: i32) -> Vec<(String, u64)> {
    let Some(text) = read(format!("/proc/{pid}/smaps")) else { return Vec::new() };
    let mut by: HashMap<String, u64> = HashMap::new();
    let mut cur = String::new();
    for line in text.lines() {
        let first = line.split_whitespace().next().unwrap_or("");
        if first.contains('-') && first.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
            cur = line.split_whitespace().nth(5).unwrap_or("[anonymous]").to_string();
        } else if let Some(v) = line.strip_prefix("Rss:") {
            let kb: u64 = v.split_whitespace().next().and_then(|x| x.parse().ok()).unwrap_or(0);
            *by.entry(cur.clone()).or_default() += kb * 1024;
        }
    }
    let mut v: Vec<(String, u64)> = by.into_iter().filter(|(_, b)| *b > 0).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v
}
