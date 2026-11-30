//! Processes (and, on request, their threads) from /proc/<pid>.
//!
//! CPU% and I/O rates are deltas against the previous sample, keyed by pid
//! and start time so a recycled pid never inherits someone else's counters.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::users::{current_uid, Users};
use super::util::{clk_tck, page_size, read, read_u64};

/// Set in /proc/<pid>/stat flags for kernel threads.
const PF_KTHREAD: u64 = 0x0020_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Process,
    Thread,
    Kernel,
}

/// Recently started or exited processes are highlighted for a few seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    None,
    New,
    Exiting,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IoClass {
    /// No class set: the kernel derives best-effort from the nice value.
    Auto,
    Realtime,
    BestEffort,
    Idle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IoPrio {
    pub class: IoClass,
    /// 0 (highest) to 7 (lowest).
    pub level: u8,
}

impl IoPrio {
    pub fn label(&self) -> String {
        match self.class {
            IoClass::Realtime => format!("realtime {}", self.level),
            IoClass::BestEffort | IoClass::Auto => format!("normal {}", self.level),
            IoClass::Idle => "idle".into(),
        }
    }

    /// Lower is more important; used for sorting.
    pub fn rank(&self) -> u8 {
        match self.class {
            IoClass::Realtime => self.level,
            IoClass::BestEffort | IoClass::Auto => 8 + self.level,
            IoClass::Idle => 16,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Proc {
    pub pid: i32,
    pub ppid: i32,
    /// Owning process for threads; equal to pid otherwise.
    pub tgid: i32,
    pub uid: u32,
    pub user: Arc<str>,
    pub kind: Kind,
    pub state: char,
    pub nice: i32,
    pub priority: i32,
    pub realtime: bool,
    pub threads: u32,
    /// Seconds after boot.
    pub start: f64,
    pub cpu_time: f64,
    /// 100 = one full core.
    pub cpu_pct: f32,
    pub last_cpu: i32,
    pub rss: u64,
    pub virt: u64,
    pub shared: u64,
    pub mem_pct: f32,
    pub comm: String,
    pub argv0: String,
    pub args: String,
    pub exe_deleted: bool,
    pub io_read: Option<f64>,
    pub io_write: Option<f64>,
    pub io_read_total: Option<u64>,
    pub io_write_total: Option<u64>,
    /// Share of time spent waiting for disk I/O (needs kernel.task_delayacct).
    pub io_wait: Option<f32>,
    pub ioprio: Option<IoPrio>,
    pub gpu_pct: Option<f32>,
    pub gpu_mem: Option<u64>,
    pub tty: bool,
    pub change: Change,
    pub mine: bool,
}

impl Proc {
    pub fn state_word(&self) -> &'static str {
        state_word(self.state)
    }

    pub fn io_rate(&self) -> Option<f64> {
        match (self.io_read, self.io_write) {
            (None, None) => None,
            (r, w) => Some(r.unwrap_or(0.0) + w.unwrap_or(0.0)),
        }
    }

    /// Split the command for display: (path prefix, program name, the rest).
    pub fn command_parts(&self, full_path: bool) -> (&str, &str, String) {
        if self.argv0.is_empty() {
            return ("", &self.comm, String::new());
        }
        let a = self.argv0.as_str();
        // Some programs rewrite argv[0] into a title ("avahi-daemon: running"),
        // so only look for the path separator before the first space.
        let head_end = a.find(' ').unwrap_or(a.len());
        let base = a[..head_end].rfind('/').map(|i| i + 1).unwrap_or(0);
        let name_end = a[base..].find([' ', ':']).map(|i| base + i).unwrap_or(a.len());
        let prefix = if full_path { &a[..base] } else { "" };
        let mut rest = a[name_end..].to_string();
        if !self.args.is_empty() {
            rest.push(' ');
            rest.push_str(&self.args);
        }
        (prefix, &a[base..name_end], rest)
    }

    /// Everything a search or filter should match against.
    pub fn haystack(&self) -> String {
        format!("{} {} {} {} {}", self.pid, self.user, self.comm, self.argv0, self.args)
    }
}

pub fn state_word(c: char) -> &'static str {
    match c {
        'R' => "running",
        'S' => "sleeping",
        'D' => "disk wait",
        'Z' => "zombie",
        'T' => "stopped",
        't' => "traced",
        'X' | 'x' => "dead",
        'I' => "idle",
        'W' => "paging",
        'P' => "parked",
        _ => "unknown",
    }
}

/// What each state means, for help and the details popup.
pub fn state_explained(c: char) -> &'static str {
    match c {
        'R' => "on a CPU right now, or ready and waiting for one",
        'S' => "waiting for something (input, a timer, the network); normal for most processes",
        'D' => "waiting on disk or a driver and can't be interrupted; many of these means slow storage",
        'Z' => "finished, but its parent hasn't collected the exit status yet; uses no resources",
        'T' => "paused, e.g. by Ctrl-Z or SIGSTOP; send CONT to resume",
        't' => "paused by a debugger",
        'I' => "an idle kernel thread",
        _ => "",
    }
}

#[derive(Clone, Debug, Default)]
pub struct Tasks {
    pub processes: u32,
    pub threads: u32,
    pub kernel: u32,
}

struct Prev {
    start: u64,
    ticks: u64,
    read: Option<u64>,
    write: Option<u64>,
    blkio: u64,
}

struct Cmd {
    start: u64,
    comm: String,
    argv0: String,
    args: String,
}

/// Fields from /proc/<pid>/stat that we use.
#[derive(Debug, Default, PartialEq)]
pub struct Stat {
    pub comm: String,
    pub state: char,
    pub ppid: i32,
    pub tty: i32,
    pub flags: u64,
    pub utime: u64,
    pub stime: u64,
    pub priority: i64,
    pub nice: i64,
    pub threads: u32,
    pub start: u64,
    pub vsize: u64,
    pub rss_pages: u64,
    pub processor: i32,
    pub rt_priority: u32,
    pub blkio: u64,
}

pub fn parse_stat(text: &str) -> Option<Stat> {
    // comm can contain spaces and parentheses; it ends at the last ')'.
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    let comm = text.get(open + 1..close)?.to_string();
    let f: Vec<&str> = text.get(close + 1..)?.split_whitespace().collect();
    let n = |i: usize| f.get(i).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
    let u = |i: usize| f.get(i).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
    Some(Stat {
        comm,
        state: f.first()?.chars().next()?,
        ppid: n(1) as i32,
        tty: n(4) as i32,
        flags: u(6),
        utime: u(11),
        stime: u(12),
        priority: n(15),
        nice: n(16),
        threads: n(17) as u32,
        start: u(19),
        vsize: u(20),
        rss_pages: u(21),
        processor: n(36) as i32,
        rt_priority: n(37) as u32,
        blkio: u(39),
    })
}

/// (argv0, remaining args joined by spaces).
pub fn parse_cmdline(raw: &[u8]) -> (String, String) {
    let s = String::from_utf8_lossy(raw);
    let mut parts = s.trim_end_matches('\0').split('\0');
    let argv0 = parts.next().unwrap_or("").to_string();
    let args = parts.collect::<Vec<_>>().join(" ");
    (argv0, args.replace(['\n', '\t'], " "))
}

fn parse_io(text: &str) -> (Option<u64>, Option<u64>) {
    let mut r = None;
    let mut w = None;
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("read_bytes:") {
            r = v.trim().parse().ok();
        } else if let Some(v) = line.strip_prefix("write_bytes:") {
            w = v.trim().parse().ok();
        }
    }
    (r, w)
}

