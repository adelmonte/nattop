//! Rendering. A pure function of `App` state, except that it records mouse
//! hit-areas and the visible table heights for paging.

mod graphs;
mod popups;
mod table;
mod tabs;

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    Frame,
};
use unicode_width::UnicodeWidthStr;

use crate::action::Action;
use crate::app::{App, Tab, Target};
use crate::config::GraphMode;
use crate::fmt;
use crate::ui::theme::Theme;
use crate::ui::widgets::{self, empty_state};

pub fn render(app: &mut App, f: &mut Frame) {
    app.mouse.clear();
    let area = f.area();
    let graph_h = match app.graphs {
        GraphMode::Full if area.height >= 30 => 6,
        GraphMode::Full if area.height >= 18 => 5,
        GraphMode::Full | GraphMode::Compact if area.height >= 10 => 1,
        _ => 0,
    };
    let bars = [app.search.is_some(), app.filter.is_some() || app.user_filter.is_some()].iter().filter(|b| **b).count() as u16;
    let [header, graphs_area, body, bar_area, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(graph_h),
        Constraint::Min(3),
        Constraint::Length(bars),
        Constraint::Length(1),
    ])
    .areas(area);

    render_header(app, f, header);
    if !app.loaded {
        empty_state(f, body, &app.theme, "Reading /proc…", &[]);
    } else {
        if graph_h == 1 {
            graphs::compact(app, f, graphs_area);
        } else if graph_h > 1 {
            graphs::full(app, f, graphs_area);
        }
        match app.tab {
            Tab::Processes => table::render(app, f, body, 0),
            Tab::Disk => tabs::disk(app, f, body),
            Tab::Network => tabs::network(app, f, body),
            Tab::Gpu => tabs::gpu(app, f, body),
            Tab::System => tabs::system(app, f, body),
        }
    }
    render_bars(app, f, bar_area);
    render_footer(app, f, footer);
    app.toasts.render(f, body, &app.theme);
    popups::render(app, f, area);
}

// ---------------------------------------------------------------- header / footer

fn render_header(app: &mut App, f: &mut Frame, area: Rect) {
    let t = app.theme.clone();
    let s = &app.snap;
    // Status groups, most important first; the tail is dropped when space runs out.
    let mut groups: Vec<Vec<Span>> = Vec::new();
    if app.demo {
        groups.push(vec![Span::styled(" DEMO ", Style::default().add_modifier(Modifier::REVERSED))]);
    }
    if app.paused {
        groups.push(vec![Span::styled(" PAUSED ", t.warn().add_modifier(Modifier::REVERSED))]);
    }
    if app.loaded {
        let n = app.ncpu() as f32;
        let mut load = vec![Span::styled("load ", t.dim())];
        for (i, l) in s.load.iter().enumerate() {
            // Load above the core count means work is queueing up.
            let st = if *l > n { t.error() } else if *l > n * 0.7 { t.warn() } else { t.text() };
            load.push(Span::styled(format!("{l:.2}"), st));
            if i < 2 {
                load.push(Span::raw(" "));
            }
        }
        groups.push(load);
        if let Some(b) = &s.sensors.battery {
            let st = if b.percent < 15.0 { t.error() } else if b.percent < 30.0 { t.warn() } else { t.text() };
            let icon = if b.status == "Charging" { "⚡" } else { "" };
            let mut v = vec![Span::styled(format!("{icon}{:.0}%", b.percent), st)];
            if let Some(w) = b.watts {
                v.push(Span::styled(format!(" {:.1}W", w.abs()), t.dim()));
            }
            groups.push(v);
        }
        groups.push(vec![
            Span::styled(format!("{}", s.tasks.processes), t.text()),
            Span::styled(" tasks ", t.dim()),
            Span::styled(format!("{}", s.cpu.running), t.ok()),
            Span::styled(" running", t.dim()),
        ]);
        groups.push(vec![Span::styled("up ", t.dim()), Span::styled(fmt::duration(s.uptime as u64), t.text())]);
    }
    let tabs_w: u16 = 2 + Tab::ALL.iter().map(|t| t.title().width() as u16 + 3).sum::<u16>();
    let width = |g: &[Vec<Span>]| -> u16 { g.iter().map(|v| v.iter().map(|s| s.content.width() as u16).sum::<u16>() + 3).sum::<u16>() };
    while !groups.is_empty() && width(&groups) + tabs_w > area.width {
        groups.pop();
    }
    let badges = app.demo as usize + app.paused as usize;
    let mut right: Vec<Span> = Vec::new();
    for (i, g) in groups.into_iter().enumerate() {
        if i > 0 {
            right.push(Span::styled(if i <= badges { " " } else { " · " }, t.dim()));
        }
        right.extend(g);
    }
    right.push(Span::raw(" "));
    let rw: u16 = right.iter().map(|s| s.content.width() as u16).sum();
    let tabs_area = Rect { width: area.width.saturating_sub(rw), ..area };
    let titles: Vec<&str> = Tab::ALL.iter().map(|t| t.title()).collect();
    let sel = Tab::ALL.iter().position(|x| *x == app.tab).unwrap_or(0);
    tab_bar(app, f, tabs_area, &titles, sel);
    if rw <= area.width {
        f.render_widget(Line::from(right), Rect { x: area.right() - rw, width: rw, ..area });
    }
}

