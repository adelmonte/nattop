//! Application state and input handling. Rendering lives in `view/`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, MouseButton, MouseEvent, MouseEventKind};
use ratatui::style::Color;

use crate::action::{Action, Ctx};
use crate::columns::{self, Col};
use crate::config::{Config, GraphMode};
use crate::core::keymap::{ActionSet, Keymap};
use crate::core::keys::KeyCombo;
use crate::history::History;
use crate::sys::control::{self, Masks, ESCALATE, ESCALATE_SECS, SIGNALS};
use crate::sys::details::{read_details, Details};
use crate::sys::net::Socket;
use crate::sys::process::{IoClass, Kind, Proc};
use crate::sys::{self, Snapshot, Wants};
use crate::ui::input::{InputOutcome, TextInput};
use crate::ui::mouse::MouseMap;
use crate::ui::palette::{Entry, Palette, PaletteOutcome};
use crate::ui::theme::{Theme, ThemeConfig};
use crate::ui::widgets::{ConfirmHit, Level, Toasts};

pub const ACCENT: Color = Color::Green;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Processes,
    Disk,
    Network,
    Gpu,
    System,
}

impl Tab {
    pub const ALL: [Tab; 5] = [Tab::Processes, Tab::Disk, Tab::Network, Tab::Gpu, Tab::System];

    pub fn title(self) -> &'static str {
        match self {
            Tab::Processes => "Processes",
            Tab::Disk => "Disk",
            Tab::Network => "Network",
            Tab::Gpu => "GPU",
            Tab::System => "System",
        }
    }

    pub fn ctx(self) -> Ctx {
        match self {
            Tab::Network => Ctx::Net,
            Tab::System => Ctx::System,
            _ => Ctx::Procs,
        }
    }

    /// Index into `App::tables` for tabs that show a process table.
    pub fn table(self) -> Option<usize> {
        match self {
            Tab::Processes => Some(0),
            Tab::Disk => Some(1),
            Tab::Gpu => Some(2),
            _ => None,
        }
    }
}

/// One process table (Processes, Disk and GPU tabs each have their own).
#[derive(Debug)]
pub struct Table {
    pub section: &'static str,
    pub cols: Vec<Col>,
    pub sort: Col,
    pub desc: bool,
    pub tree: bool,
    pub active_only: bool,
    pub sel: Option<i32>,
    pub sel_idx: usize,
    pub offset: usize,
    pub height: usize,
    pub collapsed: HashSet<i32>,
}

impl Table {
    fn from_config(section: &'static str, t: &crate::config::Table, defaults: &crate::config::Table, warnings: &mut Vec<String>) -> Self {
        let cols = columns::parse_list(t.columns.as_ref().or(defaults.columns.as_ref()).expect("default columns"), warnings, section);
        let sort_key = t.sort.as_ref().or(defaults.sort.as_ref()).expect("default sort");
        let sort = Col::from_key(sort_key).unwrap_or_else(|| {
            warnings.push(format!("[{section}] unknown sort column '{sort_key}'"));
            Col::Cpu
        });
        Self {
            section,
            cols,
            sort,
            desc: t.descending.or(defaults.descending).unwrap_or(true),
            tree: t.tree.unwrap_or(false),
            active_only: section == "gpu",
            sel: None,
            sel_idx: 0,
            offset: 0,
            height: 10,
            collapsed: HashSet::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetSort {
    Process,
    Proto,
    Local,
    Remote,
    State,
}

impl NetSort {
    pub const ALL: [NetSort; 5] = [NetSort::Process, NetSort::Proto, NetSort::Local, NetSort::Remote, NetSort::State];
    pub fn title(self) -> &'static str {
        match self {
            NetSort::Process => "Process",
            NetSort::Proto => "Proto",
            NetSort::Local => "Local",
            NetSort::Remote => "Remote",
            NetSort::State => "State",
        }
    }
}

#[derive(Debug)]
pub struct NetTable {
    pub sort: NetSort,
    pub desc: bool,
    pub sel: usize,
    pub offset: usize,
    pub height: usize,
}

/// One visible row of a process table.
#[derive(Clone, Debug)]
pub struct Row {
    pub idx: usize,
    /// Tree branch drawing in front of the command.
    pub prefix: String,
    pub collapsed: bool,
}

/// The search or filter bar.
#[derive(Debug)]
pub struct Finder {
    pub input: TextInput,
    pub focus: bool,
}

impl Finder {
    fn new(placeholder: &str) -> Self {
        Self { input: TextInput::default().with_placeholder(placeholder), focus: true }
    }
    pub fn query(&self) -> String {
        self.input.value().to_lowercase()
    }
}

/// What a mouse click can land on.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Tab(usize),
    Panel(Tab, Option<Col>),
    Header(Col),
    NetHeader(NetSort),
    Row(i32),
    NetRow(usize),
    Run(Action),
    Confirm(ConfirmHit),
    PaletteRow(usize),
    MenuRow(usize),
    ListRow(usize),
    DetailsTab(usize),
    SearchBar,
    FilterBar,
}

pub const DETAIL_TABS: [&str; 5] = ["Overview", "Environment", "Open files", "Memory map", "Limits"];

pub struct DetailsView {
    pub pid: i32,
    pub tab: usize,
    pub scroll: u16,
    pub max: u16,
    pub data: Details,
    pub proc: Option<Proc>,
}

/// Plain-English I/O priority choices for the picker.
pub const IO_CHOICES: [(&str, IoClass, u8); 6] = [
    ("Automatic (follows nice)", IoClass::Auto, 0),
    ("Normal, high (0)", IoClass::BestEffort, 0),
    ("Normal (4)", IoClass::BestEffort, 4),
    ("Normal, low (7)", IoClass::BestEffort, 7),
    ("Idle: only when the disk is free", IoClass::Idle, 0),
    ("Realtime: ahead of everything (root)", IoClass::Realtime, 4),
];

pub enum Popup {
    Help { scroll: u16, max: u16 },
    Palette(Palette<Action>),
    Menu { items: Vec<Action>, sel: usize, at: (u16, u16) },
    Confirm { title: String, msg: String, yes: String, yes_sel: bool, pids: Vec<i32>, sig: i32 },
    /// `typed` holds digits typed so far (signal numbers can be two digits).
    Signal { sel: usize, pids: Vec<i32>, typed: String, masks: Option<Masks> },
    Sort { sel: usize, items: Vec<Col> },
    Columns { sel: usize, items: Vec<(Col, bool)> },
    IoPrio { sel: usize, pids: Vec<i32> },
    User { sel: usize, items: Vec<(Option<u32>, String)> },
    Details(Box<DetailsView>),
}

impl Popup {
    /// (selected row, row count) for simple pick lists.
    fn list(&mut self) -> Option<(&mut usize, usize)> {
        match self {
            Popup::Signal { sel, .. } => Some((sel, SIGNALS.len())),
            Popup::Sort { sel, items } => Some((sel, items.len())),
            Popup::Columns { sel, items } => Some((sel, items.len())),
            Popup::IoPrio { sel, .. } => Some((sel, IO_CHOICES.len())),
            Popup::User { sel, items } => Some((sel, items.len())),
            Popup::Menu { sel, items, .. } => Some((sel, items.len())),
            _ => None,
        }
    }
}

pub struct App {
    pub cfg: Config,
    pub cfg_path: PathBuf,
    pub theme: Theme,
    pub keymap: Keymap<Action>,
    pub demo: bool,
    sampler: Sender<sys::Cmd>,
    wants: Wants,

