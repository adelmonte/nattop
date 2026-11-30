//! Tab bodies other than the plain process list: Disk, Network, GPU, System.

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    buffer::Buffer,
    widgets::{Paragraph, Widget},
    Frame,
};
use unicode_width::UnicodeWidthStr;

use super::{hbar, level, on_selection, size_spans, table};
use crate::app::{App, NetSort, Target};
use crate::fmt;
use crate::sys::net::{self, IfKind};
use crate::sys::sensors::Pressure;
use crate::ui::theme::Theme;
use crate::ui::widgets::{empty_state, fit_line, panel, signal_bars, truncate};

fn lines_in(f: &mut Frame, area: Rect, lines: Vec<Line>) {
    for (i, l) in lines.into_iter().enumerate().take(area.height as usize) {
        f.render_widget(fit_line(l, area.width as usize), Rect::new(area.x, area.y + i as u16, area.width, 1));
    }
}

/// `label ████▌···· 42%` meter.
fn meter<'a>(t: &Theme, label: &str, label_w: usize, pct: f32, cells: usize, text: String) -> Line<'a> {
    let (full, empty) = hbar(pct, cells);
    Line::from(vec![
        Span::styled(format!("{label:<label_w$} "), t.dim()),
        Span::styled(full, level(t, pct)),
        Span::styled(empty.replace(' ', "·"), t.dim()),
        Span::styled(format!(" {text}"), t.text()),
    ])
}

/// Top info panels get at most this share of the body.
fn top_height(body: Rect, wanted: u16) -> u16 {
    wanted.min(body.height.saturating_sub(6) / 2 + 2).max(3).min(body.height)
}

// ---------------------------------------------------------------- disk

pub fn disk(app: &mut App, f: &mut Frame, area: Rect) {
    let t = app.theme.clone();
    let s = &app.snap;
    let n = s.disks.len().max(s.mounts.len()) as u16;
    let [top, rest] = Layout::vertical([Constraint::Length(top_height(area, n + 2)), Constraint::Fill(1)]).areas(area);
    let side = area.width >= 110;
    let (dev_r, fs_r) = if side {
        let [a, b] = Layout::horizontal([Constraint::Fill(1), Constraint::Fill(1)]).areas(top);
        (a, Some(b))
    } else {
        (top, None)
    };

    let b = panel(&t, "Devices", false);
    let inner = b.inner(dev_r);
    f.render_widget(b, dev_r);
    let name_w = s.disks.iter().map(|d| d.name.width()).max().unwrap_or(4).max(4);
    let lines: Vec<Line> = s
        .disks
        .iter()
        .map(|d| {
            let (full, empty) = hbar(d.busy, 6);
            let mut v = vec![
                Span::styled(format!("{:<name_w$} ", d.name), t.text()),
                Span::styled("R ", t.dim()),
                Span::styled(format!("{:>9}", fmt::rate(d.read_bps)), if d.read_bps > 0.0 { t.info() } else { t.dim() }),
                Span::styled("  W ", t.dim()),
                Span::styled(format!("{:>9}", fmt::rate(d.write_bps)), if d.write_bps > 0.0 { Style::default().fg(ratatui::style::Color::Magenta) } else { t.dim() }),
                Span::styled("  busy ", t.dim()),
                Span::styled(full, level(&t, d.busy)),
                Span::styled(empty.replace(' ', "·"), t.dim()),
                Span::styled(format!("{:>4.0}%  ", d.busy), t.text()),
            ];
            v.extend(size_spans(&t, d.size));
            v.push(Span::styled(format!("  {}", d.model), t.dim()));
            Line::from(v)
        })
        .collect();
    if lines.is_empty() {
        lines_in(f, inner, vec![Line::styled("No block devices found", t.dim())]);
    } else {
        lines_in(f, inner, lines);
    }

    if let Some(fs_r) = fs_r {
        let b = panel(&t, "Filesystems", false);
        let inner = b.inner(fs_r);
        f.render_widget(b, fs_r);
        let path_w = s.mounts.iter().map(|m| m.path.width()).max().unwrap_or(4).clamp(4, 24);
        let lines = s
            .mounts
            .iter()
            .map(|m| {
                let (full, empty) = hbar(m.used_pct(), 10);
                let mut v = vec![
                    Span::styled(format!("{:<path_w$} ", truncate(&m.path, path_w)), t.text()),
                    Span::styled(format!("{:<6}", m.fs), t.dim()),
                    Span::styled(full, level(&t, m.used_pct())),
                    Span::styled(empty.replace(' ', "·"), t.dim()),
                    Span::styled(format!("{:>4.0}%  ", m.used_pct()), t.text()),
                ];
                v.extend(size_spans(&t, m.avail));
                v.push(Span::styled(" free of ", t.dim()));
                v.extend(size_spans(&t, m.total));
                Line::from(v)
            })
            .collect();
        lines_in(f, inner, lines);
    }
    table::render(app, f, rest, 1);
}