/// Tab bar like the kit's, but without bold: accent and underline mark the current tab.
fn tab_bar(app: &mut App, f: &mut Frame, area: Rect, titles: &[&str], sel: usize) {
    let t = &app.theme;
    let mut x = area.x + 1;
    for (i, title) in titles.iter().enumerate() {
        // Other tabs shrink to their first letters when space is short.
        let label = if i == sel || area.width >= 2 + titles.iter().map(|s| s.width() as u16 + 3).sum::<u16>() { format!(" {title} ") } else { format!(" {} ", title.chars().take(3).collect::<String>()) };
        let w = label.width() as u16;
        if x + w > area.right() {
            break;
        }
        let style = if i != sel {
            t.dim()
        } else if t.mono {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            t.accent().add_modifier(Modifier::UNDERLINED)
        };
        let r = Rect::new(x, area.y, w, 1);
        f.render_widget(Span::styled(label, style), r);
        app.mouse.add(r, Target::Tab(i));
        x += w + 1;
    }
}

fn render_bars(app: &mut App, f: &mut Frame, area: Rect) {
    let t = app.theme.clone();
    let mut y = area.y;
    if let Some(s) = &app.search {
        let r = Rect { y, height: 1, ..area };
        f.render_widget(Span::styled(" /", t.key()), Rect { width: 2, ..r });
        let input = Rect { x: r.x + 3, width: r.width.saturating_sub(30), ..r };
        s.input.render(f, input, &t, s.focus);
        let hint = if s.focus { "Enter keep · Esc cancel" } else { "n/N next/prev · Esc clear" };
        f.render_widget(Span::styled(hint, t.dim()), Rect { x: r.right().saturating_sub(hint.width() as u16 + 1), width: hint.width() as u16, ..r });
        app.mouse.add(Rect { width: r.width.saturating_sub(26), ..r }, Target::SearchBar);
        y += 1;
    }
    if app.filter.is_some() || app.user_filter.is_some() {
        let r = Rect { y, height: 1, ..area };
        let mut x = r.x;
        if let Some((_, name)) = &app.user_filter {
            let label = format!(" user: {name} ");
            f.render_widget(Span::styled(label.clone(), t.accent().add_modifier(Modifier::REVERSED)), Rect { x: x + 1, width: label.width() as u16, ..r });
            app.mouse.add(Rect { x: x + 1, width: label.width() as u16, ..r }, Target::Run(Action::UserFilter));
            x += label.width() as u16 + 2;
        }
        if let Some(s) = &app.filter {
            f.render_widget(Span::styled(" \\", t.key()), Rect { x, width: 2, ..r });
            let input = Rect { x: x + 3, width: r.right().saturating_sub(x + 30), ..r };
            s.input.render(f, input, &t, s.focus);
            app.mouse.add(Rect { x, width: r.right().saturating_sub(x + 26), ..r }, Target::FilterBar);
        }
        let hint = "Esc clear";
        f.render_widget(Span::styled(hint, t.dim()), Rect { x: r.right().saturating_sub(hint.width() as u16 + 1), width: hint.width() as u16, ..r });
    }
}

fn render_footer(app: &mut App, f: &mut Frame, area: Rect) {
    let area = Rect { x: area.x + 1, width: area.width.saturating_sub(2), ..area };
    if let Some((note, _)) = &app.note {
        let line = widgets::fit_line(Line::from(vec![Span::styled("ℹ ", app.theme.info()), Span::styled(note.clone(), app.theme.text())]), area.width as usize);
        f.render_widget(line, area);
        return;
    }
    let ctx = app.ctx();
    let mut items: Vec<(String, String, Target)> = Action::footer(ctx)
        .iter()
        .filter_map(|&a| app.keymap.hint(a).map(|k| (k, app.short_label(a), Target::Run(a))))
        .collect();
    if !app.tagged.is_empty() {
        items.insert(0, ("Esc".into(), format!("untag {}", app.tagged.len()), Target::Run(Action::UntagAll)));
    }
    widgets::hints(f, area, &items, &app.theme, &mut app.mouse);
}

// ---------------------------------------------------------------- shared helpers

