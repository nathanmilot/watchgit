# watchgit

[![CI](https://github.com/nathanmilot/watchgit/actions/workflows/ci.yml/badge.svg)](https://github.com/nathanmilot/watchgit/actions/workflows/ci.yml)
![Dependencies](https://img.shields.io/badge/dependencies-0-13A10E)
![Rust](https://img.shields.io/badge/rust-1.80%2B-orange)
![License: MIT](https://img.shields.io/badge/license-MIT-blue)

Zero-dependency interactive Git TUI with live filesystem watching, custom topological DAG lane layout, and multi-level stack folding.

> **Note:** This repository is published as an open-source sample project and provided as-is under the MIT license. Community contributions, issues, and pull requests are not accepted—feel free to fork and adapt it for your own use.

<p align="center">
  <img src="assets/demo.gif" alt="watchgit interactive demo" width="880" />
</p>

## Screenshots

<table>
  <tr>
    <td align="center" width="50%">
      <img src="assets/screenshot-overview.png" alt="watchgit overview: status, diff stats, and topological DAG" /><br />
      <sub><strong>Overview</strong> — working copy status, diff stat meters, and colored DAG lanes</sub>
    </td>
    <td align="center" width="50%">
      <img src="assets/screenshot-folding.png" alt="watchgit stack folding and commit details drawer" /><br />
      <sub><strong>Stack Folding &amp; Details</strong> — folded commit runs and inline commit drawer</sub>
    </td>
  </tr>
</table>

## Features

- **Zero external crate dependencies**: Pure Rust `std` + POSIX FFI (`termios`, `poll`, `pipe`, `ioctl`). Fast builds, tiny binary.
- **Custom DAG lane layout**: Draws forks, joins, merges, and lane crossings directly from `%P` parent hashes in topological order—no misaligned ASCII graph translation.
- **3-level stack & deep-branch folding**:
  - `Left` folds a commit and the linear ref-less commits below it into a compact pill; `Left` again deep-folds an entire side-branch span without leaving dangling lanes.
  - `Right` reverses one level at a time or peels commits off a stack.
- **Filled ref pills & PR/CI badges**: Ordered `main`/`master` > current branch > local > tag > remote, with clickable `+N` / `‹` overflow expansion and async GitHub PR/CI status via `gh`.
- **Flicker-free synchronized rendering**: Uses `?2026h` / `?2026l` synchronized output with row-level diffing, SGR mouse support, and `DECSET 1004` focus-aware refresh.
- **10 built-in themes**: `emerald` (default), `dark`, `light`, `terminal-green`, `terminal-cyan`, `dracula`, `nord`, `catppuccin`, `gruvbox`, `solarized-dark`.
- **Safe checkout guard**: Blocks checkout when tracked files are staged/modified or a rebase/merge/cherry-pick is in progress.

## Requirements

- **OS**: Linux or macOS (POSIX terminal)
- **Toolchain**: Rust 1.80+
- **Runtime**: `git` in `PATH`
- **Optional**: `gh` CLI for GitHub PR/CI badges; `wl-copy` / `xclip` / `xsel` / `pbcopy` for system clipboard integration alongside OSC 52 and `tmux`

## Installation

```bash
git clone https://github.com/nathanmilot/watchgit.git
cd watchgit
cargo install --path .
```

Or build a release binary directly:

```bash
cargo build --release
./target/release/watchgit --help
```

## Usage

```bash
watchgit [OPTIONS] [DIR]
```

Common options:

| Flag | Description |
| :--- | :--- |
| `--config <PATH>` | Path to TOML config file |
| `--theme <NAME>` | Override color theme |
| `--collapse-status` / `--expand-status` | Start with Status section collapsed/expanded |
| `--collapse-diff` / `--expand-diff` | Start with Diff section collapsed/expanded |
| `--collapse-log` / `--expand-log` | Start with Log section collapsed/expanded |
| `--collapse-stacks` / `--expand-stacks` | Fold/unfold linear commit stacks at startup |
| `--collapse-all` / `--expand-all` | Collapse/expand all commits to 1-line pills |
| `--full-paths` / `--short-paths` | Show full paths or disambiguated short paths |
| `-n, --limit <N>` | Maximum commits shown in log (`5..=500`) |
| `--expand <TARGET>` | Pre-expand file or commit hash (e.g. `HEAD`) |
| `--no-gh` / `--gh` | Disable or force GitHub PR/CI badges |
| `--once` | Render once to stdout and exit |
| `--cols <N>` / `--rows <N>` | Fixed terminal dimensions override |

## Keybindings

### Navigation & Folding
- `j` / `k` / `↑` / `↓`: Move selection
- `g` / `G` / `C-d` / `C-u`: Top / bottom / half-page
- `Tab` / `Space` / `d`: Toggle commit drawer or inline file diff
- `←` / `→`: Collapse/fold stack or deep-fold / expand/unfold
- `z` / `Z` / `c`: Fold selected run / toggle stack folding / collapse all drawers
- `1` / `2` / `3`: Toggle Status / Diff / Log sections
- `v` / `+` / `-`: Cycle log view / adjust commit limit
- `t` / `T`: Next / previous color theme

### Actions & Chords
- `Enter` / `m` / `M`: Run active Enter action (`copy`, `diff`, `stage`, `checkout`, `edit`, `menu`) / cycle mode
- `s` / `u` / `S` / `U`: Stage / unstage file / stage all / unstage all
- `y` / `Y`: Copy branch, short hash, or path / copy full hash
- `o` / `C-x o`: Open file in `$VISUAL`/`$EDITOR` / open in tmux popup
- `w`: Open active branch GitHub PR in browser
- `a` / `C-x ?`: Action Palette
- `,` / `B` / `O` / `l` / `?`: Settings / Branches / Reflog / Logs / Help
- `/`, `n` / `N`, `F`: Search, next/prev match, filter rows
- `C-x c` / `C-x a` / `C-x b` / `C-x e` / `C-x r` / `C-x k`: Commit, Amend, New Branch, Checkout, Rebase, Discard
- `C-x p` / `C-x f` / `C-x l` / `C-x S` / `C-x P` / `C-x z`: Push, Fetch, Pull `--rebase`, Stash, Pop, Soft-undo `HEAD~1`

## Configuration

Settings are persisted automatically to `$XDG_CONFIG_HOME/watchgit/config.toml` (or `~/.config/watchgit/config.toml`). See [`default_config.toml`](default_config.toml) for all keys and defaults.

Environment variables:
- `WATCHGIT_CONFIG`: Override config file path
- `WATCHGIT_LOG`: Override rotating log file path (default: `$XDG_STATE_HOME/watchgit/watchgit.log` or `~/.local/state/watchgit/watchgit.log`)
- `WATCHGIT_TMUX_OPENER`: Optional custom script invoked by `C-x o` inside `tmux` with `<rel_path> <repo_root>`
- `VISUAL` / `EDITOR`: External editor command (defaults to `vi`)

## Architecture

- `src/main.rs`: CLI parsing, repository validation, watcher loop, and `poll()` event loop
- `src/sys.rs`: Zero-dep POSIX FFI (`termios`, `WakePipe`, signals, panic terminal restore, clipboard)
- `src/git.rs`: Git CLI queries, working-copy/log/reflog/branch parsing, and `gh` PR JSON parser
- `src/lanes.rs`: Topological DAG lane layout and deep-fold span computation
- `src/dag.rs`: Commit cards, `@` box, filled ref blocks, stat meters, and commit detail drawers
- `src/ansi.rs`: ANSI/OSC 8 width calculation, wrapping, search highlighting, and selection styling
- `src/tui/`: Document builder (`document.rs`), synchronized frame diff renderer (`render.rs`), input/mouse (`input.rs`), and action dispatch (`actions.rs`, `mod.rs`)
- `src/config.rs` / `src/theme.rs` / `src/logger.rs` / `src/watcher.rs`: Persistence, themes, rotating logs, and fs signature hashing

## Building & Testing

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## License

MIT — see [LICENSE](LICENSE).
