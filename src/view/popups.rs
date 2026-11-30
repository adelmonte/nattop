//! Modal popups: help, palette, menus, pickers, confirm and process details.

use ratatui::{
    layout::{Margin, Rect},
    style::Modifier,
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};
use unicode_width::UnicodeWidthStr;

use super::size_spans;
use crate::action::Action;
use crate::app::{App, DetailsView, Popup, Target, DETAIL_TABS, IO_CHOICES};
use crate::columns::Col;
use crate::core::keymap::ActionSet;
use crate::fmt;
use crate::sys::control::{Masks, Reaction, COMMON, ESCALATE, SIGNALS};
use crate::sys::process::{state_explained, state_word};
use crate::ui::theme::Theme;
use crate::ui::widgets::{self, centered, checkbox, fit_line, popup, truncate, HelpRow};

pub fn render(app: &mut App, f: &mut Frame, area: Rect) {
    let t = app.theme.clone();
    let Some(mut p) = app.popup.take() else { return };
    match &mut p {
        Popup::Help { scroll, max } => {
            app.mouse.modal_barrier();
            let rows = help_rows(app);
            *max = widgets::help(f, area, &t, "ntop · help", &rows, *scroll);
        }
        Popup::Palette(pal) => pal.render(f, area, &t, &mut app.mouse, Target::PaletteRow),
        Popup::Menu { items, sel, at } => {
            app.mouse.modal_barrier();
            let labels: Vec<(String, String)> = items.iter().map(|&a| (app.action_label(a), app.keymap.hint(a).unwrap_or_default())).collect();
            let w = labels.iter().map(|(l, k)| l.width() + k.width() + 4).max().unwrap_or(10) as u16 + 2;
            let h = items.len() as u16 + 2;
            let (mut x, mut y) = *at;
            if (x, y) == (0, 0) {
                let c = centered(area, w, h);
                (x, y) = (c.x, c.y);
            }
            let r = Rect::new(x.min(area.right().saturating_sub(w)), y.min(area.bottom().saturating_sub(h)), w.min(area.width), h.min(area.height));
            let title = app.selected().map(|p| p.command_parts(false).1.to_string()).unwrap_or_else(|| "Actions".into());
            let inner = popup(f, r, &t, &truncate(&title, w as usize - 4));
            for (i, (l, k)) in labels.iter().enumerate().take(inner.height as usize) {
                let rr = Rect { y: inner.y + i as u16, height: 1, ..inner };
                let style = if i == *sel { t.selected(true) } else { t.text() };
                let pad = (inner.width as usize).saturating_sub(l.width() + k.width() + 2);
                let ls = if matches!(items[i], Action::Kill | Action::Signal) { style.patch(t.error()) } else { style };
                f.render_widget(Line::from(vec![Span::styled(format!(" {l}"), ls), Span::styled(" ".repeat(pad), style), Span::styled(format!("{k} "), style.patch(t.dim()))]), rr);
                app.mouse.add(rr, Target::MenuRow(i));
            }
        }
        Popup::Confirm { title, msg, yes, yes_sel, .. } => {
            widgets::confirm(f, area, &t, title, msg, yes, *yes_sel, &mut app.mouse, Target::Confirm);
        }
        Popup::Signal { sel, pids, typed, masks } => signal_menu(app, f, area, &t, *sel, pids, typed, masks.as_ref()),
        Popup::Sort { sel, items } => {
            let cur = app.tab.table().map(|i| app.tables[i].sort);
            let rows: Vec<(String, String)> = items.iter().map(|c| (format!("{}{}", if Some(*c) == cur { "● " } else { "  " }, c.info().title), c.info().desc.to_string())).collect();
            pick_list(app, f, area, &t, "Sort by", &rows, *sel, None);
        }
        Popup::Columns { sel, items } => columns(app, f, area, &t, items, *sel),
        Popup::IoPrio { sel, .. } => {
            let rows: Vec<(String, String)> = IO_CHOICES.iter().map(|(l, _, _)| {
                let (a, b) = l.split_once(':').unwrap_or((l, ""));
                (a.to_string(), b.trim().to_string())
            }).collect();
            pick_list(app, f, area, &t, "I/O priority", &rows, *sel, Some("How the disk scheduler ranks this process's reads and writes"));
        }
        Popup::User { sel, items } => {
            let rows: Vec<(String, String)> = items.iter().map(|(u, n)| {
                let count = app.snap.procs.iter().filter(|p| u.is_none_or(|u| p.uid == u)).count();
                (n.clone(), format!("{count} processes"))
            }).collect();
            pick_list(app, f, area, &t, "Show processes of", &rows, *sel, None);
        }
        Popup::Details(d) => details(app, f, area, &t, d),
    }
    app.popup = Some(p);
}

