//! The graph strip pinned above every tab: CPU, memory, network, disk, GPU.

use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders},
    Frame,
};
use unicode_width::UnicodeWidthStr;

use super::{hbar, level};
use crate::app::{App, Tab, Target};
use crate::columns::Col;
use crate::fmt;
use crate::history::Series;
use crate::ui::theme::Theme;

#[derive(Clone, Copy, PartialEq)]
enum Panel {
    Cpu,
    Mem,
    Net,
    Disk,
    Gpu,
}

impl Panel {
    fn min_width(self) -> u16 {
        match self {
            Panel::Cpu => 34,
            _ => 22,
        }
    }
    fn target(self) -> Target {
        match self {
            Panel::Cpu => Target::Panel(Tab::Processes, Some(Col::Cpu)),
            Panel::Mem => Target::Panel(Tab::Processes, Some(Col::Memory)),
            Panel::Net => Target::Panel(Tab::Network, None),
            Panel::Disk => Target::Panel(Tab::Disk, None),
            Panel::Gpu => Target::Panel(Tab::Gpu, None),
        }
    }
}

/// Thin braille line graph, newest on the right, `values` scaled to 0..=1.
/// Each cell holds 2×4 dots, so the line has twice the width and four times
/// the height resolution of the cell grid.
pub fn line_graph(buf: &mut Buffer, area: Rect, values: &[f64], style: Style) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let (w, h) = (area.width as usize * 2, area.height as usize * 4);
    let n = values.len().min(w);
    let vals = &values[values.len() - n..];
    let mut bits = vec![0u8; area.width as usize * area.height as usize];
    // Dot bit for (column within cell, row within cell from the top).
    const BIT: [[u8; 4]; 2] = [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]];
    let mut set = |dx: usize, dy: usize| {
        let (cx, cy) = (dx / 2, dy / 4);
        bits[cy * area.width as usize + cx] |= BIT[dx % 2][dy % 4];
    };
    let level = |v: f64| ((v.clamp(0.0, 1.0) * (h - 1) as f64).round() as usize).min(h - 1);
    let mut prev: Option<usize> = None;
    for (i, v) in vals.iter().enumerate() {
        let dx = w - n + i;
        let y = level(*v);
        // Join to the previous sample so steep changes stay one continuous line.
        let (lo, hi) = match prev {
            Some(p) => (p.min(y), p.max(y)),
            None => (y, y),
        };
        for yy in lo..=hi {
            set(dx, h - 1 - yy);
        }
        prev = Some(y);
    }
    for (i, b) in bits.iter().enumerate() {
        if *b != 0 {
            let x = area.x + (i % area.width as usize) as u16;
            let y = area.y + (i / area.width as usize) as u16;
            buf[(x, y)].set_char(char::from_u32(0x2800 + *b as u32).unwrap_or(' ')).set_style(style);
        }
    }
}

fn scaled(s: &Series, n: usize, max: f64) -> Vec<f64> {
    s.last(n).map(|v| if max > 0.0 { v / max } else { 0.0 }).collect()
}

fn panel_block<'a>(theme: &Theme, title: Line<'a>) -> Block<'a> {
    Block::default().borders(Borders::ALL).border_type(BorderType::Rounded).border_style(theme.border(false)).title(title)
}

/// Title readings stay plain until they need attention, so they never blend
/// into the accent-coloured panel name.
fn reading(theme: &Theme, pct: f32) -> Style {
    if pct >= 60.0 { level(theme, pct) } else { theme.text() }
}

fn title<'a>(theme: &Theme, name: &str, parts: Vec<Span<'a>>) -> Line<'a> {
    let mut v = vec![Span::styled(format!(" {name} "), theme.accent())];
    v.extend(parts);
    v.push(Span::raw(" "));
    Line::from(v)
}

pub fn full(app: &mut App, f: &mut Frame, area: Rect) {
    let mut panels = vec![Panel::Cpu, Panel::Mem, Panel::Net, Panel::Disk];
    if app.snap.gpu.is_some() {
        panels.push(Panel::Gpu);
    }
    // Drop panels from the right until the rest fit.
    while panels.len() > 1 && panels.iter().map(|p| p.min_width()).sum::<u16>() > area.width {
        let drop = [Panel::Disk, Panel::Gpu, Panel::Net, Panel::Mem].into_iter().find(|d| panels.contains(d));
        panels.retain(|p| Some(*p) != drop);
    }
    let constraints: Vec<Constraint> = panels.iter().map(|p| Constraint::Fill(if *p == Panel::Cpu { 2 } else { 1 })).collect();
    let rects = Layout::horizontal(constraints).split(area);
    for (p, r) in panels.iter().zip(rects.iter()) {
        app.mouse.add(*r, p.target());
        match p {
            Panel::Cpu => cpu(app, f, *r),
            Panel::Mem => mem(app, f, *r),
            Panel::Net => dual(app, f, *r, true),
            Panel::Disk => dual(app, f, *r, false),
            Panel::Gpu => gpu(app, f, *r),
        }
    }
}

fn cpu(app: &App, f: &mut Frame, area: Rect) {
    let t = &app.theme;
    let s = &app.snap;
    let mut parts = vec![Span::styled(format!("{}%", fmt::pct(s.cpu.total)), reading(t, s.cpu.total))];
    let mhz = s.cpu.avg_freq();
    if mhz > 0 {
        parts.push(Span::styled(format!(" · {:.1} GHz", mhz as f32 / 1000.0), t.dim()));
    }
    if let Some(c) = s.sensors.cpu_temp() {
        parts.push(Span::styled(format!(" · {c:.0}°C"), if c >= 90.0 { t.error() } else if c >= 75.0 { t.warn() } else { t.dim() }));
    }
    let block = panel_block(t, title(t, "CPU", parts));
    let inner = block.inner(area);
    f.render_widget(block, area);
    // Per-core load lives on the System tab; here one calm line is enough.
    line_graph(f.buffer_mut(), inner, &scaled(&app.hist.cpu, inner.width as usize * 2, 100.0), t.ok());
}

