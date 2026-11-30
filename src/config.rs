//! nattop configuration (`~/.config/nattop/config.toml`).

use std::collections::HashMap;

use serde::Deserialize;

use crate::ui::theme::ThemeConfig;

pub const APP: &str = "nattop";

/// Written to disk on first run; every option with its default and a comment.
pub const DEFAULT_TOML: &str = r##"# nattop configuration
# Every option is listed here with its default value.
# Delete a line to go back to the default. Settings changed inside nattop
# (sort order, columns, toggles) are saved back to this file.

[general]
# Mouse: click to select, double-click for details, right-click for a menu,
# click a column header to sort by it, wheel to scroll
mouse = true
# Seconds between refreshes (change live with [ and ])
interval = 1.0
# Graphs pinned above the table: "full", "compact" (one line) or "off"  (toggle with v)
graphs = "full"
# Seconds to highlight new (green) and exited (red) processes; 0 turns it off
highlight_changes = 5
# Ask before sending a signal
confirm_signals = true

[display]
# CPU% where 100 means the whole machine (htop's NCPU%). false: 100 per core
normalize_cpu = true
hide_kernel_threads = true
hide_threads = true
# Show /usr/bin/ in front of program names
full_path = false
# Highlight program names of your own processes; others' stay plain
highlight_mine = true

# Each table: columns in order, sort column, and whether biggest comes first.
# Column names: pid ppid user state nice priority threads cpu mem memory
# virtual shared cpu_time started core read write io read_total write_total
# io_wait io_priority gpu gpu_mem command.  Press C in the app to pick them.
[processes]
columns = ["cpu_time", "pid", "state", "nice", "priority", "memory", "user", "cpu", "mem", "command"]
sort = "cpu"
descending = true
tree = false

[disk]
columns = ["pid", "user", "io_priority", "read", "write", "io", "io_wait", "command"]
sort = "io"
descending = true

[gpu]
columns = ["pid", "user", "gpu", "gpu_mem", "cpu", "memory", "command"]
sort = "gpu"
descending = true

[theme]
# Defaults use your terminal's own 16 colours, so nattop matches your palette.
# preset = "dark"        # "dark" or "mono". The NO_COLOR env var also forces mono.
# accent = "green"       # names ("blue"), 0-255 indexes, or "#rrggbb"
# fg = "reset"
# dim = "gray"
# border = "darkgray"
# selection = "cyan"     # selected row background
# ok = "green"
# warn = "yellow"
# error = "red"
# info = "blue"

[keys]
# Rebind any action: action_name = ["key", "another-key"]. [] unbinds.
# Key syntax: "j", "J", "ctrl-p", "alt-x", "shift-tab", "enter", "space",
# "esc", "up", "pgdn", "home", "delete", "f1".
# Press ? in the app to see every action name and its current keys.
# signal = ["x", "delete"]
"##;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub general: General,
    pub display: Display,
    pub processes: Table,
    pub disk: Table,
    pub gpu: Table,
    pub theme: ThemeConfig,
    pub keys: HashMap<String, Vec<String>>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum GraphMode {
    Full,
    Compact,
    Off,
}

impl GraphMode {
    pub fn key(self) -> &'static str {
        match self {
            GraphMode::Full => "full",
            GraphMode::Compact => "compact",
            GraphMode::Off => "off",
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct General {
    #[serde(default = "d_true")]
    pub mouse: bool,
    #[serde(default = "d_interval")]
    pub interval: f64,
    #[serde(default = "d_graphs")]
    pub graphs: GraphMode,
    #[serde(default = "d_highlight")]
    pub highlight_changes: u64,
    #[serde(default = "d_true")]
    pub confirm_signals: bool,
}

impl Default for General {
    fn default() -> Self {
        toml::from_str("").expect("general defaults")
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Display {
    #[serde(default = "d_true")]
    pub normalize_cpu: bool,
    #[serde(default = "d_true")]
    pub hide_kernel_threads: bool,
    #[serde(default = "d_true")]
    pub hide_threads: bool,
    #[serde(default)]
    pub full_path: bool,
    #[serde(default = "d_true")]
    pub highlight_mine: bool,
}

impl Default for Display {
    fn default() -> Self {
        toml::from_str("").expect("display defaults")
    }
}

/// Columns/sort for one process table. Missing fields fall back per table.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Table {
    pub columns: Option<Vec<String>>,
    pub sort: Option<String>,
    pub descending: Option<bool>,
    pub tree: Option<bool>,
}

fn d_true() -> bool {
    true
}
fn d_interval() -> f64 {
    1.0
}
fn d_graphs() -> GraphMode {
    GraphMode::Full
}
fn d_highlight() -> u64 {
    5
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_parses_and_matches_struct_defaults() {
        let c: Config = toml::from_str(DEFAULT_TOML).unwrap();
        assert_eq!(c.general.graphs, GraphMode::Full);
        assert_eq!(c.general.interval, General::default().interval);
        assert_eq!(c.display.normalize_cpu, Display::default().normalize_cpu);
        assert_eq!(c.processes.sort.as_deref(), Some("cpu"));
        for t in [&c.processes, &c.disk, &c.gpu] {
            let mut w = Vec::new();
            crate::columns::parse_list(t.columns.as_ref().unwrap(), &mut w, "t");
            assert!(w.is_empty(), "{w:?}");
        }
    }

    #[test]
    fn partial_file_fills_defaults() {
        let c: Config = toml::from_str("[general]\nmouse = false\n").unwrap();
        assert!(!c.general.mouse);
        assert!(c.display.hide_threads);
        assert!(c.processes.columns.is_none());
    }

    #[test]
    fn unknown_key_is_an_error() {
        assert!(toml::from_str::<Config>("[general]\nbogus = 1\n").is_err());
    }
}
