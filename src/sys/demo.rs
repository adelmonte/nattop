//! Fake system for `--demo` and the view tests: deterministic, no /proc needed.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc::unbounded_channel;

use super::cpu::Cpu;
use super::disk::{Disk, Mount};
use super::gpu::Gpu;
use super::mem::Mem;
use super::net::{IfKind, Iface, Proto, Socket};
use super::process::{Change, IoClass, IoPrio, Kind, Proc, Tasks};
use super::sensors::{Battery, Pressure, Sensors, Stall, Temp};
use super::{Cmd, Handle, Snapshot};

const GIB: u64 = 1024 * 1024 * 1024;
const MIB: u64 = 1024 * 1024;

/// A plain user process; tests adjust the fields they care about.
pub fn proc(pid: i32, comm: &str, argv0: &str, args: &str) -> Proc {
    Proc {
        pid,
        ppid: 1,
        tgid: pid,
        uid: 1000,
        user: Arc::from("user"),
        kind: Kind::Process,
        state: 'S',
        nice: 0,
        priority: 20,
        realtime: false,
        threads: 1,
        start: 100.0,
        cpu_time: 0.0,
        cpu_pct: 0.0,
        last_cpu: 0,
        rss: 0,
        virt: 0,
        shared: 0,
        mem_pct: 0.0,
        comm: comm.to_string(),
        argv0: argv0.to_string(),
        args: args.to_string(),
        exe_deleted: false,
        io_read: Some(0.0),
        io_write: Some(0.0),
        io_read_total: Some(0),
        io_write_total: Some(0),
        io_wait: None,
        ioprio: Some(IoPrio { class: IoClass::Auto, level: 4 }),
        gpu_pct: Some(0.0),
        gpu_mem: Some(0),
        tty: false,
        change: Change::None,
        mine: true,
    }
}

fn wave(t: u64, period: f64, phase: f64) -> f64 {
    ((t as f64 / period + phase).sin() + 1.0) / 2.0
}

