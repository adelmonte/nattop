//! The process table shared by the Processes, Disk and GPU tabs.

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    Frame,
};
use unicode_width::UnicodeWidthStr;

use super::{on_selection, size_spans};
use crate::app::{App, Row, Target};
use crate::columns::Col;
use crate::fmt;
use crate::sys::process::{Change, Kind, Proc};
use crate::ui::theme::Theme;
use crate::ui::widgets::{empty_state, fit_line, truncate};

/// Columns that fit in `width`, keeping at least 20 cells for the command.
fn fitting(cols: &[Col], width: u16) -> Vec<Col> {
    let mut v: Vec<Col> = cols.to_vec();
    let need = |v: &[Col]| v.iter().filter(|c| **c != Col::Command).map(|c| c.info().width + 1).sum::<u16>() + 20;
    while need(&v) > width && v.len() > 1 {
        let i = v.iter().rposition(|c| *c != Col::Command).unwrap_or(0);
        v.remove(i);
    }
    v
}

pub fn render(app: &mut App, f: &mut Frame, area: Rect, t: usize) {
    if area.height < 2 {
        return;
    }
    let theme = app.theme.clone();
    let rows = app.rows(t);
    let cols = fitting(&app.tables[t].cols, area.width);
    let header = Rect { height: 1, ..area };
    let body = Rect { y: area.y + 1, height: area.height - 1, ..area };

    // Header: accent bar; the sort column is marked and highlighted.
    let hstyle = if theme.mono { Style::default().add_modifier(Modifier::REVERSED) } else { Style::default().bg(theme.accent).fg(ratatui::style::Color::Black) };
    let sstyle = if theme.mono { hstyle.add_modifier(Modifier::BOLD) } else { Style::default().bg(theme.selection).fg(on_selection(&theme)) };
    f.render_widget(Span::styled(" ".repeat(area.width as usize), hstyle), header);
    let (sort, desc) = (app.tables[t].sort, app.tables[t].desc);
    let mut x = area.x;
    for c in &cols {
        let info = c.info();
        let w = if *c == Col::Command { area.right().saturating_sub(x) } else { info.width };
        let mut label = info.title.to_string();
        if *c == sort {
            label.push(if desc { '▾' } else { '▴' });
        }
        let text = if c.right_aligned() { format!("{label:>w$}", w = w as usize) } else { format!("{label:<w$}", w = w as usize) };
        let r = Rect::new(x, area.y, w.min(area.right().saturating_sub(x)), 1);
        f.render_widget(Span::styled(truncate(&text, w as usize), if *c == sort { sstyle } else { hstyle }), r);
        app.mouse.add(r, Target::Header(*c));
        x += w + 1;
    }

    if rows.is_empty() {
        let hint: &[&str] = if app.filter.is_some() || app.user_filter.is_some() {
            &["Esc clears the filter."]
        } else if app.tables[t].active_only {
            &["Press a to show all processes."]
        } else {
            &[]
        };
        empty_state(f, body, &theme, "Nothing to show", hint);
        return;
    }

    // Keep the selection visible.
    let h = body.height as usize;
    let tb = &mut app.tables[t];
    tb.height = h;
    let sel = tb.sel_idx.min(rows.len() - 1);
    if sel < tb.offset {
        tb.offset = sel;
    } else if sel >= tb.offset + h {
        tb.offset = sel + 1 - h;
    }
    tb.offset = tb.offset.min(rows.len().saturating_sub(h));
    let offset = tb.offset;

    for (i, row) in rows.iter().enumerate().skip(offset).take(h) {
        let p = &app.snap.procs[row.idx];
        let y = body.y + (i - offset) as u16;
        let r = Rect::new(area.x, y, area.width, 1);
        let selected = i == sel;
        let line = row_line(app, &theme, p, row, &cols, area.width);
        let line = if selected {
            let st = if theme.mono { Style::default().add_modifier(Modifier::REVERSED) } else { Style::default().bg(theme.selection).fg(on_selection(&theme)) };
            // Uniform text on the bar, like htop: per-cell colours would fight the background.
            Line::from(line.spans.into_iter().map(|s| Span::styled(s.content, st.add_modifier(s.style.add_modifier & Modifier::BOLD))).collect::<Vec<_>>())
                .style(st)
        } else {
            line
        };
        if selected {
            f.render_widget(Span::styled(" ".repeat(area.width as usize), line.style), r);
        }
        f.render_widget(line, r);
        app.mouse.add(r, Target::Row(p.pid));
    }

    // Scroll position on the right edge when the list is longer than the view.
    if rows.len() > h && h > 2 {
        let pos = (offset * (h - 1)) / rows.len().saturating_sub(h).max(1);
        let y = body.y + pos.min(h - 1) as u16;
        f.render_widget(Span::styled("▐", theme.dim()), Rect::new(area.right() - 1, y, 1, 1));
    }
}