    pub snap: Box<Snapshot>,
    pub hist: History,
    pub loaded: bool,
    pub tab: Tab,
    pub tables: [Table; 3],
    pub net: NetTable,
    pub sys_scroll: u16,
    pub sys_max: u16,
    pub search: Option<Finder>,
    pub filter: Option<Finder>,
    pub user_filter: Option<(u32, String)>,
    pub tagged: HashSet<i32>,
    pub paused: bool,
    pub interval: f64,
    pub graphs: GraphMode,
    pub popup: Option<Popup>,
    pub toasts: Toasts,
    /// A short explanation shown in place of the footer (e.g. a column's meaning).
    pub note: Option<(String, Instant)>,
    pub mouse: MouseMap<Target>,
    last_click: Option<(Instant, Target)>,
    pub tick: u64,
    pub quit: bool,
    last_signal: i32,
    /// TERM sent with a KILL follow-up: (pid, start time, when to check).
    escalations: Vec<(i32, f64, Instant)>,
}

const INTERVALS: [f64; 8] = [0.25, 0.5, 1.0, 1.5, 2.0, 3.0, 5.0, 10.0];

/// nattop follows the terminal's own palette unless the config says otherwise.
fn ansi_theme(cfg: &ThemeConfig) -> ThemeConfig {
    let mut t = cfg.clone();
    let d = |slot: &mut Option<String>, v: &str| {
        slot.get_or_insert_with(|| v.to_string());
    };
    d(&mut t.dim, "gray");
    d(&mut t.border, "darkgray");
    d(&mut t.selection, "cyan");
    d(&mut t.ok, "green");
    d(&mut t.warn, "yellow");
    d(&mut t.error, "red");
    d(&mut t.info, "cyan");
    t
}

impl App {
    pub fn new(cfg: Config, cfg_path: PathBuf, sampler: Sender<sys::Cmd>, demo: bool, mut warnings: Vec<String>) -> Self {
        let (keymap, kw) = Keymap::build(&cfg.keys);
        warnings.extend(kw);
        let theme = Theme::from_config(&ansi_theme(&cfg.theme), ACCENT, &mut warnings);
        let defaults: Config = toml::from_str(crate::config::DEFAULT_TOML).expect("default config parses");
        let tables = [
            Table::from_config("processes", &cfg.processes, &defaults.processes, &mut warnings),
            Table::from_config("disk", &cfg.disk, &defaults.disk, &mut warnings),
            Table::from_config("gpu", &cfg.gpu, &defaults.gpu, &mut warnings),
        ];
        let mut toasts = Toasts::default();
        for w in warnings {
            toasts.push(Level::Warn, w);
        }
        if demo {
            toasts.push(Level::Info, "Demo mode: fake data, signals are not sent");
        }
        let interval = cfg.general.interval.clamp(0.1, 60.0);
        let graphs = cfg.general.graphs;
        let mut app = Self {
            cfg,
            cfg_path,
            theme,
            keymap,
            demo,
            sampler,
            wants: Wants::default(),
            snap: Box::default(),
            hist: History::default(),
            loaded: false,
            tab: Tab::Processes,
            tables,
            net: NetTable { sort: NetSort::Process, desc: false, sel: 0, offset: 0, height: 10 },
            sys_scroll: 0,
            sys_max: 0,
            search: None,
            filter: None,
            user_filter: None,
            tagged: HashSet::new(),
            paused: false,
            interval,
            graphs,
            popup: None,
            toasts,
            note: None,
            mouse: MouseMap::default(),
            last_click: None,
            tick: 0,
            quit: false,
            last_signal: libc::SIGTERM,
            escalations: Vec::new(),
        };
        app.sync_wants();
        app
    }

    /// The expensive extras the sampler should collect for what's on screen.
    pub fn wanted(&self) -> Wants {
        let gpu_cols = self.tab.table().is_some_and(|t| self.tables[t].cols.iter().any(|c| matches!(c, Col::Gpu | Col::GpuMem)));
        Wants {
            sockets: self.tab == Tab::Network,
            gpu_clients: self.tab == Tab::Gpu || gpu_cols,
            threads: !self.cfg.display.hide_threads,
            highlight: Duration::from_secs(self.cfg.general.highlight_changes),
        }
    }

    fn sync_wants(&mut self) {
        let w = self.wanted();
        if w != self.wants {
            self.wants = w.clone();
            let _ = self.sampler.send(sys::Cmd::Wants(w));
        }
    }

    pub fn ctx(&self) -> Ctx {
        self.tab.ctx()
    }

    pub fn ncpu(&self) -> usize {
        self.snap.cpu.cores.len().max(1)
    }

    /// CPU% as configured: whole-machine or per-core scale.
    pub fn cpu_pct(&self, p: &Proc) -> f32 {
        if self.cfg.display.normalize_cpu { p.cpu_pct / self.ncpu() as f32 } else { p.cpu_pct }
    }

    pub fn note(&mut self, s: impl Into<String>) {
        self.note = Some((s.into(), Instant::now()));
    }

    // ------------------------------------------------------------ snapshots

    pub fn on_snapshot(&mut self, s: Box<Snapshot>) {
        if self.paused && self.loaded {
            return;
        }
        self.escalate(&s);
        self.hist.push(&s);
        self.snap = s;
        self.loaded = true;
        if let Some(Popup::Details(d)) = &mut self.popup {
            d.proc = self.snap.procs.iter().find(|p| p.pid == d.pid).cloned();
        }
        self.tagged.retain(|pid| self.snap.procs.iter().any(|p| p.pid == *pid));
        for t in 0..self.tables.len() {
            self.fix_selection(t);
        }
    }

    /// Follow up a TERM with KILL for processes that are still running when their time is up.
    fn escalate(&mut self, s: &Snapshot) {
        let now = Instant::now();
        let (due, wait): (Vec<_>, Vec<_>) = std::mem::take(&mut self.escalations).into_iter().partition(|e| e.2 <= now);
        self.escalations = wait;
        for (pid, start, _) in due {
            let Some(p) = s.procs.iter().find(|p| p.pid == pid && p.start == start && p.state != 'Z') else { continue };
            let who = format!("{} ({pid})", p.command_parts(false).1);
            match control::send_signal(pid, libc::SIGKILL) {
                Ok(()) => self.toasts.push(Level::Warn, format!("{who} ignored TERM for {ESCALATE_SECS} s; sent KILL")),
                Err(e) => self.toasts.push(Level::Error, format!("KILL {who}: {e}")),
            }
        }
    }

    // ------------------------------------------------------------ process rows

    fn active(&self, t: usize, p: &Proc) -> bool {
        match t {
            1 => p.io_rate().is_some_and(|r| r > 0.0),
            2 => p.gpu_mem.is_some_and(|m| m > 0) || p.gpu_pct.is_some_and(|g| g > 0.0),
            _ => p.cpu_pct > 0.0 || p.state == 'R' || p.state == 'D',
        }
    }

    fn visible(&self, t: usize, p: &Proc, q: &str) -> bool {
        let d = &self.cfg.display;
        if (p.kind == Kind::Kernel && d.hide_kernel_threads) || (p.kind == Kind::Thread && d.hide_threads) {
            return false;
        }
        if let Some((uid, _)) = &self.user_filter
            && p.uid != *uid
        {
            return false;
        }
        if self.tables[t].active_only && !self.active(t, p) {
            return false;
        }
        q.is_empty() || p.haystack().to_lowercase().contains(q)
    }