// ---------------------------------------------------------------- network

pub fn network(app: &mut App, f: &mut Frame, area: Rect) {
    let t = app.theme.clone();
    let ifaces = app.snap.ifaces.clone();
    let [top, rest] = Layout::vertical([Constraint::Length(top_height(area, ifaces.len() as u16 + 2)), Constraint::Fill(1)]).areas(area);
    let b = panel(&t, "Interfaces", false);
    let inner = b.inner(top);
    f.render_widget(b, top);
    let name_w = ifaces.iter().map(|i| i.name.width()).max().unwrap_or(4).max(4);
    let lines = ifaces
        .iter()
        .map(|i| {
            let mut v = vec![
                Span::styled(if i.up { "● " } else { "○ " }, if i.up { t.ok() } else { t.dim() }),
                Span::styled(format!("{:<name_w$} ", i.name), t.text()),
                Span::styled(format!("{:<10} ", i.kind.label()), t.dim()),
                Span::styled("↓", t.info()),
                Span::styled(format!("{:>9}", fmt::rate(i.rx_bps)), if i.rx_bps > 1.0 { t.info() } else { t.dim() }),
                Span::styled("  ↑", Style::default().fg(ratatui::style::Color::Magenta)),
                Span::styled(format!("{:>9}", fmt::rate(i.tx_bps)), if i.tx_bps > 1.0 { Style::default().fg(ratatui::style::Color::Magenta) } else { t.dim() }),
                Span::styled(format!("  total ↓{} ↑{}  ", fmt::size(i.rx_total), fmt::size(i.tx_total)), t.dim()),
            ];
            if let Some((q, dbm)) = i.wifi {
                v.push(signal_bars(q, &t));
                v.push(Span::styled(format!(" {q}% {dbm} dBm  "), t.dim()));
            }
            if let Some(sp) = i.speed_mbps {
                v.push(Span::styled(format!("{sp} Mb/s  "), t.dim()));
            }
            if i.errors + i.drops > 0 {
                v.push(Span::styled(format!("{} errors {} dropped  ", i.errors, i.drops), t.warn()));
            }
            // IPv4 first; link-local IPv6 is rarely what anyone is looking for.
            let mut addrs: Vec<String> = i.addrs.iter().filter(|a| a.is_ipv4()).map(|a| a.to_string()).collect();
            addrs.extend(i.addrs.iter().filter(|a| a.is_ipv6() && !a.to_string().starts_with("fe80")).map(|a| a.to_string()));
            v.push(Span::styled(addrs.join("  "), t.text()));
            if i.kind == IfKind::Loopback {
                v = v.into_iter().map(|s| Span::styled(s.content, t.dim())).collect();
            }
            Line::from(v)
        })
        .collect();
    lines_in(f, inner, lines);
    connections(app, f, rest);
}