/// Text colour that stays readable on the selection background.
pub fn on_selection(theme: &Theme) -> Color {
    match theme.selection {
        Color::Rgb(r, g, b) if (r as u32 * 299 + g as u32 * 587 + b as u32 * 114) / 1000 < 128 => Color::Reset,
        Color::Black | Color::DarkGray | Color::Reset | Color::Indexed(0..=8) => Color::Reset,
        _ => Color::Black,
    }
}

/// Style for a usage level: calm, busy, critical.
pub fn level(theme: &Theme, pct: f32) -> Style {
    if pct >= 85.0 {
        theme.error()
    } else if pct >= 60.0 {
        theme.warn()
    } else {
        theme.ok()
    }
}

/// Size with the unit coloured (htop's "highlight megabytes").
pub fn size_spans(theme: &Theme, bytes: u64) -> Vec<Span<'static>> {
    let (n, u) = fmt::size_parts(bytes);
    let us = match u {
        "B" | "K" => theme.dim(),
        "M" => theme.info(),
        "G" => theme.warn(),
        _ => theme.error(),
    };
    vec![Span::styled(n, theme.text()), Span::styled(u, us)]
}

/// Horizontal bar with eighth-block resolution: `█████▍   `.
pub fn hbar(pct: f32, cells: usize) -> (String, String) {
    const PARTS: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
    let eighths = ((pct.clamp(0.0, 100.0) / 100.0) * (cells * 8) as f32).round() as usize;
    let full = eighths / 8;
    let mut s = "█".repeat(full);
    if full < cells {
        s.push_str(PARTS[eighths % 8]);
    }
    let used = s.chars().count();
    (s, " ".repeat(cells.saturating_sub(used)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use crate::config::Config;
    use ratatui::{backend::TestBackend, Terminal};

    pub fn app() -> App {
        let cfg: Config = toml::from_str(crate::config::DEFAULT_TOML).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut a = App::new(cfg, std::path::PathBuf::from("/nonexistent/nattop.toml"), tx, true, Vec::new());
        a.toasts.dismiss_all();
        a.on_snapshot(Box::new(crate::sys::demo::snapshot(0)));
        a.on_snapshot(Box::new(crate::sys::demo::snapshot(5)));
        a
    }

    pub fn dump(app: &mut App, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| render(app, f)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..h).map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>().trim_end().to_string()).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn bars() {
        assert_eq!(hbar(50.0, 4), ("██".to_string(), "  ".to_string()));
        assert_eq!(hbar(100.0, 3).0, "███");
        assert_eq!(hbar(0.0, 3), (String::new(), "   ".to_string()));
    }

    #[test]
    fn every_tab_renders_at_every_size() {
        for tab in Tab::ALL {
            for (w, h) in [(60, 15), (80, 24), (120, 40), (220, 60)] {
                let mut a = app();
                a.set_tab(tab);
                a.on_snapshot(Box::new(crate::sys::demo::snapshot(7)));
                let s = dump(&mut a, w, h);
                assert!(s.contains(&tab.title()[..3]), "{tab:?} {w}x{h}\n{s}");
            }
        }
    }

    #[test]
    fn processes_screen() {
        let mut a = app();
        let s = dump(&mut a, 160, 40);
        for needle in ["Processes", "CPU time", "State", "Command", "firefox", "sleeping", "load", "Memory", "Network", "/ search"] {
            assert!(s.contains(needle), "missing {needle}\n{s}");
        }
        assert!(!s.contains("kworker"), "kernel threads should be hidden\n{s}");
    }

    #[test]
    fn popups_render() {
        let mut a = app();
        for act in [Action::Help, Action::Palette, Action::Sort, Action::Columns, Action::Signal, Action::IoPriority, Action::UserFilter, Action::Details, Action::Menu] {
            a.run(act);
            let s = dump(&mut a, 120, 40);
            assert!(a.popup.is_some(), "{act:?} opened nothing\n{s}");
            a.popup = None;
        }
    }
}

#[cfg(test)]
mod live {
    use super::tests::dump;
    use super::*;
    use crate::config::Config;

    /// Renders every tab from the real machine: `cargo test live -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_dump() {
        let cfg: Config = toml::from_str(crate::config::DEFAULT_TOML).unwrap();
        let mut h = crate::sys::spawn(std::time::Duration::from_millis(700), crate::sys::Wants::default());
        let mut app = App::new(cfg, std::path::PathBuf::from("/nonexistent/nattop.toml"), h.tx.clone(), true, Vec::new());
        app.toasts.dismiss_all();
        for tab in Tab::ALL {
            app.set_tab(tab);
            for _ in 0..3 {
                let s = h.rx.blocking_recv().unwrap();
                app.on_snapshot(s);
            }
            println!("{}\n", dump(&mut app, 200, 50));
        }
    }
}