    /// Visible rows of process table `t`, sorted (and nested in tree view).
    pub fn rows(&self, t: usize) -> Vec<Row> {
        let tb = &self.tables[t];
        let procs = &self.snap.procs;
        let q = self.filter.as_ref().map(|f| f.query()).unwrap_or_default();
        let mut idx: Vec<usize> = (0..procs.len()).filter(|&i| self.visible(t, &procs[i], &q)).collect();
        let (sort, desc) = (tb.sort, tb.desc);
        idx.sort_by(|&a, &b| {
            let o = sort.cmp(&procs[a], &procs[b]);
            let o = if desc { o.reverse() } else { o };
            o.then(procs[a].pid.cmp(&procs[b].pid))
        });
        if !tb.tree {
            return idx.into_iter().map(|idx| Row { idx, prefix: String::new(), collapsed: false }).collect();
        }
        let present: HashSet<i32> = idx.iter().map(|&i| procs[i].pid).collect();
        let mut children: HashMap<i32, Vec<usize>> = HashMap::new();
        let mut roots = Vec::new();
        for &i in &idx {
            let p = &procs[i];
            if p.ppid != p.pid && present.contains(&p.ppid) {
                children.entry(p.ppid).or_default().push(i);
            } else {
                roots.push(i);
            }
        }
        let mut out = Vec::with_capacity(idx.len());
        #[allow(clippy::too_many_arguments)]
        fn walk(i: usize, lead: &str, last: bool, depth: usize, procs: &[Proc], ch: &HashMap<i32, Vec<usize>>, col: &HashSet<i32>, out: &mut Vec<Row>) {
            let pid = procs[i].pid;
            let kids = ch.get(&pid);
            let collapsed = col.contains(&pid) && kids.is_some();
            let branch = if depth == 0 { String::new() } else { format!("{lead}{}", if last { "└─ " } else { "├─ " }) };
            out.push(Row { idx: i, prefix: branch, collapsed });
            if collapsed {
                return;
            }
            if let Some(k) = kids {
                let next_lead = if depth == 0 { String::new() } else { format!("{lead}{}", if last { "   " } else { "│  " }) };
                for (n, &c) in k.iter().enumerate() {
                    walk(c, &next_lead, n + 1 == k.len(), depth + 1, procs, ch, col, out);
                }
            }
        }
        for &r in &roots {
            walk(r, "", true, 0, procs, &children, &tb.collapsed, &mut out);
        }
        out
    }

    pub fn proc_by_pid(&self, pid: i32) -> Option<&Proc> {
        self.snap.procs.iter().find(|p| p.pid == pid)
    }

    pub fn selected(&self) -> Option<&Proc> {
        let t = self.tab.table()?;
        self.proc_by_pid(self.tables[t].sel?)
    }

    fn fix_selection(&mut self, t: usize) {
        let rows = self.rows(t);
        let procs = &self.snap.procs;
        let tb = &mut self.tables[t];
        if rows.is_empty() {
            tb.sel = None;
            return;
        }
        match tb.sel.and_then(|pid| rows.iter().position(|r| procs[r.idx].pid == pid)) {
            Some(i) => tb.sel_idx = i,
            None => {
                // The selected process is gone: stay at the same height in the list.
                tb.sel_idx = tb.sel_idx.min(rows.len() - 1);
                tb.sel = Some(procs[rows[tb.sel_idx].idx].pid);
            }
        }
    }

    fn select_row(&mut self, t: usize, i: usize) {
        let rows = self.rows(t);
        if let Some(r) = rows.get(i.min(rows.len().saturating_sub(1))) {
            self.tables[t].sel = Some(self.snap.procs[r.idx].pid);
            self.tables[t].sel_idx = i.min(rows.len() - 1);
        }
    }

    fn move_sel(&mut self, delta: isize) {
        match self.tab.table() {
            Some(t) => {
                let n = self.rows(t).len();
                if n == 0 {
                    return;
                }
                let cur = self.tables[t].sel_idx as isize;
                self.select_row(t, (cur + delta).clamp(0, n as isize - 1) as usize);
            }
            None if self.tab == Tab::Network => {
                let n = self.net_rows().len();
                self.net.sel = (self.net.sel as isize + delta).clamp(0, n.saturating_sub(1) as isize) as usize;
            }
            None => self.sys_scroll = (self.sys_scroll as isize + delta).clamp(0, self.sys_max as isize) as u16,
        }
    }

    fn page(&self) -> isize {
        match self.tab.table() {
            Some(t) => self.tables[t].height.max(2) as isize - 1,
            None if self.tab == Tab::Network => self.net.height.max(2) as isize - 1,
            None => 10,
        }
    }

    /// Selected process, or the tagged ones if any are tagged.
    fn targets(&self) -> Vec<i32> {
        if !self.tagged.is_empty() {
            let mut v: Vec<i32> = self.tagged.iter().copied().collect();
            v.sort();
            return v;
        }
        self.selected().map(|p| vec![p.pid]).unwrap_or_default()
    }

    fn describe(&self, pids: &[i32]) -> String {
        match pids {
            [pid] => match self.proc_by_pid(*pid) {
                Some(p) => format!("{} ({pid})", p.command_parts(false).1),
                None => format!("process {pid}"),
            },
            _ => format!("{} processes", pids.len()),
        }
    }

    // ------------------------------------------------------------ network rows

    /// Indexes into `snap.sockets`, filtered and sorted.
    pub fn net_rows(&self) -> Vec<usize> {
        let Some(socks) = &self.snap.sockets else { return Vec::new() };
        let q = self.filter.as_ref().map(|f| f.query()).unwrap_or_default();
        let mut v: Vec<usize> = (0..socks.len()).filter(|&i| q.is_empty() || sock_text(&socks[i]).to_lowercase().contains(&q)).collect();
        let key = |s: &Socket| -> String {
            match self.net.sort {
                // Sockets whose owner we can't see sort after the known ones.
                NetSort::Process => if s.pid.is_some() { format!("{}{:010}", s.process.to_lowercase(), s.pid.unwrap_or(0)) } else { format!("~{:010}", s.uid) },
                NetSort::Proto => format!("{:?}{}", s.proto, s.local.port()),
                NetSort::Local => format!("{:05}{}", s.local.port(), s.local.ip()),
                NetSort::Remote => s.remote.map(|r| r.to_string()).unwrap_or_else(|| "~".into()),
                NetSort::State => s.state.to_string(),
            }
        };
        v.sort_by_cached_key(|&i| (key(&socks[i]), socks[i].inode));
        if self.net.desc {
            v.reverse();
        }
        v
    }

    // ------------------------------------------------------------ search

    fn search_from(&mut self, start: usize, forward: bool) {
        let Some(q) = self.search.as_ref().map(|s| s.query()).filter(|q| !q.is_empty()) else { return };
        match self.tab.table() {
            Some(t) => {
                let rows = self.rows(t);
                let n = rows.len();
                for k in 0..n {
                    let i = if forward { (start + k) % n } else { (start + n - k % n) % n };
                    if self.snap.procs[rows[i].idx].haystack().to_lowercase().contains(&q) {
                        self.select_row(t, i);
                        return;
                    }
                }
            }
            None if self.tab == Tab::Network => {
                let rows = self.net_rows();
                let socks = self.snap.sockets.as_deref().unwrap_or(&[]);
                let n = rows.len();
                for k in 0..n {
                    let i = if forward { (start + k) % n } else { (start + n - k % n) % n };
                    if sock_text(&socks[rows[i]]).to_lowercase().contains(&q) {
                        self.net.sel = i;
                        return;
                    }
                }
            }
            None => {}
        }
        self.note(format!("No match for “{q}”"));
    }