fn connections(app: &mut App, f: &mut Frame, area: Rect) {
    let t = app.theme.clone();
    let rows = app.net_rows();
    let Some(socks) = app.snap.sockets.clone() else {
        empty_state(f, area, &t, "Reading connections…", &[]);
        return;
    };
    if area.height < 3 {
        return;
    }
    let listening = socks.iter().filter(|s| s.listening()).count();
    let mut title = format!("Connections · {} open · {listening} listening", socks.len() - listening);
    if app.snap.fds_partial {
        title.push_str(" · run as root to see every owner");
    }
    let b = panel(&t, &title, false);
    let inner = b.inner(area);
    f.render_widget(b, area);

    let widths = [(NetSort::Process, 22u16), (NetSort::Proto, 6), (NetSort::Local, 28), (NetSort::Remote, 34), (NetSort::State, 12)];
    let hstyle = if t.mono { Style::default().add_modifier(Modifier::REVERSED) } else { Style::default().bg(t.accent).fg(ratatui::style::Color::Black) };
    let sstyle = if t.mono { hstyle.add_modifier(Modifier::BOLD) } else { Style::default().bg(t.selection).fg(on_selection(&t)) };
    let header = Rect { height: 1, ..inner };
    f.render_widget(Span::styled(" ".repeat(inner.width as usize), hstyle), header);
    let mut x = inner.x;
    for (col, w) in widths {
        if x >= inner.right() {
            break;
        }
        let mut label = col.title().to_string();
        if app.net.sort == col {
            label.push(if app.net.desc { '▾' } else { '▴' });
        }
        let r = Rect::new(x, inner.y, w.min(inner.right() - x), 1);
        f.render_widget(Span::styled(format!("{label:<w$}", w = w as usize), if app.net.sort == col { sstyle } else { hstyle }), r);
        app.mouse.add(r, Target::NetHeader(col));
        x += w + 1;
    }

    let body = Rect { y: inner.y + 1, height: inner.height - 1, ..inner };
    if rows.is_empty() {
        empty_state(f, body, &t, "No connections", if app.filter.is_some() { &["Esc clears the filter."] } else { &[] });
        return;
    }
    let h = body.height as usize;
    app.net.height = h;
    let sel = app.net.sel.min(rows.len() - 1);
    if sel < app.net.offset {
        app.net.offset = sel;
    } else if sel >= app.net.offset + h {
        app.net.offset = sel + 1 - h;
    }
    app.net.offset = app.net.offset.min(rows.len().saturating_sub(h));
    // Owner name for sockets we can't map to a process (other users' without root).
    let users: std::collections::HashMap<u32, std::sync::Arc<str>> = app.snap.procs.iter().map(|p| (p.uid, p.user.clone())).collect();
    let addr = |a: &std::net::SocketAddr| -> (String, Option<&'static str>) {
        let ip = match a.ip() {
            std::net::IpAddr::V4(v) if v.is_unspecified() => "*".to_string(),
            std::net::IpAddr::V6(v) if v.is_unspecified() => "*".to_string(),
            ip => ip.to_string(),
        };
        (format!("{ip}:{}", a.port()), net::service(a.port()))
    };
    for (i, &si) in rows.iter().enumerate().skip(app.net.offset).take(h) {
        let s = &socks[si];
        let y = body.y + (i - app.net.offset) as u16;
        let r = Rect::new(inner.x, y, inner.width, 1);
        let who = match s.pid {
            Some(pid) => format!("{} ({pid})", s.process),
            None if s.state == "time-wait" => "— (closed)".into(),
            None => format!("— ({})", users.get(&s.uid).map(|u| u.to_string()).unwrap_or_else(|| format!("uid {}", s.uid))),
        };
        let (local, lsvc) = addr(&s.local);
        let (remote, rsvc) = s.remote.as_ref().map(addr).unwrap_or(("—".into(), None));
        let state_style = match s.state {
            "connected" => t.ok(),
            "listening" | "open" => t.info(),
            "connecting" | "accepting" => t.warn(),
            _ => t.dim(),
        };
        let with_svc = |a: String, svc: Option<&str>, w: usize| -> String {
            let txt = match svc {
                Some(n) => format!("{a} {n}"),
                None => a,
            };
            format!("{:<w$}", truncate(&txt, w))
        };
        let mut line = Line::from(vec![
            Span::styled(format!("{:<22} ", truncate(&who, 22)), if s.pid.is_some() { t.text() } else { t.dim() }),
            Span::styled(format!("{:<6} ", if s.proto == net::Proto::Tcp { "tcp" } else { "udp" }), t.dim()),
            Span::styled(with_svc(local, lsvc, 28) + " ", t.text()),
            Span::styled(with_svc(remote, rsvc, 34) + " ", t.text()),
            Span::styled(format!("{:<12}", s.state), state_style),
        ]);
        if i == sel {
            let st = if t.mono { Style::default().add_modifier(Modifier::REVERSED) } else { Style::default().bg(t.selection).fg(on_selection(&t)) };
            line = Line::from(line.spans.into_iter().map(|sp| Span::styled(sp.content, st)).collect::<Vec<_>>());
            f.render_widget(Span::styled(" ".repeat(r.width as usize), st), r);
        }
        f.render_widget(fit_line(line, r.width as usize), r);
        app.mouse.add(r, Target::NetRow(i));
    }
}

// ---------------------------------------------------------------- gpu

