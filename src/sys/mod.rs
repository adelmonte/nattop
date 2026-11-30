//! System sampling. A background thread reads /proc and /sys every interval
//! and sends a [`Snapshot`] to the UI. Rates and percentages are worked out
//! here, so the UI only has to sort and format.

pub mod control;
pub mod cpu;
pub mod demo;
pub mod details;
pub mod disk;
pub mod gpu;
pub mod mem;
pub mod net;
pub mod process;
pub mod sensors;
pub mod users;
pub mod util;

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use cpu::Cpu;
use disk::{Disk, Mount};
use gpu::Gpu;
use mem::Mem;
use net::{Iface, Socket};
use process::{Kind, Proc, Tasks};
use sensors::Sensors;

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub cpu: Cpu,
    pub mem: Mem,
    pub procs: Vec<Proc>,
    pub tasks: Tasks,
    pub load: [f32; 3],
    pub uptime: f64,
    /// Unix time the machine booted.
    pub boot_time: i64,
    pub disks: Vec<Disk>,
    pub mounts: Vec<Mount>,
    pub ifaces: Vec<Iface>,
    /// Only collected while the Network tab is open.
    pub sockets: Option<Vec<Socket>>,
    /// Some processes' open files couldn't be read (not root).
    pub fds_partial: bool,
    pub gpu: Option<Gpu>,
    pub sensors: Sensors,
    pub hostname: String,
    pub kernel: String,
}

impl Snapshot {
    pub fn net_rx(&self) -> f64 {
        self.ifaces.iter().filter(|i| i.kind != net::IfKind::Loopback).map(|i| i.rx_bps).sum()
    }
    pub fn net_tx(&self) -> f64 {
        self.ifaces.iter().filter(|i| i.kind != net::IfKind::Loopback).map(|i| i.tx_bps).sum()
    }
    /// Disk totals over whole devices, skipping device-mapper/md layers so
    /// encrypted or RAID I/O isn't counted twice.
    pub fn disk_read(&self) -> f64 {
        self.disks.iter().filter(|d| !d.name.starts_with("dm-") && !d.name.starts_with("md") && !d.name.starts_with("zram")).map(|d| d.read_bps).sum()
    }
    pub fn disk_write(&self) -> f64 {
        self.disks.iter().filter(|d| !d.name.starts_with("dm-") && !d.name.starts_with("md") && !d.name.starts_with("zram")).map(|d| d.write_bps).sum()
    }
}

/// Optional, more expensive data the UI currently needs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wants {
    pub sockets: bool,
    pub gpu_clients: bool,
    pub threads: bool,
    pub highlight: Duration,
}

pub enum Cmd {
    Interval(Duration),
    Wants(Wants),
    Refresh,
}

pub struct Handle {
    pub tx: Sender<Cmd>,
    pub rx: UnboundedReceiver<Box<Snapshot>>,
}

#[derive(Default)]
struct Sampler {
    cpu: cpu::CpuSampler,
    procs: process::ProcSampler,
    disks: disk::DiskSampler,
    net: net::NetSampler,
    sensors: sensors::SensorSampler,
    gpu: Option<gpu::GpuSampler>,
    boot_time: i64,
    hostname: String,
    kernel: String,
    tick: u64,
    mounts: Vec<Mount>,
    /// GPU client files, rescanned every few seconds (or every tick on the GPU tab).
    drm_fds: Vec<(i32, String)>,
}

struct FdScan {
    sockets: HashMap<u64, (i32, String)>,
    drm: Vec<(i32, String)>,
    partial: bool,
}

/// One pass over every process's open files, collecting socket inodes and
/// DRM (GPU) file descriptors.
fn scan_fds(procs: &[Proc], sockets: bool, drm: bool) -> FdScan {
    let mut out = FdScan { sockets: HashMap::new(), drm: Vec::new(), partial: false };
    for p in procs.iter().filter(|p| p.kind == Kind::Process) {
        let Ok(dir) = std::fs::read_dir(format!("/proc/{}/fd", p.pid)) else {
            out.partial = true;
            continue;
        };
        for e in dir.flatten() {
            let Ok(target) = std::fs::read_link(e.path()) else { continue };
            let t = target.as_os_str().as_encoded_bytes();
            if sockets && let Some(inode) = t.strip_prefix(b"socket:[").and_then(|r| r.strip_suffix(b"]")) {
                if let Some(i) = std::str::from_utf8(inode).ok().and_then(|s| s.parse().ok()) {
                    out.sockets.entry(i).or_insert_with(|| (p.pid, p.comm.clone()));
                }
            } else if drm && t.starts_with(b"/dev/dri/") {
                out.drm.push((p.pid, format!("/proc/{}/fdinfo/{}", p.pid, e.file_name().to_string_lossy())));
            }
        }
    }
    out
}

fn uname() -> (String, String) {
    // SAFETY: zeroed utsname is a valid out-parameter; fields are NUL-terminated.
    let mut u: libc::utsname = unsafe { std::mem::zeroed() };
    if unsafe { libc::uname(&mut u) } != 0 {
        return (String::new(), String::new());
    }
    let s = |f: &[libc::c_char]| unsafe { std::ffi::CStr::from_ptr(f.as_ptr()) }.to_string_lossy().into_owned();
    (s(&u.nodename), s(&u.release))
}