    fn cur_index(&self) -> usize {
        match self.tab.table() {
            Some(t) => self.tables[t].sel_idx,
            None => self.net.sel,
        }
    }

    /// Advances timers; true when that changed what's on screen.
    pub fn on_tick(&mut self) -> bool {
        self.tick = self.tick.wrapping_add(1);
        let mut changed = self.toasts.prune();
        if self.note.as_ref().is_some_and(|(_, at)| at.elapsed() > Duration::from_secs(6)) {
            self.note = None;
            changed = true;
        }
        changed
    }

    // ------------------------------------------------------------ terminal events

    pub fn on_event(&mut self, ev: Event) {
        match ev {
            Event::Key(k) if k.kind != KeyEventKind::Release => self.on_key(k),
            Event::Mouse(m) if self.cfg.general.mouse => self.on_mouse(m),
            Event::Paste(s) => self.on_paste(&s),
            _ => {}
        }
    }

    fn on_paste(&mut self, s: &str) {
        let s = s.lines().next().unwrap_or("");
        match &mut self.popup {
            Some(Popup::Palette(p)) => p.input.insert_str(s),
            Some(_) => {}
            None => {
                if let Some(f) = self.filter.as_mut().filter(|f| f.focus) {
                    f.input.insert_str(s);
                } else if let Some(f) = self.search.as_mut().filter(|f| f.focus) {
                    f.input.insert_str(s);
                }
            }
        }
    }

    fn on_key(&mut self, k: KeyEvent) {
        if self.popup.is_some() {
            return self.popup_key(k);
        }
        if self.search.as_ref().is_some_and(|s| s.focus) {
            return self.finder_key(k, true);
        }
        if self.filter.as_ref().is_some_and(|s| s.focus) {
            return self.finder_key(k, false);
        }
        if k.code == KeyCode::Esc {
            if self.search.is_some() || self.filter.is_some() || self.user_filter.is_some() {
                self.search = None;
                self.filter = None;
                self.user_filter = None;
                self.refresh_rows();
            } else if !self.tagged.is_empty() {
                self.tagged.clear();
            } else {
                self.toasts.dismiss_all();
            }
            return;
        }
        let combo = KeyCombo::from_event(&k);
        let ctx = self.ctx();
        if let Some(&a) = self.keymap.actions_for(&combo).iter().find(|a| a.available(ctx)) {
            self.run(a);
        }
    }

    fn finder_key(&mut self, k: KeyEvent, search: bool) {
        let combo = KeyCombo::from_event(&k);
        let f = if search { self.search.as_mut() } else { self.filter.as_mut() };
        let Some(f) = f else { return };
        match f.input.handle_key(&k) {
            InputOutcome::Submit => {
                f.focus = false;
                if f.input.is_empty() {
                    if search { self.search = None } else { self.filter = None }
                }
            }
            InputOutcome::Cancel => {
                if search { self.search = None } else { self.filter = None }
            }
            InputOutcome::Changed => {
                if search {
                    let at = self.cur_index();
                    self.search_from(at, true);
                }
            }
            InputOutcome::Ignored | InputOutcome::Moved => {
                // Keep navigation working while typing.
                if let Some(&a) = self.keymap.actions_for(&combo).iter().find(|a| matches!(a, Action::Up | Action::Down | Action::PageUp | Action::PageDown)) {
                    self.run(a);
                }
            }
        }
        self.refresh_rows();
    }

    fn refresh_rows(&mut self) {
        for t in 0..self.tables.len() {
            self.fix_selection(t);
        }
        let n = self.net_rows().len();
        self.net.sel = self.net.sel.min(n.saturating_sub(1));
    }

    fn popup_key(&mut self, k: KeyEvent) {
        use KeyCode::*;
        let combo = KeyCombo::from_event(&k);
        let Some(mut popup) = self.popup.take() else { return };
        // Shared list navigation.
        if let Some((sel, n)) = popup.list() {
            let n = n.max(1);
            match k.code {
                Down | Char('j') | Tab => {
                    *sel = (*sel + 1) % n;
                    self.popup = Some(popup);
                    return;
                }
                Up | Char('k') | BackTab => {
                    *sel = (*sel + n - 1) % n;
                    self.popup = Some(popup);
                    return;
                }
                Home | Char('g') => {
                    *sel = 0;
                    self.popup = Some(popup);
                    return;
                }
                End | Char('G') => {
                    *sel = n - 1;
                    self.popup = Some(popup);
                    return;
                }
                Esc | Char('q') => return,
                _ => {}
            }
        }
        match popup {
            Popup::Help { ref mut scroll, max } => match k.code {
                Esc | Char('q') | Char('?') | Enter => return,
                Down | Char('j') => *scroll = (*scroll + 1).min(max),
                Up | Char('k') => *scroll = scroll.saturating_sub(1),
                PageDown | Char(' ') => *scroll = (*scroll + 10).min(max),
                PageUp => *scroll = scroll.saturating_sub(10),
                Home | Char('g') => *scroll = 0,
                End | Char('G') => *scroll = max,
                _ => {}
            },
            Popup::Palette(ref mut p) => match p.handle_key(&k) {
                PaletteOutcome::Run(a) => return self.run(a),
                PaletteOutcome::Close => return,
                PaletteOutcome::None => {}
            },
            Popup::Menu { ref items, sel, .. } => match k.code {
                Enter | Char(' ') => {
                    if let Some(&a) = items.get(sel) {
                        self.run(a);
                    }
                    return;
                }
                _ => {
                    if let Some(&a) = items.iter().find(|&&a| self.keymap.keys_for(a).contains(&combo)) {
                        return self.run(a);
                    }
                }
            },
            Popup::Confirm { ref mut yes_sel, ref pids, sig, .. } => match k.code {
                Esc | Char('n') | Char('q') => return,
                Left | Right | Tab | BackTab | Char('h') | Char('l') => *yes_sel = !*yes_sel,
                Char('y') => return self.send_signal(pids.clone(), sig),
                Enter => {
                    if *yes_sel {
                        self.send_signal(pids.clone(), sig);
                    }
                    return;
                }
                _ => {}
            },
            Popup::Signal { ref mut sel, ref pids, ref mut typed, .. } => match k.code {
                Enter => {
                    let pids = pids.clone();
                    return self.confirm_signal(pids, SIGNALS[*sel].num);
                }
                Backspace => {
                    typed.pop();
                }
                // Typing a number picks it like `kill -9`; it waits when another digit could follow (1 → 15).
                Char(c) if c.is_ascii_digit() => {
                    typed.push(c);
                    let n: i32 = typed.parse().unwrap_or(0);
                    match SIGNALS.iter().position(|s| s.num == n) {
                        Some(i) => {
                            *sel = i;
                            if n * 10 > 31 {
                                let pids = pids.clone();
                                return self.confirm_signal(pids, n);
                            }
                        }
                        None if n * 10 > 31 => typed.clear(),
                        None => {}
                    }
                }
                _ => {}
            },
            Popup::Sort { sel, ref items } => {
                if k.code == Enter {
                    if let (Some(t), Some(&c)) = (self.tab.table(), items.get(sel)) {
                        self.set_sort(t, c);
                    }
                    return;
                }
            }
            Popup::Columns { ref mut sel, ref mut items } => match k.code {
                Char(' ') | Enter => {
                    if items[*sel].0 != Col::Command {
                        items[*sel].1 = !items[*sel].1;
                    }
                    if k.code == Enter {
                        let cols: Vec<Col> = items.iter().filter(|c| c.1).map(|c| c.0).collect();
                        self.set_columns(cols);
                        return;
                    }
                }
                Char('J') if *sel + 1 < items.len() - 1 => {
                    items.swap(*sel, *sel + 1);
                    *sel += 1;
                }
                Char('K') if *sel > 0 && items[*sel].0 != Col::Command => {
                    items.swap(*sel, *sel - 1);
                    *sel -= 1;
                }
                _ => {}
            },
            Popup::IoPrio { sel, ref pids } => {
                if k.code == Enter {
                    let pids = pids.clone();
                    return self.set_ioprio(pids, sel);
                }
            }
            Popup::User { sel, ref items } => {
                if k.code == Enter {
                    self.user_filter = items.get(sel).and_then(|(u, n)| u.map(|u| (u, n.clone())));
                    self.refresh_rows();
                    return;
                }
            }
            Popup::Details(ref mut d) => match k.code {
                Esc | Char('q') | Enter => return,
                Down | Char('j') => d.scroll = (d.scroll + 1).min(d.max),
                Up | Char('k') => d.scroll = d.scroll.saturating_sub(1),
                PageDown | Char(' ') => d.scroll = (d.scroll + 10).min(d.max),
                PageUp => d.scroll = d.scroll.saturating_sub(10),
                Home | Char('g') => d.scroll = 0,
                End | Char('G') => d.scroll = d.max,
                Tab | Right | Char('l') => {
                    d.tab = (d.tab + 1) % DETAIL_TABS.len();
                    d.scroll = 0;
                }
                BackTab | Left | Char('h') => {
                    d.tab = (d.tab + DETAIL_TABS.len() - 1) % DETAIL_TABS.len();
                    d.scroll = 0;
                }
                Char(c @ '1'..='5') => {
                    d.tab = c as usize - '1' as usize;
                    d.scroll = 0;
                }
                Char('r') if !self.demo => d.data = read_details(d.pid),
                Char('x') => {
                    let pid = d.pid;
                    return self.open_signal(vec![pid]);
                }
                _ => {}
            },
        }
        self.popup = Some(popup);
    }