#[cfg(test)]
mod look {
    use super::tests::{app, dump};
    use super::*;

    /// Prints demo screens with popups: `cargo test look -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn look() {
        let mut a = app();
        a.tables[0].sel = Some(25488);
        a.run(Action::Signal);
        if let Some(crate::app::Popup::Signal { masks, .. }) = &mut a.popup {
            *masks = Some(crate::sys::control::Masks::parse("SigBlk:\t0\nSigIgn:\t1000\nSigCgt:\t4003\n"));
        }
        println!("{}\n", dump(&mut a, 120, 40));
        println!("{}\n", dump(&mut a, 80, 20));
    }
}

/// Renders a demo frame to SVG for the README: `SHOT=out.svg [SHOT_TAB=Network] cargo test shot -- --ignored`.
#[cfg(test)]
mod shot {
    use super::tests::app;
    use super::*;
    use ratatui::{backend::TestBackend, style::Color, Terminal};

    const FG: &str = "#D8E1F2";
    const BG: &str = "#2B3240";
    const PALETTE: [&str; 16] = [
        "#1D2B34", "#ED6B72", "#9BCA96", "#EACB8B", "#C796C7", "#E89B6B", "#81A1C1", "#A9AFBC",
        "#485B6A", "#FF8A90", "#B9EBB4", "#FFE9A9", "#E5B4E5", "#F4B589", "#9FC9E0", "#F9FBFD",
    ];

    fn hex(c: Color, default: &str) -> String {
        let i = match c {
            Color::Reset => return default.into(),
            Color::Rgb(r, g, b) => return format!("#{r:02X}{g:02X}{b:02X}"),
            Color::Black => 0,
            Color::Red => 1,
            Color::Green => 2,
            Color::Yellow => 3,
            Color::Blue => 4,
            Color::Magenta => 5,
            Color::Cyan => 6,
            Color::Gray => 7,
            Color::DarkGray => 8,
            Color::LightRed => 9,
            Color::LightGreen => 10,
            Color::LightYellow => 11,
            Color::LightBlue => 12,
            Color::LightMagenta => 13,
            Color::LightCyan => 14,
            Color::White => 15,
            Color::Indexed(n) if n < 16 => n as usize,
            _ => return default.into(),
        };
        PALETTE[i].into()
    }

    #[test]
    #[ignore]
    fn shot() {
        let Ok(path) = std::env::var("SHOT") else { return };
        let (w, h) = (150u16, 27u16);
        let mut a = app();
        for t in 6..200 {
            a.on_snapshot(Box::new(crate::sys::demo::snapshot(t)));
        }
        a.tables[0].sel = Some(25488);
        if let Ok(tab) = std::env::var("SHOT_TAB") {
            a.set_tab(Tab::ALL.into_iter().find(|t| t.title() == tab).expect("tab title"));
        }
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| render(&mut a, f)).unwrap();
        let buf = term.backend().buffer().clone();
        let (cw, ch, pad) = (9.0f64, 19.0f64, 16.0f64);
        let (pw, ph) = (w as f64 * cw + pad * 2.0, h as f64 * ch + pad * 2.0);
        let mut s = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{pw}\" height=\"{ph}\" viewBox=\"0 0 {pw} {ph}\">\
             <rect width=\"100%\" height=\"100%\" rx=\"10\" fill=\"{BG}\"/>\
             <g font-family=\"JetBrainsMonoNL Nerd Font Mono, JetBrains Mono, monospace\" font-size=\"15\" xml:space=\"preserve\">"
        );
        for y in 0..h {
            for x in 0..w {
                let c = &buf[(x, y)];
                let rev = c.modifier.contains(Modifier::REVERSED);
                let (mut fg, mut bg) = (hex(c.fg, FG), hex(c.bg, BG));
                if rev {
                    std::mem::swap(&mut fg, &mut bg);
                }
                let (px, py) = (pad + x as f64 * cw, pad + y as f64 * ch);
                if bg != BG {
                    s += &format!("<rect x=\"{px}\" y=\"{py}\" width=\"{}\" height=\"{ch}\" fill=\"{bg}\"/>", cw + 0.5);
                }
                let sym = c.symbol();
                if sym.trim().is_empty() {
                    continue;
                }
                let esc = sym.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
                let bold = if c.modifier.contains(Modifier::BOLD) { " font-weight=\"bold\"" } else { "" };
                let ul = if c.modifier.contains(Modifier::UNDERLINED) { " text-decoration=\"underline\"" } else { "" };
                s += &format!("<text x=\"{px}\" y=\"{}\" fill=\"{fg}\"{bold}{ul}>{esc}</text>", py + ch * 0.76);
            }
        }
        s += "</g></svg>";
        std::fs::write(path, s).unwrap();
    }
}
