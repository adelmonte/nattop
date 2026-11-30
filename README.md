# nattop

A process and system monitor for the terminal, written in Rust with [ratatui](https://ratatui.rs). It keeps what makes htop good, a long, fast, sortable process table, and adds what htop is missing: a network view, a GPU meter that works on Intel `xe`, columns you can read, and no F-keys.

![nattop's Processes tab: graphs for CPU, memory, network, disk and GPU above the process table](demo.png)

## Highlights

- **Graphs pinned above every tab**: CPU, memory, network, disk and GPU history as braille line graphs. Click one to open its tab; `v` shrinks them to one line or hides them.
- **Columns you can read.** `State` says *sleeping*, *disk wait* or *zombie*, not `S`, `D` or `Z`. `Memory` instead of `RES`, `CPU time` instead of `TIME+`. Hover or click any header to see what it means.
- **Five tabs**
  - **Processes**: htop's main screen, with tree view, search, filter, tagging and the rest.
  - **Disk**: throughput per device, how full each filesystem is, and I/O per process.
  - **Network**: every interface (rates, totals, addresses, Wi-Fi signal) and every connection with the process that owns it.
  - **GPU**: busy % per engine, clock speed, and GPU use and memory per process. Works on Intel `xe` and `i915` and AMD `amdgpu`. htop's GPU meter reads 0% on `xe`.
  - **System**: pressure stall information (is the machine actually starved?), a memory breakdown, battery health and power draw, temperatures and fans, and per-core frequency.
- **A signal menu that tells you what will happen.** All 31 signals in order with a plain-English meaning. For the selected process it shows which signals the program handles, ignores, or what happens by default, so you know beforehand whether `HUP` reloads it or kills it. *TERM → KILL* asks the process to quit and forces it if it's still there 5 seconds later. Type `9` to go straight to KILL.
- **Details** (`Enter`): full command line, parent chain, cgroup, environment, open files, memory map, limits and I/O.
- **No F-keys.** Single letters, a command palette (`:`), and the mouse throughout. Every key can be rebound.
- **Your colours.** It uses your terminal's 16-colour palette, so it matches your theme. `NO_COLOR` is respected.
- **Light.** It reads `/proc` and `/sys` directly and only does the expensive scans (sockets, GPU file descriptors) while something on screen needs them.

![nattop's Network tab: interfaces with rates and Wi-Fi signal, and connections with their owning processes](network.png)

## Install

### Arch-based distributions

A PKGBUILD is in [`packaging/`](packaging/PKGBUILD):

```sh
git clone https://github.com/adelmonte/nattop
cd nattop/packaging
makepkg -si
```

### From source

Requires a recent stable Rust (edition 2024).

```sh
cargo build --release
install -Dm755 target/release/nattop ~/.local/bin/nattop
```

Linux only.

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
| `x`, `X` | Signal menu, force quit |
| `-` / `+` | Nice −1 / +1 |
| `I` | I/O priority |
| `Space`, `c`, `U` | Tag, tag with children, untag all |
| `u`, `a` | One user's processes, only active ones |
| `C` | Choose columns |
| `K`, `T`, `p` | Kernel threads, threads, program paths |
| `v` | Graphs: full / compact / off |
| `z`, `[` / `]` | Pause, refresh slower / faster |
| `y` | Copy the command line |
| `:` | Command palette |
| `?` | All keys, every column and every process state explained |

Mouse: click to select, double-click for details, right-click for actions, click a header to sort, click a graph to open its tab, wheel to scroll.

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

The selection stays on the same process while the list re-sorts, so htop's follow mode (`F`) isn't needed.

## Configuration

`~/.config/nattop/config.toml` is created on first run with every option listed and commented. Sort order, columns and toggles you change in the app are saved back to it. Keys can be rebound under `[keys]`; `?` shows every action's name.

Some data needs privileges. Other users' open files, sockets and I/O counters can only be read as root, and the `I/O wait` column needs `sysctl kernel.task_delayacct=1`.

## License

GPL-3.0-or-later