pub fn snapshot(t: u64) -> Snapshot {
    let w = |p: f64, ph: f64| wave(t, p, ph);
    let mut procs = Vec::new();
    let root = |pid, comm: &str, argv0: &str, args: &str| {
        let mut p = proc(pid, comm, argv0, args);
        p.uid = 0;
        p.user = Arc::from("root");
        p.mine = false;
        p
    };
    let mut init = root(1, "init", "/sbin/init", "");
    init.ppid = 0;
    init.rss = 2 * MIB;
    init.cpu_time = 5.7;
    procs.push(init);
    let mut kthreadd = root(2, "kthreadd", "", "");
    kthreadd.ppid = 0;
    kthreadd.kind = Kind::Kernel;
    procs.push(kthreadd);
    let mut kw = root(14, "kworker/0:1-events", "", "");
    kw.ppid = 2;
    kw.kind = Kind::Kernel;
    kw.state = 'I';
    procs.push(kw);
    let mut sv = root(463, "supervisor", "supervisor", "--system --from-init");
    sv.rss = 3 * MIB;
    procs.push(sv);
    let mut udevd = root(497, "udevd", "/usr/bin/udevd", "");
    udevd.ppid = 463;
    udevd.rss = 7 * MIB;
    procs.push(udevd);
    let mut niri = proc(1028, "niri", "niri", "--session");
    niri.ppid = 463;
    niri.state = if t.is_multiple_of(3) { 'R' } else { 'S' };
    niri.cpu_pct = (8.0 + 12.0 * w(7.0, 0.0)) as f32;
    niri.rss = 177 * MIB;
    niri.cpu_time = 80_000.0 + t as f64;
    niri.threads = 12;
    niri.gpu_pct = Some((6.0 + 10.0 * w(5.0, 1.0)) as f32);
    niri.gpu_mem = Some(560 * MIB);
    procs.push(niri);
    let mut ff = proc(25488, "firefox", "/usr/lib/firefox/firefox", "--profile /home/user/.mozilla/firefox/84ha4d8n.default");
    ff.ppid = 1028;
    ff.cpu_pct = (3.0 + 30.0 * w(4.0, 2.0)) as f32;
    ff.rss = 743 * MIB;
    ff.cpu_time = 9_417.0;
    ff.threads = 96;
    ff.io_read = Some(120_000.0 * w(3.0, 0.0));
    ff.io_write = Some(2_400_000.0 * w(6.0, 1.0));
    ff.gpu_pct = Some((2.0 + 6.0 * w(4.0, 0.0)) as f32);
    ff.gpu_mem = Some(210 * MIB);
    procs.push(ff);
    let mut tab = proc(25687, "Isolated Web Co", "/usr/lib/firefox/firefox", "-contentproc -isForBrowser -prefsHandle 0:36477");
    tab.ppid = 25488;
    tab.cpu_pct = (1.0 + 4.0 * w(3.0, 1.0)) as f32;
    tab.rss = 247 * MIB;
    tab.cpu_time = 199.0;
    procs.push(tab);
    let mut pw = proc(1150, "pipewire", "/usr/bin/pipewire", "");
    pw.ppid = 1028;
    pw.nice = -11;
    pw.priority = 9;
    pw.rss = 16 * MIB;
    pw.cpu_pct = 0.4;
    pw.cpu_time = 3_297.0;
    procs.push(pw);
    let mut term = proc(30498, "terminal", "terminal", "");
    term.ppid = 1028;
    term.cpu_pct = 0.5;
    term.rss = 82 * MIB;
    procs.push(term);
    let mut sh = proc(30510, "fish", "/usr/bin/fish", "");
    sh.ppid = 30498;
    sh.rss = 9 * MIB;
    sh.tty = true;
    procs.push(sh);
    let mut me = proc(32036, "nattop", "nattop", "--demo");
    me.ppid = 30510;
    me.state = 'R';
    me.cpu_pct = 0.3;
    me.rss = 12 * MIB;
    me.tty = true;
    me.change = if t < 3 { Change::New } else { Change::None };
    procs.push(me);
    let mut cargo = proc(31000, "cargo", "/usr/bin/cargo", "build --release");
    cargo.ppid = 30510;
    cargo.state = 'D';
    cargo.cpu_pct = (90.0 + 200.0 * w(5.0, 0.5)) as f32;
    cargo.rss = 1200 * MIB;
    cargo.io_read = Some(40_000_000.0 * w(5.0, 0.0));
    cargo.io_write = Some(15_000_000.0 * w(4.0, 2.0));
    cargo.nice = 10;
    cargo.priority = 30;
    cargo.ioprio = Some(IoPrio { class: IoClass::Idle, level: 7 });
    procs.push(cargo);
    let mut zombie = proc(31010, "defunct-helper", "", "");
    zombie.ppid = 31000;
    zombie.state = 'Z';
    procs.push(zombie);
    let mut stopped = proc(31020, "vim", "vim", "notes.md");
    stopped.ppid = 30510;
    stopped.state = 'T';
    stopped.rss = 14 * MIB;
    procs.push(stopped);
    let mut avahi = root(956, "avahi-daemon", "avahi-daemon: running [unix.local]", "");
    avahi.user = Arc::from("avahi");
    avahi.uid = 970;
    procs.push(avahi);
    for p in &mut procs {
        p.tgid = p.pid;
        p.mem_pct = (p.rss as f64 * 100.0 / (31 * GIB) as f64) as f32;
        if p.kind == Kind::Kernel {
            p.io_read = None;
            p.io_write = None;
            p.ioprio = None;
            p.argv0.clear();
        }
    }
    let cores: Vec<f32> = (0..16).map(|i| (100.0 * w(3.0 + i as f64 * 0.3, i as f64)).powf(1.2).min(100.0) as f32 * 0.6).collect();
    let total = cores.iter().sum::<f32>() / cores.len() as f32;
    let addr = |s: &str| s.parse::<SocketAddr>().unwrap();
    let sock = |proto, l: &str, r: Option<&str>, st, pid, name: &str| Socket {
        proto,
        local: addr(l),
        remote: r.map(addr),
        state: st,
        uid: 1000,
        inode: pid as u64,
        pid: Some(pid),
        process: name.into(),
    };
    Snapshot {
        cpu: Cpu {
            total,
            user: total * 0.7,
            system: total * 0.25,
            iowait: total * 0.05,
            freqs: (0..16).map(|i| 800 + ((i * 197) % 3000) as u32).collect(),
            cores,
            model: "Demo CPU 16-core".into(),
            running: 2,
            blocked: 1,
        },
        mem: Mem {
            total: 31 * GIB,
            used: 13 * GIB + (w(9.0, 0.0) * GIB as f64) as u64,
            buffers: 400 * MIB,
            cache: 9 * GIB,
            shared: 900 * MIB,
            available: 16 * GIB,
            swap_total: 8 * GIB,
            swap_used: 300 * MIB,
            zswap: 60 * MIB,
            zswapped: 300 * MIB,
            ..Default::default()
        },
        tasks: Tasks { processes: procs.len() as u32, threads: 3049, kernel: 376 },
        procs,
        load: [0.42, 0.38, 0.30],
        uptime: 3.0 * 86400.0 + 4.0 * 3600.0 + t as f64,
        boot_time: 1_796_000_339,
        disks: vec![Disk {
            name: "nvme0n1".into(),
            model: "Demo NVMe 1TB".into(),
            size: 1000 * GIB,
            read_bps: 40_000_000.0 * w(5.0, 0.0),
            write_bps: 17_000_000.0 * w(4.0, 2.0),
            busy: (30.0 * w(5.0, 0.0)) as f32,
        }],
        mounts: vec![
            Mount { device: "/dev/nvme0n1p2".into(), path: "/".into(), fs: "btrfs".into(), total: 950 * GIB, used: 410 * GIB, avail: 530 * GIB },
            Mount { device: "/dev/nvme0n1p1".into(), path: "/boot".into(), fs: "vfat".into(), total: GIB, used: 180 * MIB, avail: 820 * MIB },
        ],
        ifaces: vec![
            Iface {
                name: "wlan0".into(),
                kind: IfKind::Wifi,
                up: true,
                rx_bps: 2_000_000.0 * w(3.0, 0.0),
                tx_bps: 180_000.0 * w(2.0, 1.0),
                rx_total: 12 * GIB,
                tx_total: GIB,
                errors: 0,
                drops: 3,
                addrs: vec!["192.168.1.23".parse().unwrap(), "fe80::1c2:3ff:fe44:5566".parse().unwrap()],
                speed_mbps: None,
                wifi: Some((82, -52)),
            },
            Iface {
                name: "tailscale0".into(),
                kind: IfKind::Vpn,
                up: true,
                rx_bps: 1200.0,
                tx_bps: 800.0,
                rx_total: 300 * MIB,
                tx_total: 120 * MIB,
                errors: 0,
                drops: 0,
                addrs: vec!["100.64.0.7".parse().unwrap()],
                speed_mbps: None,
                wifi: None,
            },
            Iface {
                name: "lo".into(),
                kind: IfKind::Loopback,
                up: true,
                rx_bps: 300.0,
                tx_bps: 300.0,
                rx_total: 50 * MIB,
                tx_total: 50 * MIB,
                errors: 0,
                drops: 0,
                addrs: vec!["127.0.0.1".parse().unwrap()],
                speed_mbps: None,
                wifi: None,
            },
        ],
        sockets: Some(vec![
            sock(Proto::Tcp, "192.168.1.23:51234", Some("140.82.112.3:443"), "connected", 25488, "firefox"),
            sock(Proto::Tcp, "192.168.1.23:51240", Some("151.101.1.69:443"), "connected", 25488, "firefox"),
            sock(Proto::Tcp, "127.0.0.1:41367", None, "listening", 30498, "terminal"),
            sock(Proto::Udp, "0.0.0.0:5353", None, "open", 956, "avahi-daemon"),
            sock(Proto::Tcp, "192.168.1.23:44100", Some("1.1.1.1:853"), "time-wait", 31000, "cargo"),
        ]),
        fds_partial: true,
        gpu: Some(Gpu {
            name: "Demo GPU".into(),
            driver: "xe".into(),
            busy: (10.0 + 20.0 * w(5.0, 1.0)) as f32,
            freq_mhz: Some(900),
            max_freq_mhz: Some(2500),
            vram_used: None,
            vram_total: None,
            engines: vec![("3D / render".into(), (8.0 + 16.0 * w(5.0, 1.0)) as f32), ("Video decode".into(), 0.0), ("Copy (blitter)".into(), 0.4)],
        }),
        sensors: Sensors {
            temps: vec![
                Temp { chip: "coretemp".into(), label: "Package id 0".into(), celsius: (48.0 + 10.0 * w(6.0, 0.0)) as f32, high: Some(100.0), crit: Some(110.0) },
                Temp { chip: "nvme".into(), label: "Composite".into(), celsius: 41.0, high: Some(84.0), crit: Some(90.0) },
            ],
            fans: vec![],
            battery: Some(Battery { percent: 87.0, status: "Discharging".into(), watts: Some(12.4), health: Some(94.0), cycles: Some(112), time_left: Some(5 * 3600 + 1200), charge_limit: Some(80) }),
            on_ac: Some(false),
            cpu: Some(Pressure { some: Stall { avg10: 1.2, avg60: 0.6, avg300: 0.2 }, full: None }),
            memory: Some(Pressure { some: Stall::default(), full: Some(Stall::default()) }),
            io: Some(Pressure { some: Stall { avg10: 4.5, avg60: 2.0, avg300: 0.8 }, full: Some(Stall { avg10: 3.1, avg60: 1.0, avg300: 0.3 }) }),
        },
        hostname: "demo".into(),
        kernel: "6.0.0-demo".into(),
    }
}

pub fn spawn(interval: Duration) -> Handle {
    let (tx, rx) = std::sync::mpsc::channel::<Cmd>();
    let (stx, srx) = unbounded_channel();
    std::thread::spawn(move || {
        let mut t = 0;
        let mut interval = interval;
        loop {
            if stx.send(Box::new(snapshot(t))).is_err() {
                return;
            }
            t += 1;
            match rx.recv_timeout(interval) {
                Ok(Cmd::Interval(d)) => interval = d,
                Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
            }
        }
    });
    Handle { tx, rx: srx }
}