pub fn gpu(app: &mut App, f: &mut Frame, area: Rect) {
    let t = app.theme.clone();
    let Some(g) = app.snap.gpu.clone() else {
        empty_state(f, area, &t, "No GPU found", &["ntop reads Intel (xe, i915) and AMD (amdgpu) GPUs through /sys/class/drm."]);
        return;
    };
    let rows = 3 + g.engines.len().max(1) as u16;
    let [top, rest] = Layout::vertical([Constraint::Length(top_height(area, rows + 2)), Constraint::Fill(1)]).areas(area);
    let [info_r, eng_r] = Layout::horizontal([Constraint::Fill(1), Constraint::Fill(1)]).areas(top);

    let b = panel(&t, if g.name.is_empty() { "GPU" } else { &g.name }, false);
    let inner = b.inner(info_r);
    f.render_widget(b, info_r);
    let cells = (inner.width as usize).saturating_sub(24).clamp(4, 30);
    let mut lines = vec![meter(&t, "Busy", 7, g.busy, cells, format!("{}%", fmt::pct(g.busy)))];
    if let Some(cur) = g.freq_mhz {
        let max = g.max_freq_mhz.unwrap_or(cur.max(1));
        let text = if cur == 0 { format!("asleep (power saving) · max {max} MHz") } else { format!("{cur} / {max} MHz") };
        lines.push(meter(&t, "Clock", 7, cur as f32 * 100.0 / max.max(1) as f32, cells, text));
    }
    if let (Some(u), Some(tot)) = (g.vram_used, g.vram_total) {
        lines.push(meter(&t, "VRAM", 7, u as f32 * 100.0 / tot.max(1) as f32, cells, format!("{} / {}", fmt::size(u), fmt::size(tot))));
    }
    lines.push(Line::from(vec![Span::styled(format!("{:<7} ", "Driver"), t.dim()), Span::styled(g.driver.clone(), t.text())]));
    lines_in(f, inner, lines);

    let b = panel(&t, "Engines", false);
    let inner = b.inner(eng_r);
    f.render_widget(b, eng_r);
    let lw = g.engines.iter().map(|e| e.0.width()).max().unwrap_or(8);
    let cells = (inner.width as usize).saturating_sub(lw + 8).clamp(4, 30);
    let lines: Vec<Line> = if g.engines.is_empty() {
        vec![Line::styled("Reading per-engine use…", t.dim())]
    } else {
        g.engines.iter().map(|(n, p)| meter(&t, n, lw, *p, cells, format!("{}%", fmt::pct(*p)))).collect()
    };
    lines_in(f, inner, lines);
    table::render(app, f, rest, 2);
}

// ---------------------------------------------------------------- system

fn psi_verdict(t: &Theme, p: &Pressure) -> Span<'static> {
    let v = p.some.avg10.max(p.full.map(|f| f.avg10 * 2.0).unwrap_or(0.0));
    if v < 5.0 {
        Span::styled("fine", t.ok())
    } else if v < 25.0 {
        Span::styled("under pressure", t.warn())
    } else {
        Span::styled("starved", t.error().add_modifier(Modifier::BOLD))
    }
}

fn kv<'a>(t: &Theme, k: &str, w: usize, v: Vec<Span<'a>>) -> Line<'a> {
    let mut s = vec![Span::styled(format!("{k:<w$} "), t.dim())];
    s.extend(v);
    Line::from(s)
}