/// Centered list of (label, description) rows; clicking a row picks it.
#[allow(clippy::too_many_arguments)]
fn pick_list(app: &mut App, f: &mut Frame, area: Rect, t: &Theme, title: &str, rows: &[(String, String)], sel: usize, intro: Option<&str>) {
    app.mouse.modal_barrier();
    let lw = rows.iter().map(|r| r.0.width()).max().unwrap_or(8);
    let dw = rows.iter().map(|r| r.1.width()).max().unwrap_or(0);
    let w = ((lw + dw + 7).max(title.width() + 6).max(intro.map(|i| i.width() + 4).unwrap_or(0)) as u16).min(area.width.saturating_sub(4)).min(110);
    let extra = if intro.is_some() { 2 } else { 0 };
    let h = (rows.len() as u16 + 2 + extra).min(area.height.saturating_sub(2));
    let r = centered(area, w, h);
    let inner = popup(f, r, t, title);
    let mut list = inner;
    if let Some(i) = intro {
        f.render_widget(Span::styled(truncate(i, inner.width as usize - 1), t.dim()), Rect { x: inner.x + 1, height: 1, ..inner });
        list = Rect { y: inner.y + 2, height: inner.height.saturating_sub(2), ..inner };
    }
    let vis = list.height as usize;
    let start = sel.saturating_sub(vis.saturating_sub(1));
    for (i, (l, d)) in rows.iter().enumerate().skip(start).take(vis) {
        let rr = Rect { y: list.y + (i - start) as u16, height: 1, ..list };
        let style = if i == sel { t.selected(true) } else { t.text() };
        let line = Line::from(vec![Span::styled(format!(" {l:<lw$}  "), style.add_modifier(Modifier::BOLD)), Span::styled(d.clone(), style.patch(t.dim()))]);
        f.render_widget(Span::styled(" ".repeat(rr.width as usize), style), rr);
        f.render_widget(fit_line(line, rr.width as usize), rr);
        app.mouse.add(rr, Target::ListRow(i));
    }
}

