//! Human-readable numbers: sizes, rates, durations, times.

/// Binary size with a single-letter unit: `512K`, `177M`, `1.2G`.
/// Returns (number, unit) so callers can colour the unit.
pub fn size_parts(bytes: u64) -> (String, &'static str) {
    const UNITS: [&str; 6] = ["B", "K", "M", "G", "T", "P"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    let n = if i == 0 || v >= 100.0 {
        format!("{v:.0}")
    } else if v >= 10.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    };
    // "1024" would read wider than it is; round up to the next unit instead.
    if n == "1024" && i < UNITS.len() - 1 {
        return ("1.00".into(), UNITS[i + 1]);
    }
    (n, UNITS[i])
}

pub fn size(bytes: u64) -> String {
    let (n, u) = size_parts(bytes);
    format!("{n}{u}")
}

/// Bytes per second: `47K/s`.
pub fn rate(bps: f64) -> String {
    format!("{}/s", size(bps.max(0.0) as u64))
}

/// Coarse duration for uptime and battery: `3d 4h`, `4h 12m`, `12m`, `40s`.
pub fn duration(secs: u64) -> String {
    let (d, h, m) = (secs / 86400, secs % 86400 / 3600, secs % 3600 / 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        format!("{secs}s")
    }
}

/// CPU time like htop: `0:05.70`, `22:11.27`, `3:41:07`, `12d 3h`.
pub fn cpu_time(secs: f64) -> String {
    let total = secs.max(0.0);
    let s = total as u64;
    if s < 3600 {
        format!("{}:{:05.2}", s / 60, total % 60.0)
    } else if s < 100 * 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s % 3600 / 60, s % 60)
    } else {
        duration(s)
    }
}

pub fn pct(v: f32) -> String {
    if (99.95..1000.0).contains(&v) { format!("{v:.0}") } else { format!("{v:.1}") }
}

/// Local wall-clock time of a unix timestamp: `14:05` today, `Nov 28` otherwise.
pub fn start_time(unix: i64, now: i64) -> String {
    let (Some(t), Some(n)) = (local(unix), local(now)) else { return "?".into() };
    if t.tm_year == n.tm_year && t.tm_yday == n.tm_yday {
        format!("{:02}:{:02}", t.tm_hour, t.tm_min)
    } else {
        const MON: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
        format!("{} {:02}", MON[t.tm_mon.clamp(0, 11) as usize], t.tm_mday)
    }
}

/// Full local date and time: `2026-11-29 14:05:09`.
pub fn datetime(unix: i64) -> String {
    match local(unix) {
        Some(t) => format!("{}-{:02}-{:02} {:02}:{:02}:{:02}", t.tm_year + 1900, t.tm_mon + 1, t.tm_mday, t.tm_hour, t.tm_min, t.tm_sec),
        None => "?".into(),
    }
}

fn local(unix: i64) -> Option<libc::tm> {
    // SAFETY: localtime_r writes into our zeroed tm and reads the time_t we pass.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let t = unix as libc::time_t;
    let r = unsafe { libc::localtime_r(&t, &mut tm) };
    (!r.is_null()).then_some(tm)
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(size(0), "0B");
        assert_eq!(size(512 * 1024), "512K");
        assert_eq!(size(177 * 1024 * 1024), "177M");
        assert_eq!(size(1288490188), "1.20G");
        assert_eq!(size(15 * 1024 * 1024 + 300 * 1024), "15.3M");
        assert_eq!(size(1024 * 1024 - 1), "1.00M");
    }

    #[test]
    fn times() {
        assert_eq!(cpu_time(5.7), "0:05.70");
        assert_eq!(cpu_time(1331.27), "22:11.27");
        assert_eq!(cpu_time(13267.0), "3:41:07");
        assert_eq!(duration(3 * 86400 + 4 * 3600 + 5), "3d 4h");
    }
}
