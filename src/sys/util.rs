//! Small helpers for reading kernel text files.

use std::path::Path;

/// Whole file as a string, or None if it can't be read (gone, no permission).
pub fn read(path: impl AsRef<Path>) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

/// First line of a file, trimmed.
pub fn read_line(path: impl AsRef<Path>) -> Option<String> {
    read(path).map(|s| s.lines().next().unwrap_or("").trim().to_string())
}

pub fn read_u64(path: impl AsRef<Path>) -> Option<u64> {
    read_line(path)?.parse().ok()
}

pub fn read_i64(path: impl AsRef<Path>) -> Option<i64> {
    read_line(path)?.parse().ok()
}

/// Kernel clock ticks per second (USER_HZ), used by /proc/<pid>/stat times.
pub fn clk_tck() -> f64 {
    // SAFETY: sysconf has no preconditions.
    let v = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if v > 0 { v as f64 } else { 100.0 }
}

pub fn page_size() -> u64 {
    // SAFETY: sysconf has no preconditions.
    let v = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if v > 0 { v as u64 } else { 4096 }
}

/// Rate per second from two counter readings; counter resets give 0.
pub fn rate(now: u64, prev: u64, secs: f64) -> f64 {
    if secs <= 0.0 { 0.0 } else { now.saturating_sub(prev) as f64 / secs }
}

/// Decode the octal escapes the kernel uses in mount paths (`\040` = space).
pub fn unescape_octal(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && i + 3 < b.len()
            && let Some(oct) = s.get(i + 1..i + 4)
            && let Ok(v) = u8::from_str_radix(oct, 8)
        {
            out.push(v);
            i += 4;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn octal() {
        assert_eq!(unescape_octal(r"/mnt/my\040disk"), "/mnt/my disk");
        assert_eq!(unescape_octal("/plain"), "/plain");
        assert_eq!(unescape_octal(r"/end\04"), r"/end\04");
    }

    #[test]
    fn rates() {
        assert_eq!(rate(200, 100, 2.0), 50.0);
        assert_eq!(rate(5, 100, 1.0), 0.0);
    }
}