/// Signal picker docked on the left like htop's, so the process list stays in view.
/// With one target it also says how that process will react, from its signal masks.
#[allow(clippy::too_many_arguments)]
fn signal_menu(app: &mut App, f: &mut Frame, area: Rect, t: &Theme, sel: usize, pids: &[i32], typed: &str, masks: Option<&Masks>) {
    app.mouse.modal_barrier();
    let react = |num: i32| -> Option<(&'static str, ratatui::style::Style)> {
        let m = masks?;
        let s = SIGNALS.iter().find(|s| s.num == num)?;
        Some(match m.reaction(num) {
            Reaction::Handles => ("handles it", t.ok()),
            Reaction::Ignores => ("ignores it", t.warn()),
            Reaction::Blocks => ("blocked", t.warn()),
            Reaction::Default => (s.effect.word(), t.dim()),
        })
    };
    let nw = SIGNALS.iter().map(|s| s.name.width()).max().unwrap_or(4);
    let dw = SIGNALS.iter().map(|s| s.what.width()).max().unwrap_or(10);
    let rw = if masks.is_some() { SIGNALS.iter().filter_map(|s| react(s.num)).map(|r| r.0.width()).max().unwrap_or(0).max("This process".len()) + 1 } else { 0 };
    let w = ((4 + nw + 2 + dw + rw + 3) as u16).min(area.width.saturating_mul(3) / 4).max(40.min(area.width));
    let r = Rect { x: area.x, y: area.y + 1, width: w, height: area.height.saturating_sub(2) };
    let who = match pids {
        [pid] => app.proc_by_pid(*pid).map(|p| format!("{} ({pid})", p.command_parts(false).1)).unwrap_or_else(|| pid.to_string()),
        _ => format!("{} processes", pids.len()),
    };
    let title = if typed.is_empty() { format!("Signal → {who}") } else { format!("Signal {typed}_ → {who}") };
    let inner = popup(f, r, t, &truncate(&title, w as usize - 4));
    if inner.height < 4 {
        return;
    }
    let iw = inner.width as usize;
    let head = format!(" {:>2} {:<nw$}  {}", "#", "Signal", "Meaning");
    let mut hl = vec![Span::styled(head, t.dim())];
    if masks.is_some() {
        let used = 4 + nw + 2 + "Meaning".len();
        let pad = iw.saturating_sub(used + rw).max(1);
        hl.push(Span::styled(format!("{}{:<rw$}", " ".repeat(pad), "This process"), t.dim()));
    }
    f.render_widget(fit_line(Line::from(hl), iw), Rect { height: 1, ..inner });
    let foot = Rect { y: inner.bottom() - 1, height: 1, ..inner };
    f.render_widget(Span::styled(truncate(" 0-9 pick by number · Enter send · Esc cancel", iw), t.dim()), foot);

    // Rows: the common signals, a divider, then the rest.
    let list = Rect { y: inner.y + 1, height: inner.height.saturating_sub(3), ..inner };
    let lines: Vec<Option<usize>> = (0..COMMON).map(Some).chain(std::iter::once(None)).chain((COMMON..SIGNALS.len()).map(Some)).collect();
    let vis = list.height as usize;
    let at = lines.iter().position(|l| *l == Some(sel)).unwrap_or(0);
    let start = at.saturating_sub(vis.saturating_sub(1));
    for (row, line) in lines.iter().enumerate().skip(start).take(vis) {
        let rr = Rect { y: list.y + (row - start) as u16, height: 1, ..list };
        let Some(i) = *line else {
            let label = " more ";
            f.render_widget(Line::from(vec![Span::styled(format!(" ─{label}"), t.dim()), Span::styled("─".repeat(iw.saturating_sub(label.width() + 3)), t.border(false))]), rr);
            continue;
        };
        let s = &SIGNALS[i];
        let style = if i == sel { t.selected(true) } else { t.text() };
        let num = if s.num == ESCALATE { "  ".to_string() } else { format!("{:>2}", s.num) };
        let name_style = if matches!(s.name, "KILL" | "TERM → KILL") { style.patch(t.error()) } else { style };
        let mut spans = vec![Span::styled(format!(" {num} "), style.patch(t.dim())), Span::styled(format!("{:<nw$}  ", s.name), name_style)];
        let mut used = 4 + nw + 2;
        let room = iw.saturating_sub(used + rw + 1);
        let what = truncate(s.what, room);
        used += what.width();
        spans.push(Span::styled(what, style));
        if let Some((txt, rs)) = react(s.num) {
            spans.push(Span::styled(" ".repeat(iw.saturating_sub(used + rw)), style));
            spans.push(Span::styled(format!("{txt:<rw$}"), style.patch(rs)));
        }
        f.render_widget(Span::styled(" ".repeat(iw), style), rr);
        f.render_widget(fit_line(Line::from(spans), iw), rr);
        app.mouse.add(rr, Target::ListRow(i));
    }
}

