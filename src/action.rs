//! Every user-triggerable action. Names are the keys used in `[keys]` in
//! config.toml; descriptions feed the help popup, footer and command palette.

use crate::define_actions;

define_actions! {
    pub enum Action {
        // general
        Quit => "quit", "Quit", ["q", "ctrl-c"],
        Help => "help", "Keys, columns & help", ["?", "f1"],
        Palette => "palette", "Command palette", [":", "ctrl-p"],
        NextTab => "next_tab", "Next tab", ["tab", "L"],
        PrevTab => "prev_tab", "Previous tab", ["shift-tab", "H"],
        TabProcesses => "tab_processes", "Go to Processes", ["1"],
        TabDisk => "tab_disk", "Go to Disk", ["2"],
        TabNetwork => "tab_network", "Go to Network", ["3"],
        TabGpu => "tab_gpu", "Go to GPU", ["4"],
        TabSystem => "tab_system", "Go to System", ["5"],
        Up => "up", "Move up", ["k", "up"],
        Down => "down", "Move down", ["j", "down"],
        Top => "top", "Jump to top", ["g", "home"],
        Bottom => "bottom", "Jump to bottom", ["G", "end"],
        PageUp => "page_up", "Page up", ["pgup", "ctrl-u"],
        PageDown => "page_down", "Page down", ["pgdn", "ctrl-d"],
        Graphs => "graphs", "Graphs: full / compact / off", ["v"],
        Pause => "pause", "Pause / resume updates", ["z"],
        Faster => "faster", "Refresh faster", ["]"],
        Slower => "slower", "Refresh slower", ["["],
        // finding
        Search => "search", "Search (jump to match)", ["/"],
        Filter => "filter", "Filter (hide non-matching)", ["\\"],
        NextMatch => "next_match", "Next search match", ["n"],
        PrevMatch => "prev_match", "Previous search match", ["N"],
        // view
        Sort => "sort", "Sort by…", ["s"],
        SortNext => "sort_next", "Sort by next column", [">"],
        SortPrev => "sort_prev", "Sort by previous column", ["<"],
        Reverse => "reverse", "Reverse sort order", ["r"],
        Tree => "tree", "Tree view on/off", ["t"],
        Collapse => "collapse", "Collapse branch (tree)", ["h", "left"],
        Expand => "expand", "Expand branch (tree)", ["l", "right"],
        ToggleAll => "toggle_all", "Collapse / expand all (tree)", ["*"],
        Columns => "columns", "Choose columns…", ["C"],
        UserFilter => "user_filter", "Show one user's processes…", ["u"],
        ActiveOnly => "active_only", "Only active processes on/off", ["a"],
        KernelThreads => "kernel_threads", "Show kernel threads on/off", ["K"],
        Threads => "threads", "Show threads on/off", ["T"],
        FullPath => "full_path", "Show program paths on/off", ["p"],
        // process
        Details => "details", "Details", ["enter", "i"],
        Menu => "menu", "Actions for selection", ["m", "."],
        Tag => "tag", "Tag / untag", ["space"],
        TagChildren => "tag_children", "Tag with children", ["c"],
        UntagAll => "untag_all", "Untag all", ["U"],
        Signal => "signal", "Send signal…", ["x", "delete"],
        Kill => "kill", "Force quit (KILL)", ["X"],
        NiceUp => "nice_up", "Nice +1 (lower priority)", ["+", "="],
        NiceDown => "nice_down", "Nice −1 (higher priority)", ["-"],
        IoPriority => "io_priority", "Set I/O priority…", ["I"],
        Yank => "yank", "Copy command line", ["y"],
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ctx {
    Procs,
    Net,
    System,
}

impl Action {
    pub fn available(self, ctx: Ctx) -> bool {
        use Action::*;
        match self {
            Search | Filter | NextMatch | PrevMatch | SortNext | SortPrev | Reverse | Details => ctx != Ctx::System,
            Sort | Tree | Collapse | Expand | ToggleAll | Columns | UserFilter | ActiveOnly | KernelThreads | Threads | FullPath | Menu | Tag | TagChildren | UntagAll | Signal | Kill | NiceUp | NiceDown | IoPriority | Yank => ctx == Ctx::Procs,
            _ => true,
        }
    }

    /// Shown in the footer for each context, in this order.
    pub fn footer(ctx: Ctx) -> &'static [Action] {
        use Action::*;
        match ctx {
            Ctx::Procs => &[Search, Filter, Sort, Tree, Signal, NiceDown, NiceUp, Details, Menu, Columns, Help],
            Ctx::Net => &[Search, Filter, SortNext, Reverse, Details, Help],
            Ctx::System => &[Graphs, Pause, Help],
        }
    }

    pub fn section(self) -> &'static str {
        use Action::*;
        match self {
            Search | Filter | NextMatch | PrevMatch => "Finding",
            Sort | SortNext | SortPrev | Reverse | Tree | Collapse | Expand | ToggleAll | Columns | UserFilter | ActiveOnly | KernelThreads | Threads | FullPath => "View",
            Details | Menu | Tag | TagChildren | UntagAll | Signal | Kill | NiceUp | NiceDown | IoPriority | Yank => "Process",
            _ => "General",
        }
    }
}