pub fn system(app: &mut App, f: &mut Frame, area: Rect) {
    let t = app.theme.clone();
    let s = app.snap.clone();
    let two = area.width >= 100;
    let col_w = if two { area.width / 2 } else { area.width };
    let cells = (col_w as usize).saturating_sub(34).clamp(6, 30);

    // Pressure: the clearest "is this machine struggling" signal Linux offers.
    let mut psi = vec![Line::styled("Share of time work was stalled waiting (last 10s · 1m · 5m)", t.dim())];
    for (name, p) in [("CPU", s.sensors.cpu), ("Memory", s.sensors.memory), ("Disk I/O", s.sensors.io)] {
        let Some(p) = p else { continue };
        let mut l = meter(&t, name, 8, p.some.avg10, cells, format!("{:.1}% · {:.1}% · {:.1}%  ", p.some.avg10, p.some.avg60, p.some.avg300));
        l.spans.push(psi_verdict(&t, &p));
        psi.push(l);
    }
    if psi.len() == 1 {
        psi.push(Line::styled("Not available (kernel built without CONFIG_PSI)", t.dim()));
    }

    let m = &s.mem;
    let mut mem = vec![
        meter(&t, "Used", 9, m.used_pct(), cells, format!("{} of {}", fmt::size(m.used), fmt::size(m.total))),
        kv(&t, "Available", 9, vec![Span::styled(fmt::size(m.available), t.ok()), Span::styled("  what new programs can get without swapping", t.dim())]),
        kv(&t, "Cache", 9, vec![Span::styled(fmt::size(m.cache), t.warn()), Span::styled("  file data kept in RAM, freed when needed", t.dim())]),
        kv(&t, "Buffers", 9, vec![Span::styled(fmt::size(m.buffers), t.text())]),
        kv(&t, "Shared", 9, vec![Span::styled(fmt::size(m.shared), t.text()), Span::styled("  tmpfs and shared memory", t.dim())]),
    ];
    if m.swap_total > 0 {
        mem.push(meter(&t, "Swap", 9, m.swap_pct(), cells, format!("{} of {}", fmt::size(m.swap_used), fmt::size(m.swap_total))));
    }
    if m.zswapped > 0 {
        mem.push(kv(&t, "Zswap", 9, vec![Span::styled(format!("{} compressed to {}", fmt::size(m.zswapped), fmt::size(m.zswap)), t.text())]));
    }
    if m.dirty + m.writeback > 1024 * 1024 {
        mem.push(kv(&t, "Dirty", 9, vec![Span::styled(fmt::size(m.dirty + m.writeback), t.text()), Span::styled("  waiting to be written to disk", t.dim())]));
    }

    let mut power = Vec::new();
    if let Some(b) = &s.sensors.battery {
        let mut l = meter(&t, "Charge", 8, b.percent, cells, format!("{:.0}% {}", b.percent, b.status.to_lowercase()));
        // A full battery is good news, unlike a full disk.
        l.spans[1].style = if b.percent < 15.0 { t.error() } else if b.percent < 30.0 { t.warn() } else { t.ok() };
        power.push(l);
        if let Some(w) = b.watts {
            let what = if w < 0.0 { "charging at" } else { "drawing" };
            let mut v = vec![Span::styled(format!("{what} {:.1} W", w.abs()), t.text())];
            if let Some(tl) = b.time_left {
                v.push(Span::styled(format!("  ·  {} {}", fmt::duration(tl), if w < 0.0 { "to full" } else { "left" }), t.dim()));
            }
            power.push(kv(&t, "Power", 8, v));
        }
        if let Some(h) = b.health {
            let mut v = vec![Span::styled(format!("{h:.0}% of design capacity"), if h < 70.0 { t.warn() } else { t.text() })];
            if let Some(c) = b.cycles {
                v.push(Span::styled(format!("  ·  {c} cycles"), t.dim()));
            }
            power.push(kv(&t, "Health", 8, v));
        }
        if let Some(l) = b.charge_limit {
            power.push(kv(&t, "Limit", 8, vec![Span::styled(format!("charging stops at {l}%"), t.text())]));
        }
    } else if let Some(ac) = s.sensors.on_ac {
        power.push(kv(&t, "Power", 8, vec![Span::styled(if ac { "on AC" } else { "on battery" }, t.text())]));
    } else {
        power.push(Line::styled("No battery", t.dim()));
    }

    let mut temps: Vec<Line> = s
        .sensors
        .temps
        .iter()
        .map(|x| {
            let lim = x.high.or(x.crit).unwrap_or(100.0);
            let st = if x.celsius >= lim { t.error() } else if x.celsius >= lim - 15.0 { t.warn() } else { t.text() };
            let label = format!("{} {}", x.chip, if x.label == x.chip { "" } else { &x.label });
            Line::from(vec![Span::styled(format!("{:<26} ", truncate(label.trim(), 26)), t.dim()), Span::styled(format!("{:>5.1}°C", x.celsius), st)])
        })
        .collect();
    temps.extend(s.sensors.fans.iter().map(|x| Line::from(vec![Span::styled(format!("{:<26} ", truncate(&format!("{} {}", x.chip, x.label), 26)), t.dim()), Span::styled(format!("{:>5} rpm", x.rpm), t.text())])));
    if temps.is_empty() {
        temps.push(Line::styled("No sensors found", t.dim()));
    }

    let mut cpu = vec![kv(&t, "Model", 6, vec![Span::styled(s.cpu.model.clone(), t.text())])];
    cpu.push(kv(
        &t,
        "Usage",
        6,
        vec![Span::styled(format!("user {:.1}%  system {:.1}%  iowait {:.1}%", s.cpu.user, s.cpu.system, s.cpu.iowait), t.text())],
    ));
    // Per-core load: a small bar per core, several to a line.
    let per_line = ((col_w as usize).saturating_sub(10) / 12).max(1);
    for (n, chunk) in s.cpu.cores.chunks(per_line).enumerate() {
        let mut v = vec![Span::styled(format!("{:<6} ", if n == 0 { "Cores" } else { "" }), t.dim())];
        for (j, pct) in chunk.iter().enumerate() {
            let (full, empty) = hbar(*pct, 6);
            v.push(Span::styled(format!("{:>2} ", n * per_line + j), t.dim()));
            v.push(Span::styled(full, level(&t, *pct)));
            v.push(Span::styled(format!("{}  ", empty.replace(' ', "·")), t.dim()));
        }
        cpu.push(Line::from(v));
    }
    let freqs: Vec<String> = s.cpu.freqs.iter().enumerate().filter(|(_, f)| **f > 0).map(|(i, f)| format!("{i}:{:.1}", *f as f32 / 1000.0)).collect();
    if !freqs.is_empty() {
        let per_line = ((col_w as usize).saturating_sub(10) / 8).max(1);
        for (n, chunk) in freqs.chunks(per_line).enumerate() {
            cpu.push(kv(&t, if n == 0 { "GHz" } else { "" }, 6, vec![Span::styled(chunk.join("  "), t.text())]));
        }
    }
    cpu.push(kv(&t, "Tasks", 6, vec![Span::styled(format!("{} processes, {} threads, {} kernel threads; {} running, {} blocked on I/O", s.tasks.processes, s.tasks.threads, s.tasks.kernel, s.cpu.running, s.cpu.blocked), t.text())]));

    let machine = vec![
        kv(&t, "Host", 7, vec![Span::styled(s.hostname.clone(), t.text())]),
        kv(&t, "Kernel", 7, vec![Span::styled(s.kernel.clone(), t.text())]),
        kv(&t, "Booted", 7, vec![Span::styled(format!("{}  (up {})", fmt::datetime(s.boot_time), fmt::duration(s.uptime as u64)), t.text())]),
        kv(&t, "Load", 7, vec![Span::styled(format!("{:.2} {:.2} {:.2}", s.load[0], s.load[1], s.load[2]), t.text()), Span::styled(format!("  (1, 5, 15 min; {} cores, so {} = fully busy)", app.ncpu(), app.ncpu()), t.dim())]),
    ];

    let panels: Vec<(&str, Vec<Line>)> = vec![("Pressure", psi), ("Memory", mem), ("CPU", cpu), ("Battery & power", power), ("Temperatures & fans", temps), ("Machine", machine)];
    let height = |p: &(&str, Vec<Line>)| p.1.len() as u16 + 2;
    let mut cols: Vec<Vec<(&str, Vec<Line>)>> = if two { vec![Vec::new(), Vec::new()] } else { vec![Vec::new()] };
    for p in panels {
        // Fill the shorter column, keeping the reading order roughly left to right.
        let i = (0..cols.len()).min_by_key(|&i| cols[i].iter().map(height).sum::<u16>()).unwrap_or(0);
        cols[i].push(p);
    }
    let total_h = cols.iter().map(|c| c.iter().map(height).sum::<u16>()).max().unwrap_or(0).max(1);
    app.sys_max = total_h.saturating_sub(area.height);
    let scroll = app.sys_scroll.min(app.sys_max);
    // Draw everything into a tall offscreen buffer, then copy the visible slice,
    // so panels cut by the edge still show their visible part while scrolling.
    let full = Rect::new(0, 0, area.width, total_h);
    let mut buf = Buffer::empty(full);
    let rects = Layout::horizontal(vec![Constraint::Fill(1); cols.len()]).split(full);
    for (col, r) in cols.into_iter().zip(rects.iter()) {
        let mut y = 0;
        for (title, lines) in col {
            let h = lines.len() as u16 + 2;
            let pr = Rect::new(r.x, y, r.width, h);
            let b = panel(&t, title, false);
            let inner = b.inner(pr);
            b.render(pr, &mut buf);
            Paragraph::new(lines.into_iter().map(|l| fit_line(l, inner.width as usize)).collect::<Vec<_>>()).render(inner, &mut buf);
            y += h;
        }
    }
    let fb = f.buffer_mut();
    for row in 0..area.height.min(total_h - scroll) {
        for x in 0..area.width {
            fb[(area.x + x, area.y + row)] = buf[(x, row + scroll)].clone();
        }
    }
}