fn columns(app: &mut App, f: &mut Frame, area: Rect, t: &Theme, items: &[(Col, bool)], sel: usize) {
    app.mouse.modal_barrier();
    let w = 96.min(area.width.saturating_sub(4));
    let h = (items.len() as u16 + 4).min(area.height.saturating_sub(2));
    let r = centered(area, w, h);
    let inner = popup(f, r, t, "Columns");
    f.render_widget(Span::styled(" Space show/hide · J/K move · Enter save · Esc cancel", t.dim()), Rect { height: 1, ..inner });
    let list = Rect { y: inner.y + 2, height: inner.height.saturating_sub(2), ..inner };
    let vis = list.height as usize;
    let start = sel.saturating_sub(vis.saturating_sub(1));
    for (i, (c, on)) in items.iter().enumerate().skip(start).take(vis) {
        let rr = Rect { y: list.y + (i - start) as u16, height: 1, ..list };
        let style = if i == sel { t.selected(true) } else { t.text() };
        let line = Line::from(vec![
            Span::styled(" ", style),
            checkbox(*on, t),
            Span::styled(format!(" {:<10} ", c.info().title), style.add_modifier(Modifier::BOLD)),
            Span::styled(c.info().desc, style.patch(t.dim())),
        ]);
        f.render_widget(Span::styled(" ".repeat(rr.width as usize), style), rr);
        f.render_widget(fit_line(line, rr.width as usize), rr);
        app.mouse.add(rr, Target::ListRow(i));
    }
}

fn help_rows(app: &App) -> Vec<HelpRow> {
    let mut rows = Vec::new();
    for section in ["General", "Finding", "View", "Process"] {
        rows.push(HelpRow::Section(section.into()));
        for &a in Action::all().iter().filter(|a| a.section() == section) {
            rows.push(HelpRow::Key(app.keymap.keys_label(a), a.description().into(), a.name().into()));
        }
    }
    rows.push(HelpRow::Section("Mouse".into()));
    for l in [
        "Click a row to select it, double-click for details, right-click for actions.",
        "Click a column header to sort by it (again to reverse) and see what it means.",
        "Click a graph to jump to its tab. The wheel scrolls.",
    ] {
        rows.push(HelpRow::Text(l.into()));
    }
    rows.push(HelpRow::Section("Columns".into()));
    for c in Col::ALL {
        rows.push(HelpRow::Key(c.info().title.into(), c.info().desc.into(), c.info().key.into()));
    }
    rows.push(HelpRow::Section("Process states".into()));
    for c in ['R', 'S', 'D', 'Z', 'T', 'I'] {
        rows.push(HelpRow::Key(state_word(c).into(), state_explained(c).into(), String::new()));
    }
    rows.push(HelpRow::Section("Colours".into()));
    for l in [
        "Green rows just started, red rows just exited, yellow rows are tagged.",
        "Program names: bold blue = yours, red = its binary was updated on disk (restart it).",
        "Sizes: the unit's colour tells the scale at a glance: K grey, M blue, G yellow.",
        "Nice: red = higher priority than normal, blue = lower.",
    ] {
        rows.push(HelpRow::Text(l.into()));
    }
    rows.push(HelpRow::Section("Config".into()));
    rows.push(HelpRow::Text(format!("{}", app.cfg_path.display())));
    rows.push(HelpRow::Text("Rebind keys under [keys] using the names shown on the right.".into()));
    rows
}

// ---------------------------------------------------------------- details