pub fn get_ioprio(pid: i32) -> Option<IoPrio> {
    // SAFETY: ioprio_get(IOPRIO_WHO_PROCESS, pid) only reads kernel state.
    let v = unsafe { libc::syscall(libc::SYS_ioprio_get, 1, pid) };
    if v < 0 {
        return None;
    }
    let class = match v >> 13 {
        1 => IoClass::Realtime,
        2 => IoClass::BestEffort,
        3 => IoClass::Idle,
        _ => IoClass::Auto,
    };
    Some(IoPrio { class, level: (v & 0x1fff) as u8 })
}

pub struct ProcSampler {
    prev: HashMap<i32, Prev>,
    cmds: HashMap<i32, Cmd>,
    first_seen: HashMap<i32, Instant>,
    last: Vec<Proc>,
    ghosts: Vec<(Proc, Instant)>,
    users: Users,
    tck: f64,
    page: u64,
    me: u32,
    delayacct: bool,
    last_at: Option<Instant>,
    /// When the first sample was taken: everything seen then was already running.
    first_at: Option<Instant>,
}

impl Default for ProcSampler {
    fn default() -> Self {
        Self {
            prev: HashMap::new(),
            cmds: HashMap::new(),
            first_seen: HashMap::new(),
            last: Vec::new(),
            ghosts: Vec::new(),
            users: Users::load(),
            tck: clk_tck(),
            page: page_size(),
            me: current_uid(),
            delayacct: read_u64("/proc/sys/kernel/task_delayacct").unwrap_or(0) == 1,
            last_at: None,
            first_at: None,
        }
    }
}