fn mem(app: &App, f: &mut Frame, area: Rect) {
    let t = &app.theme;
    let m = &app.snap.mem;
    let mut parts = vec![Span::styled(format!("{} / {}", fmt::size(m.used), fmt::size(m.total)), reading(t, m.used_pct()))];
    if m.swap_used > 0 {
        parts.push(Span::styled(format!(" · swap {}", fmt::size(m.swap_used)), t.dim()));
    }
    let block = panel_block(t, title(t, "Memory", parts));
    let inner = block.inner(area);
    f.render_widget(block, area);
    line_graph(f.buffer_mut(), inner, &scaled(&app.hist.mem, inner.width as usize * 2, 100.0), t.warn());
}

/// Network (rx/tx) or disk (read/write): two half-height graphs sharing a scale.
fn dual(app: &App, f: &mut Frame, area: Rect, net: bool) {
    let t = &app.theme;
    let s = &app.snap;
    let (name, a_lbl, b_lbl, a_now, b_now, a_hist, b_hist) = if net {
        ("Network", "↓", "↑", s.net_rx(), s.net_tx(), &app.hist.rx, &app.hist.tx)
    } else {
        ("Disk", "R ", "W ", s.disk_read(), s.disk_write(), &app.hist.read, &app.hist.write)
    };
    let a_style = t.info();
    let b_style = Style::default().fg(Color::Magenta);
    let parts = vec![
        Span::styled(format!("{a_lbl}{}", fmt::rate(a_now)), a_style),
        Span::styled(" ", t.dim()),
        Span::styled(format!("{b_lbl}{}", fmt::rate(b_now)), b_style),
    ];
    let block = panel_block(t, title(t, name, parts));
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.height == 0 || inner.width < 4 {
        return;
    }
    let n = inner.width as usize * 2;
    // Never scale below 1 KiB/s, so idle noise stays flat.
    let max = a_hist.max_last(n).max(b_hist.max_last(n)).max(1024.0);
    let top_h = inner.height.div_ceil(2);
    let [top, bottom] = Layout::vertical([Constraint::Length(top_h), Constraint::Fill(1)]).areas(inner);
    line_graph(f.buffer_mut(), top, &scaled(a_hist, n, max), a_style);
    line_graph(f.buffer_mut(), bottom, &scaled(b_hist, n, max), b_style);
}

fn gpu(app: &App, f: &mut Frame, area: Rect) {
    let t = &app.theme;
    let Some(g) = &app.snap.gpu else { return };
    let mut parts = vec![Span::styled(format!("{}%", fmt::pct(g.busy)), reading(t, g.busy))];
    if let Some(mhz) = g.freq_mhz {
        // A clock of 0 means the GPU is powered down between frames.
        parts.push(Span::styled(if mhz == 0 { " · asleep".to_string() } else { format!(" · {mhz} MHz") }, t.dim()));
    }
    let block = panel_block(t, title(t, "GPU", parts));
    let inner = block.inner(area);
    f.render_widget(block, area);
    line_graph(f.buffer_mut(), inner, &scaled(&app.hist.gpu, inner.width as usize * 2, 100.0), Style::default().fg(Color::Blue));
}

/// One line of meters for small terminals or `graphs = "compact"`.
pub fn compact(app: &mut App, f: &mut Frame, area: Rect) {
    let t = app.theme.clone();
    let s = &app.snap;
    let mut x = area.x + 1;
    let mut segs: Vec<(Vec<Span>, Target)> = Vec::new();
    let meter = |name: &str, pct: f32, text: String| -> Vec<Span<'static>> {
        let (full, empty) = hbar(pct, 8);
        vec![
            Span::styled(format!("{name} "), t.accent()),
            Span::styled(full, level(&t, pct)),
            Span::styled(empty.replace(' ', "·"), t.dim()),
            Span::styled(format!(" {text}"), t.text()),
        ]
    };
    segs.push((meter("CPU", s.cpu.total, format!("{}%", fmt::pct(s.cpu.total))), Panel::Cpu.target()));
    segs.push((meter("Mem", s.mem.used_pct(), format!("{}/{}", fmt::size(s.mem.used), fmt::size(s.mem.total))), Panel::Mem.target()));
    segs.push((
        vec![Span::styled("Net ", t.accent()), Span::styled(format!("↓{} ↑{}", fmt::rate(s.net_rx()), fmt::rate(s.net_tx())), t.text())],
        Panel::Net.target(),
    ));
    segs.push((
        vec![Span::styled("Disk ", t.accent()), Span::styled(format!("R {} W {}", fmt::rate(s.disk_read()), fmt::rate(s.disk_write())), t.text())],
        Panel::Disk.target(),
    ));
    if let Some(g) = &s.gpu {
        segs.push((meter("GPU", g.busy, format!("{}%", fmt::pct(g.busy))), Panel::Gpu.target()));
    }
    for (spans, target) in segs {
        let w: u16 = spans.iter().map(|s| s.content.width() as u16).sum();
        if x + w > area.right() {
            break;
        }
        let r = Rect::new(x, area.y, w, 1);
        f.render_widget(Line::from(spans), r);
        app.mouse.add(r, target);
        x += w + 3;
    }
}