impl Sampler {
    fn new() -> Self {
        let (hostname, kernel) = uname();
        let boot_time = util::read("/proc/stat")
            .and_then(|t| t.lines().find_map(|l| l.strip_prefix("btime ").and_then(|v| v.trim().parse().ok())))
            .unwrap_or(0);
        Self { gpu: gpu::GpuSampler::detect(), boot_time, hostname, kernel, ..Default::default() }
    }

    fn sample(&mut self, w: &Wants) -> Snapshot {
        let cpu = self.cpu.sample();
        let mem = mem::sample();
        let opt = process::Options { threads: w.threads, highlight: w.highlight, mem_total: mem.total };
        let (mut procs, tasks) = self.procs.sample(&opt);
        let rescan_drm = self.gpu.is_some() && (w.gpu_clients || self.tick.is_multiple_of(5));
        let fds = (w.sockets || rescan_drm).then(|| scan_fds(&procs, w.sockets, rescan_drm));
        if let Some(f) = fds.as_ref().filter(|_| rescan_drm) {
            self.drm_fds = f.drm.clone();
        }
        let (gpu, gpu_procs) = match &mut self.gpu {
            Some(g) => {
                let (gpu, gp) = g.sample(Some(&self.drm_fds));
                (Some(gpu), gp.filter(|_| w.gpu_clients))
            }
            None => (None, None),
        };
        if let Some(gp) = gpu_procs {
            for p in &mut procs {
                if p.kind == Kind::Process {
                    let (pct, m) = gp.get(&p.pid).copied().unwrap_or((0.0, 0));
                    p.gpu_pct = Some(pct);
                    p.gpu_mem = Some(m);
                }
            }
        }
        let sockets = w.sockets.then(|| net::sockets(&fds.as_ref().map(|f| f.sockets.clone()).unwrap_or_default()));
        let loadavg = util::read("/proc/loadavg").unwrap_or_default();
        let l: Vec<f32> = loadavg.split_whitespace().take(3).map(|x| x.parse().unwrap_or(0.0)).collect();
        // statfs on every mount each second is wasteful; usage changes slowly.
        if self.tick.is_multiple_of(5) {
            self.mounts = disk::mounts();
        }
        self.tick += 1;
        Snapshot {
            cpu,
            mem,
            procs,
            tasks,
            load: [l.first().copied().unwrap_or(0.0), l.get(1).copied().unwrap_or(0.0), l.get(2).copied().unwrap_or(0.0)],
            uptime: util::read("/proc/uptime").and_then(|t| t.split_whitespace().next()?.parse().ok()).unwrap_or(0.0),
            boot_time: self.boot_time,
            disks: self.disks.sample(),
            mounts: self.mounts.clone(),
            ifaces: self.net.sample(),
            sockets,
            fds_partial: fds.is_some_and(|f| f.partial),
            gpu,
            sensors: self.sensors.sample(),
            hostname: self.hostname.clone(),
            kernel: self.kernel.clone(),
        }
    }
}

/// Start the sampler thread. The first snapshot arrives almost immediately;
/// a second follows quickly so rates are available without waiting a full interval.
pub fn spawn(interval: Duration, wants: Wants) -> Handle {
    let (tx, rx) = std::sync::mpsc::channel();
    let (stx, srx) = unbounded_channel();
    std::thread::Builder::new().name("sampler".into()).spawn(move || run(Sampler::new(), interval, wants, rx, stx)).expect("spawn sampler thread");
    Handle { tx, rx: srx }
}

fn run(mut s: Sampler, mut interval: Duration, mut wants: Wants, rx: Receiver<Cmd>, tx: UnboundedSender<Box<Snapshot>>) {
    let mut first = true;
    loop {
        let snap = s.sample(&wants);
        if tx.send(Box::new(snap)).is_err() {
            return;
        }
        let wait = if first { Duration::from_millis(250) } else { interval };
        first = false;
        let deadline = Instant::now() + wait;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok(Cmd::Interval(d)) => interval = d,
                Ok(Cmd::Wants(w)) => {
                    let more = (w.sockets && !wants.sockets) || (w.gpu_clients && !wants.gpu_clients) || (w.threads && !wants.threads);
                    wants = w;
                    if more {
                        break;
                    }
                }
                Ok(Cmd::Refresh) | Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

#[cfg(test)]
mod bench {
    use super::*;

    /// `cargo test --release sample_cost -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn sample_cost() {
        let mut s = Sampler::new();
        let w = Wants::default();
        s.sample(&w);
        let time = |name: &str, f: &mut dyn FnMut()| {
            let t = Instant::now();
            for _ in 0..20 {
                f();
            }
            println!("{name:>10}: {:?}", t.elapsed() / 20);
        };
        time("cpu", &mut || drop(s.cpu.sample()));
        time("mem", &mut || { mem::sample(); });
        let opt = process::Options { threads: false, highlight: Duration::from_secs(5), mem_total: 1 };
        time("procs", &mut || drop(s.procs.sample(&opt)));
        time("disks", &mut || drop(s.disks.sample()));
        time("net", &mut || drop(s.net.sample()));
        time("sensors", &mut || drop(s.sensors.sample()));
        time("mounts", &mut || drop(disk::mounts()));
        let (procs, _) = s.procs.sample(&opt);
        time("fd scan", &mut || drop(scan_fds(&procs, true, true)));
        time("full", &mut || drop(s.sample(&w)));
    }
}