fn details(app: &mut App, f: &mut Frame, area: Rect, t: &Theme, d: &mut DetailsView) {
    app.mouse.modal_barrier();
    let r = centered(area, area.width.saturating_sub(6).min(130), area.height.saturating_sub(2));
    let name = d.proc.as_ref().map(|p| p.command_parts(false).1.to_string()).unwrap_or_else(|| "exited".into());
    let inner = popup(f, r, t, &format!("{name} · PID {}", d.pid));
    if inner.height < 4 {
        return;
    }
    // Sub-tabs.
    let mut x = inner.x + 1;
    for (i, title) in DETAIL_TABS.iter().enumerate() {
        let label = format!(" {} {title} ", i + 1);
        let w = label.width() as u16;
        if x + w > inner.right() {
            break;
        }
        let rr = Rect::new(x, inner.y, w, 1);
        let style = if i == d.tab { t.accent().add_modifier(Modifier::BOLD | Modifier::UNDERLINED) } else { t.dim() };
        f.render_widget(Span::styled(label, style), rr);
        app.mouse.add(rr, Target::DetailsTab(i));
        x += w + 1;
    }
    let body = Rect { y: inner.y + 2, height: inner.height - 3, ..inner }.inner(Margin::new(1, 0));
    let lines = match d.tab {
        0 => overview(app, t, d, body.width as usize),
        1 => list_or(&d.data.env, t, "environment", |e| {
            let (k, v) = e.split_once('=').unwrap_or((e, ""));
            Line::from(vec![Span::styled(k.to_string(), t.accent()), Span::styled("=", t.dim()), Span::styled(v.to_string(), t.text())])
        }),
        2 => list_or(&d.data.files, t, "open files", |(fd, target)| {
            let st = if target.starts_with('/') { t.text() } else { t.dim() };
            Line::from(vec![Span::styled(format!("{fd:>5}  "), t.dim()), Span::styled(target.clone(), st)])
        }),
        3 => list_or(&d.data.maps, t, "memory map", |(path, bytes)| {
            let mut v: Vec<Span> = vec![Span::raw(" ")];
            let s = size_spans(t, *bytes);
            let w: usize = s.iter().map(|x| x.content.width()).sum();
            v.push(Span::raw(" ".repeat(7usize.saturating_sub(w))));
            v.extend(s);
            v.push(Span::styled(format!("  {path}"), if path.starts_with('/') { t.text() } else { t.dim() }));
            Line::from(v)
        }),
        _ => list_or(&d.data.limits, t, "limits", |l| Line::styled(l.clone(), t.text())),
    };
    d.max = (lines.len() as u16).saturating_sub(body.height);
    d.scroll = d.scroll.min(d.max);
    let lines: Vec<Line> = lines.into_iter().map(|l| fit_line(l, body.width as usize)).collect();
    f.render_widget(Paragraph::new(lines).scroll((d.scroll, 0)), body);
    let foot = " ←/→ tabs · j/k scroll · x signal · r reload · Esc close ";
    let fr = Rect::new(r.right().saturating_sub(foot.width() as u16 + 2), r.bottom() - 1, (foot.width() as u16).min(r.width), 1);
    f.render_widget(Span::styled(foot, t.dim()), fr);
}

fn list_or<'a, T>(items: &[T], t: &Theme, what: &str, line: impl Fn(&T) -> Line<'a>) -> Vec<Line<'a>> {
    if items.is_empty() {
        vec![Line::styled(format!("No {what} to show (the process may belong to another user; run as root to see it)."), t.dim())]
    } else {
        items.iter().map(line).collect()
    }
}