pub struct Options {
    pub threads: bool,
    pub highlight: Duration,
    pub mem_total: u64,
}

impl ProcSampler {
    pub fn sample(&mut self, opt: &Options) -> (Vec<Proc>, Tasks) {
        let now = Instant::now();
        let secs = self.last_at.map(|t| now.duration_since(t).as_secs_f64()).unwrap_or(0.0);
        let first_at = *self.first_at.get_or_insert(now);
        self.last_at = Some(now);

        let mut procs = Vec::with_capacity(self.last.len() + 16);
        let mut tasks = Tasks::default();
        let mut next_prev = HashMap::with_capacity(self.prev.len());
        let Ok(dir) = std::fs::read_dir("/proc") else { return (procs, tasks) };
        for e in dir.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<i32>().ok()) else { continue };
            let Some(p) = self.read_one(pid, pid, secs, opt, &mut next_prev) else { continue };
            match p.kind {
                Kind::Kernel => tasks.kernel += 1,
                _ => {
                    tasks.processes += 1;
                    tasks.threads += p.threads.saturating_sub(1);
                }
            }
            if opt.threads && p.kind == Kind::Process && p.threads > 1 {
                self.read_threads(&p, secs, opt, &mut next_prev, &mut procs);
            }
            procs.push(p);
        }
        self.prev = next_prev;

        // Highlight new arrivals and keep the departed around briefly.
        let alive: HashSet<i32> = procs.iter().map(|p| p.pid).collect();
        self.first_seen.retain(|pid, _| alive.contains(pid));
        self.cmds.retain(|pid, _| alive.contains(pid));
        for p in &mut procs {
            let seen = *self.first_seen.entry(p.pid).or_insert(now);
            if seen > first_at && !opt.highlight.is_zero() && now.duration_since(seen) < opt.highlight {
                p.change = Change::New;
            }
        }
        if !opt.highlight.is_zero() {
            for p in self.last.drain(..) {
                if !alive.contains(&p.pid) && p.change != Change::Exiting {
                    let mut g = p;
                    g.change = Change::Exiting;
                    g.cpu_pct = 0.0;
                    g.io_read = g.io_read.map(|_| 0.0);
                    g.io_write = g.io_write.map(|_| 0.0);
                    self.ghosts.push((g, now));
                }
            }
            self.ghosts.retain(|(g, at)| now.duration_since(*at) < opt.highlight && !alive.contains(&g.pid));
        } else {
            self.ghosts.clear();
        }
        self.last = procs.clone();
        procs.extend(self.ghosts.iter().map(|(g, _)| g.clone()));
        (procs, tasks)
    }

    fn read_one(&mut self, pid: i32, tgid: i32, secs: f64, opt: &Options, next: &mut HashMap<i32, Prev>) -> Option<Proc> {
        let base = if pid == tgid { format!("/proc/{pid}") } else { format!("/proc/{tgid}/task/{pid}") };
        let st = parse_stat(&read(format!("{base}/stat"))?)?;
        let uid = std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(&base).ok()?);
        let kind = if pid != tgid {
            Kind::Thread
        } else if st.flags & PF_KTHREAD != 0 || st.ppid == 2 || pid == 2 {
            Kind::Kernel
        } else {
            Kind::Process
        };
        let ticks = st.utime + st.stime;
        let (io_r, io_w) = if kind == Kind::Process { read(format!("{base}/io")).map(|t| parse_io(&t)).unwrap_or((None, None)) } else { (None, None) };
        let prev = self.prev.get(&pid).filter(|p| p.start == st.start);
        let cpu_pct = match prev {
            Some(p) if secs > 0.0 => (ticks.saturating_sub(p.ticks) as f64 / self.tck / secs * 100.0) as f32,
            _ => 0.0,
        };
        let r = |now: Option<u64>, before: Option<Option<u64>>| match (now, before.flatten()) {
            (Some(n), Some(b)) if secs > 0.0 => Some(super::util::rate(n, b, secs)),
            (Some(_), _) => Some(0.0),
            _ => None,
        };
        let io_read = r(io_r, prev.map(|p| p.read));
        let io_write = r(io_w, prev.map(|p| p.write));
        let io_wait = if self.delayacct && kind == Kind::Process {
            Some(match prev {
                Some(p) if secs > 0.0 => (st.blkio.saturating_sub(p.blkio) as f64 / self.tck / secs * 100.0).min(100.0) as f32,
                _ => 0.0,
            })
        } else {
            None
        };
        next.insert(pid, Prev { start: st.start, ticks, read: io_r, write: io_w, blkio: st.blkio });

        let (rss, virt, shared) = if kind == Kind::Kernel {
            (0, 0, 0)
        } else {
            let statm = read(format!("/proc/{tgid}/statm")).unwrap_or_default();
            let v: Vec<u64> = statm.split_whitespace().map(|x| x.parse().unwrap_or(0)).collect();
            let g = |i: usize| v.get(i).copied().unwrap_or(0) * self.page;
            (g(1), g(0), g(2))
        };

        // Command lines rarely change; re-read only when the program does (exec).
        let (argv0, args) = match self.cmds.get(&pid) {
            Some(c) if c.start == st.start && c.comm == st.comm => (c.argv0.clone(), c.args.clone()),
            _ => {
                let (a0, a) = if kind == Kind::Kernel || kind == Kind::Thread {
                    (String::new(), String::new())
                } else {
                    std::fs::read(format!("{base}/cmdline")).map(|b| parse_cmdline(&b)).unwrap_or_default()
                };
                self.cmds.insert(pid, Cmd { start: st.start, comm: st.comm.clone(), argv0: a0.clone(), args: a.clone() });
                (a0, a)
            }
        };
        let exe_deleted = kind == Kind::Process
            && std::fs::read_link(format!("{base}/exe")).is_ok_and(|p| p.to_string_lossy().ends_with(" (deleted)"));

        Some(Proc {
            pid,
            ppid: if kind == Kind::Thread { tgid } else { st.ppid },
            tgid,
            uid,
            user: self.users.name(uid),
            kind,
            state: st.state,
            nice: st.nice as i32,
            priority: st.priority as i32,
            realtime: st.rt_priority > 0,
            threads: st.threads,
            start: st.start as f64 / self.tck,
            cpu_time: ticks as f64 / self.tck,
            cpu_pct,
            last_cpu: st.processor,
            rss,
            virt,
            shared,
            mem_pct: if opt.mem_total > 0 { (rss as f64 * 100.0 / opt.mem_total as f64) as f32 } else { 0.0 },
            comm: st.comm,
            argv0,
            args,
            exe_deleted,
            io_read,
            io_write,
            io_read_total: io_r,
            io_write_total: io_w,
            io_wait,
            ioprio: if kind == Kind::Kernel { None } else { get_ioprio(pid) },
            gpu_pct: None,
            gpu_mem: None,
            tty: st.tty != 0,
            change: Change::None,
            mine: uid == self.me,
        })
    }

    fn read_threads(&mut self, parent: &Proc, secs: f64, opt: &Options, next: &mut HashMap<i32, Prev>, out: &mut Vec<Proc>) {
        let Ok(dir) = std::fs::read_dir(format!("/proc/{}/task", parent.pid)) else { return };
        for e in dir.flatten() {
            let Some(tid) = e.file_name().to_str().and_then(|s| s.parse::<i32>().ok()) else { continue };
            if tid == parent.pid {
                continue;
            }
            if let Some(mut t) = self.read_one(tid, parent.pid, secs, opt, next) {
                t.rss = parent.rss;
                t.virt = parent.virt;
                t.shared = parent.shared;
                t.mem_pct = parent.mem_pct;
                out.push(t);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT: &str = "1150 (pipe wire) S 1 1150 1150 0 -1 4194560 3442 0 0 0 4210 1247 0 0 9 -11 4 0 2512 128339968 4124 18446744073709551615 1 1 0 0 0 0 0 4096 17663 0 0 0 17 5 0 0 7 0 0 0 0 0 0 0 0 0 0";

    #[test]
    fn stat_fields() {
        let s = parse_stat(STAT).unwrap();
        assert_eq!(s.comm, "pipe wire");
        assert_eq!(s.state, 'S');
        assert_eq!(s.ppid, 1);
        assert_eq!((s.utime, s.stime), (4210, 1247));
        assert_eq!((s.priority, s.nice), (9, -11));
        assert_eq!(s.threads, 4);
        assert_eq!(s.start, 2512);
        assert_eq!(s.rss_pages, 4124);
        assert_eq!(s.processor, 5);
        assert_eq!(s.blkio, 7);
    }

    #[test]
    fn comm_with_parens() {
        let s = parse_stat("42 (a) b) R 1 0 0 0 0 0 0 0 0 0 0 0 0 0 20 0 1 0 5 0 0").unwrap();
        assert_eq!(s.comm, "a) b");
        assert_eq!(s.state, 'R');
    }

    #[test]
    fn cmdline_split() {
        let (a0, a) = parse_cmdline(b"/usr/bin/firefox\0-contentproc\0-isForBrowser\0");
        assert_eq!(a0, "/usr/bin/firefox");
        assert_eq!(a, "-contentproc -isForBrowser");
    }

    fn proc_with(argv0: &str, args: &str) -> Proc {
        crate::sys::demo::proc(1, "x", argv0, args)
    }

    #[test]
    fn command_parts() {
        let p = proc_with("/usr/bin/firefox", "--profile x");
        assert_eq!(p.command_parts(true), ("/usr/bin/", "firefox", " --profile x".to_string()));
        assert_eq!(p.command_parts(false).1, "firefox");
        let p = proc_with("avahi-daemon: running [unix.local]", "");
        assert_eq!(p.command_parts(false), ("", "avahi-daemon", ": running [unix.local]".to_string()));
        let p = proc_with("", "");
        assert_eq!(p.command_parts(false).1, "x");
    }

    #[test]
    fn nothing_is_new_at_launch() {
        let mut s = ProcSampler::default();
        let opt = Options { threads: false, highlight: Duration::from_secs(5), mem_total: 1 };
        let (first, _) = s.sample(&opt);
        std::thread::sleep(Duration::from_millis(50));
        let (procs, _) = s.sample(&opt);
        let old: HashSet<i32> = first.iter().map(|p| p.pid).collect();
        assert!(procs.iter().filter(|p| old.contains(&p.pid)).all(|p| p.change != Change::New));
    }

    #[test]
    fn io_parse() {
        assert_eq!(parse_io("rchar: 5\nread_bytes: 4096\nwrite_bytes: 0\n"), (Some(4096), Some(0)));
    }
}