    // ------------------------------------------------------------ mouse

    fn on_mouse(&mut self, m: MouseEvent) {
        let hit = self.mouse.hit(m.column, m.row);
        match m.kind {
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                let d: isize = if m.kind == MouseEventKind::ScrollDown { 1 } else { -1 };
                match &mut self.popup {
                    Some(Popup::Help { scroll, max }) => *scroll = (*scroll as isize + d * 3).clamp(0, *max as isize) as u16,
                    Some(Popup::Details(dv)) => dv.scroll = (dv.scroll as isize + d * 3).clamp(0, dv.max as isize) as u16,
                    Some(p) => {
                        if let Some((sel, n)) = p.list() {
                            *sel = (*sel as isize + d).clamp(0, n.saturating_sub(1) as isize) as usize;
                        }
                    }
                    None => self.move_sel(d * 3),
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                let Some((rect, t)) = hit else {
                    // Click outside a popup closes it.
                    self.popup = None;
                    return;
                };
                let double = self.last_click.as_ref().is_some_and(|(at, prev)| *prev == t && at.elapsed() < Duration::from_millis(400));
                self.last_click = Some((Instant::now(), t.clone()));
                self.click(t, double, m.column.saturating_sub(rect.x));
            }
            MouseEventKind::Down(MouseButton::Right) => {
                if self.popup.is_some() {
                    return;
                }
                if let Some((_, Target::Row(pid))) = hit {
                    self.click(Target::Row(pid), false, 0);
                    self.open_menu(Some((m.column, m.row)));
                }
            }
            _ => {}
        }
    }

    fn click(&mut self, t: Target, double: bool, rel_x: u16) {
        match t {
            Target::Tab(i) => self.set_tab(Tab::ALL[i.min(Tab::ALL.len() - 1)]),
            Target::Panel(tab, sort) => {
                self.set_tab(tab);
                if let (Some(c), Some(t)) = (sort, tab.table()) {
                    self.tables[t].sort = c;
                    self.tables[t].desc = true;
                }
            }
            Target::Header(c) => {
                if let Some(t) = self.tab.table() {
                    self.set_sort(t, c);
                    self.note(format!("{}: {}", c.info().title, c.info().desc));
                }
            }
            Target::NetHeader(s) => {
                if self.net.sort == s {
                    self.net.desc = !self.net.desc;
                } else {
                    self.net.sort = s;
                    self.net.desc = false;
                }
            }
            Target::Row(pid) => {
                self.unfocus_finders();
                if let Some(t) = self.tab.table() {
                    self.tables[t].sel = Some(pid);
                    self.fix_selection(t);
                    if double {
                        self.last_click = None;
                        self.run(Action::Details);
                    }
                }
            }
            Target::NetRow(i) => {
                self.unfocus_finders();
                self.net.sel = i;
                if double {
                    self.last_click = None;
                    self.run(Action::Details);
                }
            }
            Target::Run(a) => {
                if matches!(self.popup, Some(Popup::Menu { .. })) {
                    self.popup = None;
                }
                if self.popup.is_none() {
                    self.run(a);
                }
            }
            Target::Confirm(h) => {
                if let Some(Popup::Confirm { pids, sig, .. }) = self.popup.take()
                    && h == ConfirmHit::Yes
                {
                    self.send_signal(pids, sig);
                }
            }
            Target::PaletteRow(row) => {
                if let Some(Popup::Palette(p)) = &self.popup
                    && let Some(a) = p.value_at(row)
                {
                    self.popup = None;
                    self.run(a);
                }
            }
            Target::MenuRow(row) | Target::ListRow(row) => {
                let Some(p) = self.popup.as_mut() else { return };
                if let Some((sel, _)) = p.list() {
                    *sel = row;
                }
                // Columns toggle on a single click; other lists pick on click.
                if let Some(Popup::Columns { items, .. }) = self.popup.as_mut() {
                    if items[row].0 != Col::Command {
                        items[row].1 = !items[row].1;
                    }
                    if double {
                        // A double click is two toggles; undo the second.
                        items[row].1 = !items[row].1;
                    }
                    return;
                }
                self.popup_key(KeyEvent::from(KeyCode::Enter));
            }
            Target::DetailsTab(i) => {
                if let Some(Popup::Details(d)) = &mut self.popup {
                    d.tab = i;
                    d.scroll = 0;
                }
            }
            Target::SearchBar => {
                if let Some(s) = &mut self.search {
                    s.input.click(rel_x.saturating_sub(2));
                    s.focus = true;
                }
            }
            Target::FilterBar => {
                if let Some(s) = &mut self.filter {
                    s.input.click(rel_x.saturating_sub(2));
                    s.focus = true;
                }
            }
        }
    }

    fn unfocus_finders(&mut self) {
        for f in [&mut self.search, &mut self.filter].into_iter().flatten() {
            f.focus = false;
        }
    }