fn overview<'a>(app: &App, t: &Theme, d: &DetailsView, width: usize) -> Vec<Line<'a>> {
    let k = |key: &str| Span::styled(format!("{key:<14}"), t.dim());
    let v = |s: String| Span::styled(s, t.text());
    let mut out = Vec::new();
    let Some(p) = &d.proc else {
        return vec![Line::styled("This process has exited.", t.warn())];
    };
    let state_style = match p.state {
        'R' => t.ok(),
        'D' | 'T' => t.warn(),
        'Z' => t.error(),
        _ => t.text(),
    };
    out.push(Line::from(vec![k("State"), Span::styled(p.state_word().to_string(), state_style.add_modifier(Modifier::BOLD)), Span::styled(format!(": {}", state_explained(p.state)), t.dim())]));
    let cmd = if p.args.is_empty() { p.argv0.clone() } else { format!("{} {}", p.argv0, p.args) };
    // Long command lines wrap under the label rather than being cut off.
    let cw = width.saturating_sub(14).max(20);
    let chars: Vec<char> = if cmd.is_empty() { p.comm.chars().collect() } else { cmd.chars().collect() };
    for (i, chunk) in chars.chunks(cw).enumerate() {
        out.push(Line::from(vec![k(if i == 0 { "Command" } else { "" }), v(chunk.iter().collect())]));
    }
    out.push(Line::from(vec![k("Executable"), v(d.data.exe.clone())]));
    out.push(Line::from(vec![k("Working dir"), v(d.data.cwd.clone())]));
    out.push(Line::from(vec![k("User"), v(format!("{} (uid {})", p.user, p.uid))]));
    // Ancestry: init → … → this.
    let mut chain = vec![format!("{} ({})", p.command_parts(false).1, p.pid)];
    let mut cur = p.ppid;
    while cur > 0 && chain.len() < 12 {
        let Some(pp) = app.proc_by_pid(cur) else { break };
        chain.push(format!("{} ({})", pp.command_parts(false).1, pp.pid));
        if pp.ppid == cur {
            break;
        }
        cur = pp.ppid;
    }
    chain.reverse();
    out.push(Line::from(vec![k("Started by"), v(chain.join(" → "))]));
    let started = app.snap.boot_time + p.start as i64;
    let ago = (fmt::now() - started).max(0) as u64;
    out.push(Line::from(vec![k("Started"), v(format!("{}  ({} ago)", fmt::datetime(started), fmt::duration(ago)))]));
    out.push(Line::raw(""));
    out.push(Line::from(vec![
        k("CPU"),
        v(format!("{}% now", fmt::pct(app.cpu_pct(p)))),
        Span::styled(format!("  ·  {} total  ·  {} threads  ·  last on core {}", fmt::cpu_time(p.cpu_time), p.threads, p.last_cpu), t.dim()),
    ]));
    out.push(Line::from(vec![
        k("Scheduling"),
        v(format!("nice {}  ·  priority {}", p.nice, p.priority)),
        Span::styled(if d.data.sched.is_empty() { String::new() } else { format!("  ·  {}", d.data.sched) }, t.dim()),
    ]));
    let swap = d.data.status("VmSwap").unwrap_or("0 kB").to_string();
    let mut mem = vec![k("Memory")];
    mem.extend(size_spans(t, p.rss));
    mem.push(Span::styled(" resident  ·  ", t.dim()));
    mem.extend(size_spans(t, p.shared));
    mem.push(Span::styled(" shared  ·  ", t.dim()));
    mem.extend(size_spans(t, p.virt));
    mem.push(Span::styled(format!(" virtual  ·  {swap} swapped"), t.dim()));
    out.push(Line::from(mem));
    if let (Some(r), Some(w)) = (p.io_read_total, p.io_write_total) {
        out.push(Line::from(vec![
            k("Disk I/O"),
            v(format!("{} read, {} written", fmt::size(r), fmt::size(w))),
            Span::styled(format!("  ·  now {} / {}", fmt::rate(p.io_read.unwrap_or(0.0)), fmt::rate(p.io_write.unwrap_or(0.0))), t.dim()),
            Span::styled(p.ioprio.map(|i| format!("  ·  priority {}", i.label())).unwrap_or_default(), t.dim()),
        ]));
    }
    if let (Some(g), Some(m)) = (p.gpu_pct, p.gpu_mem)
        && m > 0
    {
        out.push(Line::from(vec![k("GPU"), v(format!("{}% busiest engine, {} memory", fmt::pct(g), fmt::size(m)))]));
    }
    if let (Some(vol), Some(inv)) = (d.data.status("voluntary_ctxt_switches"), d.data.status("nonvoluntary_ctxt_switches")) {
        out.push(Line::from(vec![k("Switches"), v(format!("{vol} waited, {inv} preempted")), Span::styled("  (context switches since start)", t.dim())]));
    }
    if !d.data.cgroup.is_empty() {
        out.push(Line::from(vec![k("Cgroup"), v(d.data.cgroup.clone())]));
    }
    if p.exe_deleted {
        out.push(Line::raw(""));
        out.push(Line::styled("Its program file was replaced on disk (usually an upgrade). Restart it to run the new version.", t.warn()));
    }
    for e in &d.data.errors {
        out.push(Line::styled(format!("Can't read {e}"), t.dim()));
    }
    out
}