fn row_line<'a>(app: &App, t: &Theme, p: &Proc, row: &Row, cols: &[Col], width: u16) -> Line<'a> {
    let tagged = app.tagged.contains(&p.pid);
    // Row-wide colour for tagged, new and exiting processes.
    let tint: Option<Style> = if tagged {
        Some(t.warn().add_modifier(Modifier::BOLD))
    } else {
        match p.change {
            Change::New => Some(t.ok()),
            Change::Exiting => Some(t.error()),
            Change::None => None,
        }
    };
    let mut spans: Vec<Span> = Vec::new();
    let mut used = 0usize;
    for c in cols {
        if *c == Col::Command {
            let avail = (width as usize).saturating_sub(used);
            let cmd = command(app, t, p, row);
            let cmd = match tint {
                Some(s) => Line::from(cmd.spans.into_iter().map(|sp| Span::styled(sp.content, s)).collect::<Vec<_>>()),
                None => cmd,
            };
            spans.extend(fit_line(cmd, avail).spans);
            break;
        }
        let w = c.info().width as usize;
        let mut cell = cell(app, t, p, *c);
        let cw: usize = cell.iter().map(|s| s.content.width()).sum();
        if cw > w {
            cell = vec![Span::styled(truncate(&cell.iter().map(|s| s.content.as_ref()).collect::<String>(), w), t.text())];
        }
        let cw: usize = cell.iter().map(|s| s.content.width()).sum();
        let pad = Span::raw(" ".repeat(w.saturating_sub(cw)));
        if let Some(s) = tint {
            cell = cell.into_iter().map(|sp| Span::styled(sp.content, s)).collect();
        }
        if c.right_aligned() {
            spans.push(pad);
            spans.extend(cell);
        } else {
            spans.extend(cell);
            spans.push(pad);
        }
        spans.push(Span::raw(" "));
        used += w + 1;
    }
    Line::from(spans)
}

fn opt_rate(t: &Theme, v: Option<f64>) -> Vec<Span<'static>> {
    match v {
        None => vec![Span::styled("—", t.dim())],
        Some(r) if r < 1.0 => vec![Span::styled("0", t.dim())],
        Some(r) => {
            let mut s = size_spans(t, r as u64);
            s.push(Span::styled("/s", t.dim()));
            s
        }
    }
}

fn opt_size(t: &Theme, v: Option<u64>) -> Vec<Span<'static>> {
    match v {
        None => vec![Span::styled("—", t.dim())],
        Some(0) => vec![Span::styled("0", t.dim())],
        Some(b) => size_spans(t, b),
    }
}

