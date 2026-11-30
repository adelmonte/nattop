# nattop

A process and system monitor for the terminal, written in Rust with [ratatui](https://ratatui.rs). It keeps what makes htop good (a long, fast, sortable process table) and adds what htop is missing.

- Graphs pinned above every tab for CPU (per core), memory, network, disk and GPU
- Columns you can read: `State` says *sleeping* or *disk wait*, not `S` or `D`. Click any header to see what it means
- Tabs for **Processes**, **Disk** (devices, filesystems, per-process I/O), **Network** (interfaces and every connection with its owning process), **GPU** (engines and per-process use) and **System** (pressure stalls, memory breakdown, battery, temperatures)
- GPU usage on Intel `xe`, `i915` and AMD `amdgpu` (htop's GPU meter reads 0% on `xe`)
- Tree view, search, filter, user filter, tagging, signals, nice, I/O priority, a details view with environment, open files and memory map
- No F-keys: single letters, a command palette (`:`), and the mouse throughout
- Uses your terminal's 16 colours, so it matches your theme

## Install

### Arch Linux

A PKGBUILD is in [`packaging/`](packaging/PKGBUILD):

```sh
cd packaging
makepkg -si
```

### From source

```sh
cargo build --release
install -Dm755 target/release/nattop ~/.local/bin/nattop
```

## Usage

```
nattop [--demo] [-d|--delay SECONDS] [-c|--config PATH] [--print-default-config]
```

| Option | |
|---|---|
| `--demo` | Fake data; nothing is read from or sent to real processes |
| `-d`, `--delay SECONDS` | Refresh interval (default 1) |
| `-c`, `--config PATH` | Use a config file other than `~/.config/nattop/config.toml` |
| `--print-default-config` | Print the default config and exit |

### Keys

| Key | Action |
|---|---|
| `1`–`5`, `Tab` | Processes / Disk / Network / GPU / System |
| `j` / `k`, `↓` / `↑` | Move |
| `/` | Search: jump to a match (`n` / `N` next / previous) |
| `\` | Filter: hide everything that doesn't match |
| `s`, `<` / `>`, `r` | Sort by…, previous / next column, reverse |
| `t` | Tree view (`h` / `l` collapse / expand, `*` all) |
| `Enter` | Details (on Network: go to the owning process) |
| `x`, `X` | Signal menu (all 31, type a number like `9`; shows which ones the process handles or ignores, and offers TERM then KILL after 5 s), force quit |
| `-` / `+` | Nice −1 / +1 |
| `I` | I/O priority |
| `Space`, `c`, `U` | Tag, tag with children, untag all |
| `u`, `a` | One user's processes, only active ones |
| `C` | Choose columns |
| `K`, `T`, `p` | Kernel threads, threads, program paths |
| `v` | Graphs: full / compact / off |
| `z`, `[` / `]` | Pause, refresh slower / faster |
| `:` | Command palette |
| `?` | All keys, every column and process state explained |

Mouse: click to select, double-click for details, right-click for actions, click a header to sort, click a graph to open its tab.

### Coming from htop

| htop | nattop |
|---|---|
| `F3` search | `/` |
| `F4` filter | `\` |
| `F5` tree | `t` |
| `F6` sort | `s` (or click a header) |
| `F7` / `F8` nice | `-` / `+` |
| `F9` kill | `x` |
| `F2` setup | `C` for columns; everything else is in the config file |
| `S`, `NI`, `PRI`, `RES`, `TIME+` | State, Nice, Priority, Memory, CPU time |
| `NCPU%` | `CPU%` with `normalize_cpu = true` (the default) |

The selection always stays on the same process while the list re-sorts, so htop's follow mode (`F`) isn't needed.

## Configuration

`~/.config/nattop/config.toml` is created on first run with every option listed and commented. Sort order, columns and toggles changed in the app are saved back to it. Keys can be rebound under `[keys]`; `?` shows every action's name.

Some data needs privileges: other users' open files, sockets and I/O counters can only be read as root, and the `I/O wait` column needs `sysctl kernel.task_delayacct=1`.

## License

GPL-3.0-or-later
