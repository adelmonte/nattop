//! Every process-table column in one place: config name, header, width,
//! plain-English description and sort order. Help text, the column picker
//! and the sort picker all read from here, so they can't disagree.

use std::cmp::Ordering;

use crate::sys::process::Proc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Col {
    Pid,
    Ppid,
    User,
    State,
    Nice,
    Priority,
    Threads,
    Cpu,
    MemPct,
    Memory,
    Virtual,
    Shared,
    CpuTime,
    Started,
    Core,
    IoRead,
    IoWrite,
    IoRate,
    IoReadTotal,
    IoWriteTotal,
    IoWait,
    IoPriority,
    Gpu,
    GpuMem,
    Command,
}

pub struct Info {
    /// Name used in config.toml.
    pub key: &'static str,
    pub title: &'static str,
    pub width: u16,
    pub desc: &'static str,
    /// Biggest first is the natural order (CPU, memory); names sort A→Z.
    pub desc_first: bool,
}

impl Col {
    pub const ALL: [Col; 25] = [
        Col::Pid,
        Col::Ppid,
        Col::User,
        Col::State,
        Col::Nice,
        Col::Priority,
        Col::Threads,
        Col::Cpu,
        Col::MemPct,
        Col::Memory,
        Col::Virtual,
        Col::Shared,
        Col::CpuTime,
        Col::Started,
        Col::Core,
        Col::IoRead,
        Col::IoWrite,
        Col::IoRate,
        Col::IoReadTotal,
        Col::IoWriteTotal,
        Col::IoWait,
        Col::IoPriority,
        Col::Gpu,
        Col::GpuMem,
        Col::Command,
    ];

    pub fn info(self) -> Info {
        let i = |key, title, width, desc, desc_first| Info { key, title, width, desc, desc_first };
        match self {
            Col::Pid => i("pid", "PID", 7, "Process ID: the number used to identify (and signal) the process", false),
            Col::Ppid => i("ppid", "Parent", 7, "PID of the process that started this one", false),
            Col::User => i("user", "User", 9, "Account the process runs as", false),
            Col::State => i("state", "State", 9, "running, sleeping (waiting for work), disk wait (blocked on I/O), stopped, zombie (exited, not yet reaped) or idle", false),
            Col::Nice => i("nice", "Nice", 5, "Politeness from -20 to 19: higher = gives way to others, lower = gets more CPU. 0 is normal", false),
            Col::Priority => i("priority", "Priority", 9, "Kernel scheduling priority. 20 is normal, lower runs first, RT = realtime", false),
            Col::Threads => i("threads", "Threads", 8, "Number of threads in the process", true),
            Col::Cpu => i("cpu", "CPU%", 6, "Share of CPU used since the last refresh (see normalize_cpu in config)", true),
            Col::MemPct => i("mem", "Mem%", 5, "Share of total RAM this process has resident", true),
            Col::Memory => i("memory", "Memory", 7, "Resident memory (RSS): RAM actually in use, including shared libraries", true),
            Col::Virtual => i("virtual", "Virtual", 8, "Virtual size: all address space reserved, most of it usually unused", true),
            Col::Shared => i("shared", "Shared", 7, "Part of the resident memory that is shared with other processes (libraries, shm)", true),
            Col::CpuTime => i("cpu_time", "CPU time", 9, "Total CPU time used since the process started", true),
            Col::Started => i("started", "Started", 8, "When the process started (time today, date otherwise)", true),
            Col::Core => i("core", "Core", 5, "CPU core the process last ran on", false),
            Col::IoRead => i("read", "Read/s", 8, "Bytes read from storage per second (cache hits don't count)", true),
            Col::IoWrite => i("write", "Write/s", 8, "Bytes written to storage per second", true),
            Col::IoRate => i("io", "Disk I/O", 9, "Read + write per second", true),
            Col::IoReadTotal => i("read_total", "Read", 8, "Bytes read from storage since start", true),
            Col::IoWriteTotal => i("write_total", "Written", 8, "Bytes written to storage since start", true),
            Col::IoWait => i("io_wait", "I/O wait", 9, "Time spent blocked waiting for disk; needs `sysctl kernel.task_delayacct=1`", true),
            Col::IoPriority => i("io_priority", "I/O prio", 10, "Disk scheduling class and level: realtime, normal 0-7 (0 first) or idle (only when the disk is free)", false),
            Col::Gpu => i("gpu", "GPU%", 5, "Busiest GPU engine this process is using", true),
            Col::GpuMem => i("gpu_mem", "GPU mem", 8, "GPU memory held by this process", true),
            Col::Command => i("command", "Command", 0, "Program name (highlighted) and its arguments", false),
        }
    }