fn cell(app: &App, t: &Theme, p: &Proc, c: Col) -> Vec<Span<'static>> {
    let s = |text: String, st: Style| vec![Span::styled(text, st)];
    let pct = |v: f32| s(fmt::pct(v), if v < 0.05 { t.dim() } else { t.text() });
    match c {
        Col::Pid => s(p.pid.to_string(), t.text()),
        Col::Ppid => s(p.ppid.to_string(), t.dim()),
        Col::User => s(p.user.to_string(), if p.mine { t.text() } else { t.dim() }),
        Col::State => {
            let st = match p.state {
                'R' => t.ok().add_modifier(Modifier::BOLD),
                'D' => t.warn().add_modifier(Modifier::BOLD),
                'Z' => t.error(),
                'T' | 't' => t.warn(),
                _ => t.dim(),
            };
            s(p.state_word().into(), st)
        }
        Col::Nice => s(p.nice.to_string(), if p.nice < 0 { t.error() } else if p.nice > 0 { t.info() } else { t.dim() }),
        Col::Priority => {
            if p.priority <= -100 || (p.realtime && p.priority < 0) {
                s("RT".into(), t.error().add_modifier(Modifier::BOLD))
            } else {
                s(p.priority.to_string(), if p.priority != 20 { t.text() } else { t.dim() })
            }
        }
        Col::Threads => s(p.threads.to_string(), if p.threads > 1 { t.text() } else { t.dim() }),
        Col::Cpu => {
            let v = app.cpu_pct(p);
            let full = if app.cfg.display.normalize_cpu { 100.0 / app.ncpu() as f32 } else { 100.0 };
            // A process pinning one whole core stands out even when normalised.
            if v >= full * 0.9 && v > 1.0 { s(fmt::pct(v), t.warn().add_modifier(Modifier::BOLD)) } else { pct(v) }
        }
        Col::MemPct => pct(p.mem_pct),
        Col::Memory => opt_size(t, (p.kind != Kind::Kernel).then_some(p.rss)),
        Col::Virtual => opt_size(t, (p.kind != Kind::Kernel).then_some(p.virt)),
        Col::Shared => opt_size(t, (p.kind != Kind::Kernel).then_some(p.shared)),
        Col::CpuTime => {
            let txt = fmt::cpu_time(p.cpu_time);
            // Hours of CPU time are worth noticing.
            s(txt, if p.cpu_time >= 3600.0 { t.info() } else if p.cpu_time < 1.0 { t.dim() } else { t.text() })
        }
        Col::Started => s(fmt::start_time(app.snap.boot_time + p.start as i64, fmt::now()), t.dim()),
        Col::Core => s(p.last_cpu.to_string(), t.dim()),
        Col::IoRead => opt_rate(t, p.io_read),
        Col::IoWrite => opt_rate(t, p.io_write),
        Col::IoRate => opt_rate(t, p.io_rate()),
        Col::IoReadTotal => opt_size(t, p.io_read_total),
        Col::IoWriteTotal => opt_size(t, p.io_write_total),
        Col::IoWait => match p.io_wait {
            Some(v) => pct(v),
            None => s("—".into(), t.dim()),
        },
        Col::IoPriority => match p.ioprio {
            Some(io) => s(io.label(), if matches!(io.class, crate::sys::process::IoClass::Auto) { t.dim() } else { t.text() }),
            None => s("—".into(), t.dim()),
        },
        Col::Gpu => match p.gpu_pct {
            Some(v) => pct(v),
            None => s("—".into(), t.dim()),
        },
        Col::GpuMem => opt_size(t, p.gpu_mem),
        Col::Command => Vec::new(),
    }
}

fn command<'a>(app: &App, t: &Theme, p: &Proc, row: &Row) -> Line<'a> {
    let mut spans = Vec::new();
    if !row.prefix.is_empty() {
        spans.push(Span::styled(row.prefix.clone(), t.dim()));
    }
    if row.collapsed {
        spans.push(Span::styled("▸ ", t.accent()));
    }
    match p.kind {
        Kind::Kernel => {
            spans.push(Span::styled(format!("[{}]", p.comm), t.dim()));
            return Line::from(spans);
        }
        Kind::Thread => {
            spans.push(Span::styled(p.comm.clone(), t.info().add_modifier(Modifier::ITALIC)));
            return Line::from(spans);
        }
        Kind::Process => {}
    }
    let (path, name, rest) = p.command_parts(app.cfg.display.full_path);
    if !path.is_empty() {
        spans.push(Span::styled(path.to_string(), t.dim()));
    }
    let name_style = if p.exe_deleted {
        // The binary was replaced (e.g. upgraded) while running: a restart is due.
        t.error().add_modifier(Modifier::BOLD)
    } else if p.mine && app.cfg.display.highlight_mine {
        t.info().add_modifier(Modifier::BOLD)
    } else if p.state == 'Z' {
        t.dim()
    } else {
        t.text().add_modifier(Modifier::BOLD)
    };
    spans.push(Span::styled(name.to_string(), name_style));
    if p.exe_deleted {
        spans.push(Span::styled(" (updated, restart)", t.error()));
    }
    if p.state == 'Z' {
        spans.push(Span::styled(" <defunct>", t.dim()));
    }
    if !rest.is_empty() {
        spans.push(Span::styled(rest, t.text()));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_tables_keep_the_command() {
        let cols = [Col::CpuTime, Col::Pid, Col::State, Col::Nice, Col::Priority, Col::Memory, Col::User, Col::Cpu, Col::MemPct, Col::Command];
        let v = fitting(&cols, 50);
        assert_eq!(v.last(), Some(&Col::Command));
        assert!(v.iter().filter(|c| **c != Col::Command).map(|c| c.info().width + 1).sum::<u16>() + 20 <= 50);
    }
}