    // ------------------------------------------------------------ actions

    pub fn set_tab(&mut self, t: Tab) {
        self.tab = t;
        self.search = None;
        self.sync_wants();
    }

    fn set_sort(&mut self, t: usize, c: Col) {
        let tb = &mut self.tables[t];
        if tb.sort == c {
            tb.desc = !tb.desc;
        } else {
            tb.sort = c;
            tb.desc = c.info().desc_first;
        }
        let (section, key, desc) = (tb.section, c.info().key, tb.desc);
        self.save(section, "sort", toml_edit::value(key));
        self.save(section, "descending", toml_edit::value(desc));
    }

    fn set_columns(&mut self, cols: Vec<Col>) {
        let Some(t) = self.tab.table() else { return };
        let mut cols = columns::parse_list(&cols.iter().map(|c| c.info().key.to_string()).collect::<Vec<_>>(), &mut Vec::new(), "");
        cols.dedup();
        let mut arr = toml_edit::Array::new();
        for c in &cols {
            arr.push(c.info().key);
        }
        self.tables[t].cols = cols;
        let section = self.tables[t].section;
        self.save(section, "columns", toml_edit::value(arr));
        self.sync_wants();
    }

    fn save(&mut self, table: &str, key: &str, value: toml_edit::Item) {
        if self.demo {
            return;
        }
        if let Err(e) = crate::core::config::set_value(&self.cfg_path, table, key, value) {
            self.toasts.push(Level::Warn, format!("Couldn't save setting: {e}"));
        }
    }

    fn open_menu(&mut self, at: Option<(u16, u16)>) {
        if self.selected().is_none() {
            return;
        }
        let items = vec![
            Action::Details,
            Action::Signal,
            Action::Kill,
            Action::NiceDown,
            Action::NiceUp,
            Action::IoPriority,
            Action::Tag,
            Action::TagChildren,
            Action::Yank,
        ];
        self.popup = Some(Popup::Menu { items, sel: 0, at: at.unwrap_or((0, 0)) });
    }

    /// Label for an action given the current state (e.g. Tag vs Untag).
    pub fn action_label(&self, a: Action) -> String {
        let sel = self.selected();
        match a {
            Action::Tag if sel.is_some_and(|p| self.tagged.contains(&p.pid)) => "Untag".into(),
            Action::Pause if self.paused => "Resume updates".into(),
            other => other.description().into(),
        }
    }

    /// Short footer word.
    pub fn short_label(&self, a: Action) -> String {
        match a {
            Action::Search => "search".into(),
            Action::Filter => "filter".into(),
            Action::Sort => "sort".into(),
            Action::SortNext => "sort".into(),
            Action::Reverse => "reverse".into(),
            Action::Tree => "tree".into(),
            Action::Signal => "signal".into(),
            Action::NiceDown => "nice−".into(),
            Action::NiceUp => "nice+".into(),
            Action::Details if self.tab == Tab::Network => "go to process".into(),
            Action::Details => "details".into(),
            Action::Menu => "menu".into(),
            Action::Columns => "columns".into(),
            Action::Help => "help".into(),
            Action::Graphs => "graphs".into(),
            Action::Pause => if self.paused { "resume" } else { "pause" }.into(),
            other => other.name().replace('_', " "),
        }
    }

    fn toggle_display(&mut self, key: &str) {
        let d = &mut self.cfg.display;
        let (v, label) = match key {
            "hide_kernel_threads" => {
                d.hide_kernel_threads = !d.hide_kernel_threads;
                (d.hide_kernel_threads, if d.hide_kernel_threads { "Kernel threads hidden" } else { "Showing kernel threads" })
            }
            "hide_threads" => {
                d.hide_threads = !d.hide_threads;
                (d.hide_threads, if d.hide_threads { "Threads hidden" } else { "Showing threads" })
            }
            _ => {
                d.full_path = !d.full_path;
                (d.full_path, if d.full_path { "Showing program paths" } else { "Program paths hidden" })
            }
        };
        self.note(label);
        self.save("display", key, toml_edit::value(v));
        self.sync_wants();
        let _ = self.sampler.send(sys::Cmd::Refresh);
        self.refresh_rows();
    }