    pub fn from_key(s: &str) -> Option<Col> {
        Col::ALL.iter().copied().find(|c| c.info().key == s)
    }

    pub fn right_aligned(self) -> bool {
        !matches!(self, Col::User | Col::State | Col::Command | Col::IoPriority | Col::Started)
    }

    /// Ascending comparison; the caller reverses for descending.
    pub fn cmp(self, a: &Proc, b: &Proc) -> Ordering {
        let f = |x: f64, y: f64| x.partial_cmp(&y).unwrap_or(Ordering::Equal);
        let o = |x: Option<f64>| x.unwrap_or(-1.0);
        match self {
            Col::Pid => a.pid.cmp(&b.pid),
            Col::Ppid => a.ppid.cmp(&b.ppid),
            Col::User => a.user.cmp(&b.user),
            Col::State => state_rank(a.state).cmp(&state_rank(b.state)),
            Col::Nice => a.nice.cmp(&b.nice),
            Col::Priority => a.priority.cmp(&b.priority),
            Col::Threads => a.threads.cmp(&b.threads),
            Col::Cpu => f(a.cpu_pct as f64, b.cpu_pct as f64),
            Col::MemPct | Col::Memory => a.rss.cmp(&b.rss),
            Col::Virtual => a.virt.cmp(&b.virt),
            Col::Shared => a.shared.cmp(&b.shared),
            Col::CpuTime => f(a.cpu_time, b.cpu_time),
            Col::Started => f(a.start, b.start),
            Col::Core => a.last_cpu.cmp(&b.last_cpu),
            Col::IoRead => f(o(a.io_read), o(b.io_read)),
            Col::IoWrite => f(o(a.io_write), o(b.io_write)),
            Col::IoRate => f(o(a.io_rate()), o(b.io_rate())),
            Col::IoReadTotal => a.io_read_total.cmp(&b.io_read_total),
            Col::IoWriteTotal => a.io_write_total.cmp(&b.io_write_total),
            Col::IoWait => f(o(a.io_wait.map(f64::from)), o(b.io_wait.map(f64::from))),
            Col::IoPriority => a.ioprio.map(|p| p.rank()).cmp(&b.ioprio.map(|p| p.rank())),
            Col::Gpu => f(o(a.gpu_pct.map(f64::from)), o(b.gpu_pct.map(f64::from))),
            Col::GpuMem => a.gpu_mem.cmp(&b.gpu_mem),
            Col::Command => {
                let n = |p: &Proc| p.command_parts(false).1.to_lowercase();
                n(a).cmp(&n(b))
            }
        }
    }
}

/// Most active states first.
fn state_rank(c: char) -> u8 {
    match c {
        'R' => 0,
        'D' => 1,
        'S' => 2,
        'T' | 't' => 3,
        'Z' => 4,
        'I' => 5,
        _ => 6,
    }
}

pub fn parse_list(keys: &[String], warnings: &mut Vec<String>, section: &str) -> Vec<Col> {
    let mut out = Vec::new();
    for k in keys {
        match Col::from_key(k) {
            Some(c) if !out.contains(&c) => out.push(c),
            Some(_) => {}
            None => warnings.push(format!("[{section}] unknown column '{k}'")),
        }
    }
    // The command is what makes a row recognisable; always keep it, last.
    out.retain(|c| *c != Col::Command);
    out.push(Col::Command);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip_and_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for c in Col::ALL {
            assert!(seen.insert(c.info().key));
            assert_eq!(Col::from_key(c.info().key), Some(c));
        }
    }

    #[test]
    fn titles_fit_with_sort_arrow() {
        for c in Col::ALL.iter().filter(|c| **c != Col::Command) {
            assert!(c.info().title.len() < c.info().width as usize, "{:?}", c);
        }
    }

    #[test]
    fn command_always_last() {
        let mut w = Vec::new();
        let v = parse_list(&["command".into(), "pid".into(), "bogus".into()], &mut w, "processes");
        assert_eq!(v, vec![Col::Pid, Col::Command]);
        assert_eq!(w.len(), 1);
    }
}