    pub fn run(&mut self, a: Action) {
        self.popup = None;
        let t = self.tab.table();
        match a {
            Action::Quit => self.quit = true,
            Action::Help => self.popup = Some(Popup::Help { scroll: 0, max: 0 }),
            Action::Palette => {
                let ctx = self.ctx();
                let entries = Action::all()
                    .iter()
                    .filter(|a| a.available(ctx) && !matches!(a, Action::Palette | Action::Up | Action::Down))
                    .map(|&a| Entry { label: self.action_label(a), keys: self.keymap.keys_label(a), value: a })
                    .collect();
                self.popup = Some(Popup::Palette(Palette::new(entries)));
            }
            Action::NextTab | Action::PrevTab => {
                let i = Tab::ALL.iter().position(|x| *x == self.tab).unwrap_or(0);
                let n = Tab::ALL.len();
                self.set_tab(Tab::ALL[if a == Action::NextTab { (i + 1) % n } else { (i + n - 1) % n }]);
            }
            Action::TabProcesses => self.set_tab(Tab::Processes),
            Action::TabDisk => self.set_tab(Tab::Disk),
            Action::TabNetwork => self.set_tab(Tab::Network),
            Action::TabGpu => self.set_tab(Tab::Gpu),
            Action::TabSystem => self.set_tab(Tab::System),
            Action::Up => self.move_sel(-1),
            Action::Down => self.move_sel(1),
            Action::PageUp => self.move_sel(-self.page()),
            Action::PageDown => self.move_sel(self.page()),
            Action::Top => self.move_sel(-1_000_000),
            Action::Bottom => self.move_sel(1_000_000),
            Action::Graphs => {
                self.graphs = match self.graphs {
                    GraphMode::Full => GraphMode::Compact,
                    GraphMode::Compact => GraphMode::Off,
                    GraphMode::Off => GraphMode::Full,
                };
                let k = self.graphs.key();
                self.save("general", "graphs", toml_edit::value(k));
            }
            Action::Pause => {
                self.paused = !self.paused;
                self.note(if self.paused { "Paused: the display is frozen (z to resume)" } else { "Resumed" });
            }
            Action::Faster | Action::Slower => {
                let i = INTERVALS.iter().position(|&v| v >= self.interval - 1e-9).unwrap_or(2);
                let j = if a == Action::Faster { i.saturating_sub(1) } else { (i + 1).min(INTERVALS.len() - 1) };
                self.interval = INTERVALS[j];
                let _ = self.sampler.send(sys::Cmd::Interval(Duration::from_secs_f64(self.interval)));
                self.note(format!("Refreshing every {}s", self.interval));
                self.save("general", "interval", toml_edit::value(self.interval));
            }
            Action::Search => match &mut self.search {
                Some(s) => s.focus = true,
                None => self.search = Some(Finder::new("type to jump to a match · Enter keeps it · n/N next/prev")),
            },
            Action::Filter => match &mut self.filter {
                Some(s) => s.focus = true,
                None => self.filter = Some(Finder::new("type to hide everything that doesn't match")),
            },
            Action::NextMatch | Action::PrevMatch => {
                if self.search.is_none() {
                    return self.note("Press / to search first");
                }
                let cur = self.cur_index();
                let n = match t {
                    Some(t) => self.rows(t).len(),
                    None => self.net_rows().len(),
                }
                .max(1);
                if a == Action::NextMatch { self.search_from((cur + 1) % n, true) } else { self.search_from((cur + n - 1) % n, false) }
            }
            Action::Sort => {
                let Some(t) = t else { return };
                let shown = &self.tables[t].cols;
                let mut items: Vec<Col> = shown.clone();
                items.extend(Col::ALL.iter().filter(|c| !shown.contains(c)));
                let sel = items.iter().position(|c| *c == self.tables[t].sort).unwrap_or(0);
                self.popup = Some(Popup::Sort { sel, items });
            }
            Action::SortNext | Action::SortPrev => {
                let fwd = a == Action::SortNext;
                match t {
                    Some(t) => {
                        let cols = self.tables[t].cols.clone();
                        let i = cols.iter().position(|c| *c == self.tables[t].sort).unwrap_or(0) as isize;
                        let n = cols.len() as isize;
                        let c = cols[(i + if fwd { 1 } else { -1 }).rem_euclid(n) as usize];
                        self.tables[t].sort = Col::Pid; // force set_sort to pick the column's natural order
                        self.set_sort(t, c);
                        self.note(format!("Sorted by {}: {}", c.info().title, c.info().desc));
                    }
                    None if self.tab == Tab::Network => {
                        let i = NetSort::ALL.iter().position(|s| *s == self.net.sort).unwrap_or(0) as isize;
                        let n = NetSort::ALL.len() as isize;
                        self.net.sort = NetSort::ALL[(i + if fwd { 1 } else { -1 }).rem_euclid(n) as usize];
                        self.net.desc = false;
                        self.note(format!("Sorted by {}", self.net.sort.title()));
                    }
                    None => {}
                }
            }
            Action::Reverse => match t {
                Some(t) => {
                    let tb = &mut self.tables[t];
                    tb.desc = !tb.desc;
                    let (s, d) = (tb.section, tb.desc);
                    self.save(s, "descending", toml_edit::value(d));
                }
                None => self.net.desc = !self.net.desc,
            },
            Action::Tree => {
                let Some(t) = t else { return };
                let tb = &mut self.tables[t];
                tb.tree = !tb.tree;
                let (s, v) = (tb.section, tb.tree);
                self.note(if v { "Tree view: children under their parent (h/l collapse/expand)" } else { "List view" });
                self.save(s, "tree", toml_edit::value(v));
                self.fix_selection(t);
            }
            Action::Collapse | Action::Expand | Action::ToggleAll => {
                let Some(t) = t else { return };
                if !self.tables[t].tree {
                    return self.note("Collapsing works in tree view (t)");
                }
                let parents: HashSet<i32> = self.snap.procs.iter().map(|p| p.ppid).collect();
                match a {
                    Action::ToggleAll => {
                        if self.tables[t].collapsed.is_empty() {
                            // Collapse every top-level branch.
                            let rows = self.rows(t);
                            let top: Vec<i32> = rows.iter().filter(|r| r.prefix.is_empty()).map(|r| self.snap.procs[r.idx].pid).filter(|p| parents.contains(p)).collect();
                            self.tables[t].collapsed.extend(top);
                        } else {
                            self.tables[t].collapsed.clear();
                        }
                    }
                    _ => {
                        let Some(pid) = self.tables[t].sel else { return };
                        if a == Action::Collapse {
                            if parents.contains(&pid) && !self.tables[t].collapsed.contains(&pid) {
                                self.tables[t].collapsed.insert(pid);
                            } else if let Some(pp) = self.proc_by_pid(pid).map(|p| p.ppid) {
                                // Already collapsed (or a leaf): jump to the parent, like a file tree.
                                if self.rows(t).iter().any(|r| self.snap.procs[r.idx].pid == pp) {
                                    self.tables[t].sel = Some(pp);
                                }
                            }
                        } else {
                            self.tables[t].collapsed.remove(&pid);
                        }
                    }
                }
                self.fix_selection(t);
            }
            Action::Columns => {
                let Some(t) = t else { return };
                let shown = &self.tables[t].cols;
                let mut items: Vec<(Col, bool)> = shown.iter().filter(|c| **c != Col::Command).map(|&c| (c, true)).collect();
                items.extend(Col::ALL.iter().filter(|c| !shown.contains(c) && **c != Col::Command).map(|&c| (c, false)));
                items.push((Col::Command, true));
                self.popup = Some(Popup::Columns { sel: 0, items });
            }
            Action::UserFilter => {
                let mut users: Vec<(u32, String)> = self.snap.procs.iter().filter(|p| p.kind != Kind::Kernel).map(|p| (p.uid, p.user.to_string())).collect();
                users.sort_by(|a, b| a.1.cmp(&b.1));
                users.dedup();
                let mut items = vec![(None, "Everyone".to_string())];
                items.extend(users.into_iter().map(|(u, n)| (Some(u), n)));
                let sel = self.user_filter.as_ref().and_then(|(u, _)| items.iter().position(|i| i.0 == Some(*u))).unwrap_or(0);
                self.popup = Some(Popup::User { sel, items });
            }
            Action::ActiveOnly => {
                let Some(t) = t else { return };
                let on = !self.tables[t].active_only;
                self.tables[t].active_only = on;
                let what = match t {
                    1 => "doing disk I/O",
                    2 => "using the GPU",
                    _ => "using CPU",
                };
                self.note(if on { format!("Only processes {what}") } else { "Showing all processes".into() });
                self.fix_selection(t);
            }
            Action::KernelThreads => self.toggle_display("hide_kernel_threads"),
            Action::Threads => self.toggle_display("hide_threads"),
            Action::FullPath => self.toggle_display("full_path"),
            Action::Details => {
                if self.tab == Tab::Network {
                    return self.goto_socket_owner();
                }
                let Some(p) = self.selected().cloned() else { return };
                self.popup = Some(Popup::Details(Box::new(DetailsView { pid: p.pid, tab: 0, scroll: 0, max: 0, data: if self.demo { Details::default() } else { read_details(p.pid) }, proc: Some(p) })));
            }
            Action::Menu => self.open_menu(None),
            Action::Tag => {
                if let Some(pid) = t.and_then(|t| self.tables[t].sel) {
                    if !self.tagged.remove(&pid) {
                        self.tagged.insert(pid);
                    }
                    self.move_sel(1);
                }
            }
            Action::TagChildren => {
                let Some(pid) = t.and_then(|t| self.tables[t].sel) else { return };
                let mut stack = vec![pid];
                while let Some(p) = stack.pop() {
                    self.tagged.insert(p);
                    stack.extend(self.snap.procs.iter().filter(|c| c.ppid == p && c.pid != p).map(|c| c.pid));
                }
                self.note(format!("{} tagged", self.tagged.len()));
            }
            Action::UntagAll => self.tagged.clear(),
            Action::Signal => {
                let pids = self.targets();
                if !pids.is_empty() {
                    self.open_signal(pids);
                }
            }
            Action::Kill => {
                let pids = self.targets();
                if !pids.is_empty() {
                    self.confirm_signal(pids, libc::SIGKILL);
                }
            }
            Action::NiceUp | Action::NiceDown => {
                let d = if a == Action::NiceUp { 1 } else { -1 };
                let pids = self.targets();
                let mut errs = Vec::new();
                let mut last = 0;
                for &pid in &pids {
                    let Some(n) = self.proc_by_pid(pid).map(|p| p.nice + d) else { continue };
                    last = n.clamp(-20, 19);
                    if self.demo {
                        continue;
                    }
                    if let Err(e) = control::set_nice(pid, last) {
                        errs.push(e);
                    }
                }
                let who = self.describe(&pids);
                match errs.first() {
                    Some(e) if d < 0 && e.starts_with("permission") => self.toasts.push(Level::Error, format!("Can't raise priority of {who}: only root can lower nice values")),
                    Some(e) => self.toasts.push(Level::Error, format!("Nice {who}: {e}")),
                    None if !pids.is_empty() => self.note(format!("{who}: nice {last}")),
                    None => {}
                }
                let _ = self.sampler.send(sys::Cmd::Refresh);
            }
            Action::IoPriority => {
                let pids = self.targets();
                if !pids.is_empty() {
                    self.popup = Some(Popup::IoPrio { sel: 2, pids });
                }
            }
            Action::Yank => {
                if let Some(p) = self.selected() {
                    let text = if p.args.is_empty() { p.argv0.clone() } else { format!("{} {}", p.argv0, p.args) };
                    let text = if text.is_empty() { p.comm.clone() } else { text };
                    osc52_copy(&text);
                    self.note("Command line copied");
                }
            }
        }
    }

    fn goto_socket_owner(&mut self) {
        let rows = self.net_rows();
        let Some(s) = rows.get(self.net.sel).and_then(|&i| self.snap.sockets.as_ref()?.get(i)) else { return };
        let Some(pid) = s.pid else {
            return self.note(if self.snap.fds_partial { "Owner unknown: it belongs to another user (run as root to see it)" } else { "No process owns this socket any more" });
        };
        self.filter = None;
        self.user_filter = None;
        self.set_tab(Tab::Processes);
        self.tables[0].active_only = false;
        self.tables[0].sel = Some(pid);
        self.fix_selection(0);
    }

    fn open_signal(&mut self, pids: Vec<i32>) {
        let sel = SIGNALS.iter().position(|s| s.num == self.last_signal).unwrap_or(0);
        let masks = match pids[..] {
            [pid] if !self.demo => Masks::read(pid),
            _ => None,
        };
        self.popup = Some(Popup::Signal { sel, pids, typed: String::new(), masks });
    }

    fn confirm_signal(&mut self, pids: Vec<i32>, sig: i32) {
        self.last_signal = sig;
        if !self.cfg.general.confirm_signals {
            return self.send_signal(pids, sig);
        }
        let name = control::signal_name(sig);
        let who = self.describe(&pids);
        let meaning = control::signal(sig).map(|s| s.what).unwrap_or("");
        self.popup = Some(Popup::Confirm {
            title: format!("Send {name}?"),
            msg: format!("Send {name} to {who}? {meaning}."),
            yes: format!("Send {name}"),
            yes_sel: true,
            pids,
            sig,
        });
    }

    fn send_signal(&mut self, pids: Vec<i32>, sig: i32) {
        let name = control::signal_name(sig);
        let who = self.describe(&pids);
        let mut errs = Vec::new();
        if !self.demo {
            let real = if sig == ESCALATE { libc::SIGTERM } else { sig };
            for &pid in &pids {
                match control::send_signal(pid, real) {
                    Err(e) => errs.push(format!("{pid}: {e}")),
                    Ok(()) if sig == ESCALATE => {
                        if let Some(p) = self.proc_by_pid(pid) {
                            self.escalations.push((pid, p.start, Instant::now() + Duration::from_secs(ESCALATE_SECS)));
                        }
                    }
                    Ok(()) => {}
                }
            }
        }
        if errs.is_empty() {
            self.toasts.push(Level::Ok, format!("Sent {name} to {who}"));
            self.tagged.clear();
        } else {
            self.toasts.push(Level::Error, format!("{name} failed for {}", errs.join(", ")));
        }
        let _ = self.sampler.send(sys::Cmd::Refresh);
    }

    fn set_ioprio(&mut self, pids: Vec<i32>, choice: usize) {
        let (label, class, level) = IO_CHOICES[choice.min(IO_CHOICES.len() - 1)];
        let who = self.describe(&pids);
        let errs: Vec<String> = if self.demo { Vec::new() } else { pids.iter().filter_map(|&p| control::set_ioprio(p, class, level).err()).collect() };
        match errs.first() {
            Some(e) => self.toasts.push(Level::Error, format!("I/O priority for {who}: {e}")),
            None => self.toasts.push(Level::Ok, format!("{who}: I/O priority {}", label.split(':').next().unwrap_or(label).to_lowercase())),
        }
        let _ = self.sampler.send(sys::Cmd::Refresh);
    }
}

pub fn sock_text(s: &Socket) -> String {
    format!("{} {} {:?} {} {} {}", s.process, s.pid.unwrap_or(0), s.proto, s.local, s.remote.map(|r| r.to_string()).unwrap_or_default(), s.state)
}

fn osc52_copy(text: &str) {
    use std::io::Write;
    let _ = write!(std::io::stdout(), "\x1b]52;c;{}\x07", base64(text.as_bytes()));
    let _ = std::io::stdout().flush();
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let b = [c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn app() -> App {
        let cfg: Config = toml::from_str(crate::config::DEFAULT_TOML).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut a = App::new(cfg, PathBuf::from("/nonexistent/nattop.toml"), tx, true, Vec::new());
        a.toasts.dismiss_all();
        a.on_snapshot(Box::new(sys::demo::snapshot(5)));
        a
    }

    #[test]
    fn sorted_by_cpu_and_hides_kernel_threads() {
        let a = app();
        let rows = a.rows(0);
        let procs = &a.snap.procs;
        assert!(rows.iter().all(|r| procs[r.idx].kind != Kind::Kernel));
        let cpus: Vec<f32> = rows.iter().map(|r| procs[r.idx].cpu_pct).collect();
        assert!(cpus.windows(2).all(|w| w[0] >= w[1]));
    }

    #[test]
    fn tree_nests_children() {
        let mut a = app();
        a.tables[0].tree = true;
        let rows = a.rows(0);
        let first = &a.snap.procs[rows[0].idx];
        assert_eq!(first.pid, 1);
        assert!(rows.iter().any(|r| r.prefix.contains("└─")));
        a.tables[0].collapsed.insert(1);
        assert_eq!(a.rows(0).len(), 1);
    }

    #[test]
    fn filter_and_search() {
        let mut a = app();
        a.run(Action::Filter);
        for c in "fire".chars() {
            a.on_key(KeyEvent::from(KeyCode::Char(c)));
        }
        assert!(a.rows(0).iter().all(|r| a.snap.procs[r.idx].haystack().contains("fire")));
        a.on_key(KeyEvent::from(KeyCode::Esc));
        assert!(a.filter.is_none());
        a.run(Action::Search);
        for c in "pipewire".chars() {
            a.on_key(KeyEvent::from(KeyCode::Char(c)));
        }
        assert_eq!(a.selected().map(|p| p.pid), Some(1150));
    }

    #[test]
    fn selection_follows_pid() {
        let mut a = app();
        a.tables[0].sel = Some(1150);
        a.on_snapshot(Box::new(sys::demo::snapshot(9)));
        assert_eq!(a.selected().map(|p| p.pid), Some(1150));
    }

    #[test]
    fn base64_matches_reference() {
        assert_eq!(base64(b"hello"), "aGVsbG8=");
    }
}
