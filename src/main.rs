mod ansi;
mod config;
mod dag;
mod git;
mod lanes;
mod logger;
mod sys;
mod theme;
mod tui;
mod watcher;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::git::{fetch_repo_snapshot, RepoState};
use crate::logger::{get_log_path, init_logger, log_msg};
use crate::sys::{
    drain_fd, get_terminal_size, setup_signals, trigger_wake, PollFd, TerminalRawGuard, WakePipe,
    POLLIN, SIGINT_TRIGGERED, SIGWINCH_TRIGGERED,
};
use crate::theme::{Theme, ALL_THEMES};
use crate::tui::{now_unix_secs, BgEvent, TuiApp};
use crate::watcher::{compute_fs_sig, is_git_repo, resolve_git_dir, resolve_repo_root};

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct CliArgs {
    pub watch_dir: String,
    pub once: bool,
    pub config_path: Option<PathBuf>,
    pub theme: Option<String>,
    pub collapse_status: Option<bool>,
    pub collapse_diff: Option<bool>,
    pub collapse_log: Option<bool>,
    pub collapse_stacks: Option<bool>,
    pub collapse_all: Option<bool>,
    pub full_paths: Option<bool>,
    pub limit: Option<usize>,
    pub gh: Option<bool>,
    pub fixed_cols: Option<usize>,
    pub fixed_rows: Option<usize>,
    pub expand_targets: Vec<String>,
}

impl Default for CliArgs {
    fn default() -> Self {
        Self {
            watch_dir: String::from("."),
            once: false,
            config_path: None,
            theme: None,
            collapse_status: None,
            collapse_diff: None,
            collapse_log: None,
            collapse_stacks: None,
            collapse_all: None,
            full_paths: None,
            limit: None,
            gh: None,
            fixed_cols: None,
            fixed_rows: None,
            expand_targets: Vec::new(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CliOutcome {
    Run(CliArgs),
    Help,
    Version,
}

pub(crate) fn parse_cli_args<I, S>(args: I) -> Result<CliOutcome, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let args: Vec<String> = args.into_iter().map(|s| s.as_ref().to_string()).collect();
    let mut parsed = CliArgs::default();
    let mut i = 0;

    let next_val = |flag: &str, idx: &mut usize| -> Result<String, String> {
        if *idx + 1 >= args.len() {
            return Err(format!("missing value for '{}'", flag));
        }
        *idx += 1;
        Ok(args[*idx].clone())
    };
    let parse_usize = |flag: &str, val: &str| -> Result<usize, String> {
        val.parse::<usize>()
            .map_err(|_| format!("invalid integer '{}' for '{}'", val, flag))
    };

    while i < args.len() {
        let arg = &args[i];
        match arg.as_str() {
            "-h" | "--help" => return Ok(CliOutcome::Help),
            "-V" | "--version" => return Ok(CliOutcome::Version),
            "--once" => parsed.once = true,
            "--no-gh" => parsed.gh = Some(false),
            "--gh" => parsed.gh = Some(true),
            "--collapse-status" => parsed.collapse_status = Some(true),
            "--expand-status" => parsed.collapse_status = Some(false),
            "--collapse-diff" => parsed.collapse_diff = Some(true),
            "--expand-diff" => parsed.collapse_diff = Some(false),
            "--collapse-log" => parsed.collapse_log = Some(true),
            "--expand-log" => parsed.collapse_log = Some(false),
            "--collapse-stacks" | "--collapse-branches" => parsed.collapse_stacks = Some(true),
            "--expand-stacks" | "--expand-branches" => parsed.collapse_stacks = Some(false),
            "--collapse-all" => parsed.collapse_all = Some(true),
            "--expand-all" => parsed.collapse_all = Some(false),
            "--full-paths" => parsed.full_paths = Some(true),
            "--short-paths" => parsed.full_paths = Some(false),
            "--config" => {
                parsed.config_path = Some(PathBuf::from(next_val(arg, &mut i)?));
            }
            "--theme" => {
                parsed.theme = Some(next_val(arg, &mut i)?);
            }
            "--cols" => {
                let v = next_val(arg, &mut i)?;
                parsed.fixed_cols = Some(parse_usize(arg, &v)?);
            }
            "--rows" => {
                let v = next_val(arg, &mut i)?;
                parsed.fixed_rows = Some(parse_usize(arg, &v)?);
            }
            "-n" | "--limit" => {
                let v = next_val(arg, &mut i)?;
                parsed.limit = Some(parse_usize(arg, &v)?);
            }
            "--expand" => {
                parsed.expand_targets.push(next_val(arg, &mut i)?);
            }
            "--debounce" => {
                // Legacy CLI flag accepted for backwards compatibility
                let _ = next_val(arg, &mut i)?;
            }
            other => {
                if let Some(v) = other.strip_prefix("--config=") {
                    parsed.config_path = Some(PathBuf::from(v));
                } else if let Some(v) = other.strip_prefix("--theme=") {
                    parsed.theme = Some(v.to_string());
                } else if let Some(v) = other.strip_prefix("--limit=") {
                    parsed.limit = Some(parse_usize("--limit", v)?);
                } else if let Some(v) = other.strip_prefix("-n=") {
                    parsed.limit = Some(parse_usize("-n", v)?);
                } else if let Some(v) = other.strip_prefix("--cols=") {
                    parsed.fixed_cols = Some(parse_usize("--cols", v)?);
                } else if let Some(v) = other.strip_prefix("--rows=") {
                    parsed.fixed_rows = Some(parse_usize("--rows", v)?);
                } else if let Some(v) = other.strip_prefix("--expand=") {
                    parsed.expand_targets.push(v.to_string());
                } else if other.starts_with("--debounce=") {
                    // Legacy CLI flag accepted for backwards compatibility
                } else if other.starts_with('-') {
                    return Err(format!("unknown option '{}'", other));
                } else {
                    parsed.watch_dir = other.to_string();
                }
            }
        }
        i += 1;
    }

    Ok(CliOutcome::Run(parsed))
}

fn print_help() {
    let default_cfg = Config::default_path();
    println!(
        "watchgit {} — zero-dependency interactive git TUI\n\n\
         Usage: watchgit [OPTIONS] [DIR]\n\n\
         Options:\n  \
           --config <PATH>       Path to TOML config file (default: {})\n  \
           --theme <NAME>        Theme override ({})\n  \
           --collapse-status     Start with Status section collapsed\n  \
           --expand-status       Start with Status section expanded\n  \
           --collapse-diff       Start with Diff section collapsed\n  \
           --expand-diff         Start with Diff section expanded\n  \
           --collapse-log        Start with Log section collapsed\n  \
           --expand-log          Start with Log section expanded\n  \
           --collapse-stacks     Start with linear stacks folded\n  \
           --expand-stacks       Start with stacks unfolded\n  \
           --collapse-all        Start with all commits collapsed to 1-line pills\n  \
           --expand-all          Start with all commits expanded\n  \
           --full-paths          Show full repository-relative paths\n  \
           --short-paths         Show disambiguated short paths\n  \
           -n, --limit <N>       Maximum commits shown in log (5..=500)\n  \
           --expand <TARGET>     Pre-expand file or commit hash (e.g. HEAD)\n  \
           --no-gh               Disable async GitHub PR/CI badges\n  \
           --once                Render once to stdout and exit\n  \
           --cols <N>            Fixed column width override\n  \
           --rows <N>            Fixed row height override\n  \
           -V, --version         Print version\n  \
           -h, --help            Print this help message",
        env!("CARGO_PKG_VERSION"),
        default_cfg.display(),
        ALL_THEMES.join(", ")
    );
}

fn main() {
    let cli = match parse_cli_args(std::env::args().skip(1)) {
        Ok(CliOutcome::Help) => {
            print_help();
            return;
        }
        Ok(CliOutcome::Version) => {
            println!("watchgit {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Ok(CliOutcome::Run(args)) => args,
        Err(msg) => {
            eprintln!("watchgit: {}\nRun 'watchgit --help' for usage.", msg);
            std::process::exit(2);
        }
    };

    if !std::path::Path::new(&cli.watch_dir).exists() {
        eprintln!("watchgit: path '{}' does not exist", cli.watch_dir);
        std::process::exit(1);
    }
    if !is_git_repo(&cli.watch_dir) {
        eprintln!(
            "watchgit: '{}' is not inside a git repository",
            cli.watch_dir
        );
        std::process::exit(1);
    }

    init_logger();

    let config_path = cli.config_path.unwrap_or_else(Config::default_path);
    let saved_cfg = Config::load_from_path(&config_path);

    let repo_root = resolve_repo_root(&cli.watch_dir);
    let git_dir = resolve_git_dir(&repo_root);
    let limit = cli.limit.unwrap_or(saved_cfg.log_limit).clamp(5, 500);

    let mut repo = RepoState::new(&repo_root, git_dir.clone(), limit);
    repo.show_full_paths = cli.full_paths.unwrap_or(saved_cfg.show_full_paths);
    repo.collapse_stacks = cli.collapse_stacks.unwrap_or(saved_cfg.collapse_stacks);
    repo.collapse_all = cli.collapse_all.unwrap_or(saved_cfg.collapse_all);
    repo.view_idx = saved_cfg.view_index();
    repo.github_badges_enabled = cli
        .gh
        .unwrap_or_else(|| saved_cfg.resolve_github_badges(repo.is_github_repo));
    repo.refresh_sync();

    let mut app = TuiApp::new(
        repo,
        saved_cfg,
        Some(config_path),
        cli.fixed_cols,
        cli.fixed_rows,
        get_log_path(),
    );

    if let Some(ref t) = cli.theme {
        app.theme = Theme::from_name(t);
    }
    if let Some(c) = cli.collapse_status {
        app.section_collapsed.insert("status".into(), c);
    }
    if let Some(c) = cli.collapse_diff {
        app.section_collapsed.insert("diff".into(), c);
    }
    if let Some(c) = cli.collapse_log {
        app.section_collapsed.insert("log".into(), c);
    }
    let mut expand_targets = cli.expand_targets;
    if app.config.auto_expand_head && !expand_targets.iter().any(|t| t == "HEAD" || t == "@") {
        expand_targets.push("HEAD".to_string());
    }

    for target in &expand_targets {
        if let Some(hash) = app.repo.resolve_commit_hash(target) {
            let exp = crate::git::fetch_commit_expansion(&app.repo.repo_root, &hash);
            app.repo.expanded_commits.insert(hash, exp);
        }
    }

    let is_tty = unsafe { crate::sys::isatty(0) == 1 && crate::sys::isatty(1) == 1 };
    if cli.once || !is_tty {
        println!("{}", app.render_once_plain());
        return;
    }

    let wake_pipe = match WakePipe::new() {
        Ok(wp) => wp,
        Err(e) => {
            eprintln!("watchgit: failed to create WakePipe: {}", e);
            return;
        }
    };
    let wake_w = wake_pipe.write_fd();
    let wake_r = wake_pipe.read_fd();
    app.wake_write_fd = wake_w;
    setup_signals(wake_w);

    let raw_guard = match TerminalRawGuard::enter() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("watchgit: failed to enter raw terminal mode: {}", e);
            return;
        }
    };

    // Kick off non-blocking GitHub PR/CI badge fetch
    app.spawn_gh_pr_fetch();

    // Background watcher thread (300ms fs_sig + focus-gated 4.5s poll)
    let running = Arc::new(AtomicBool::new(true));
    let bg_running = running.clone();
    let bg_root = repo_root.clone();
    let bg_git_dir = git_dir.clone();
    let bg_tx = app.bg_tx.clone();
    let bg_refresh_running = app.bg_refresh_running.clone();
    let bg_action_running = app.bg_action_running.clone();
    let bg_epoch = app.in_app_op_epoch.clone();
    let bg_focused = app.terminal_focused.clone();
    let bg_last_focus = app.last_focus_change_secs.clone();
    let bg_last_activity = app.last_activity_secs.clone();
    let bg_limit = app.shared_log_limit.clone();
    let bg_view = app.shared_view_key.clone();
    let bg_dirty = app.shared_dirty_paths.clone();

    let bg_handle = std::thread::spawn(move || {
        let mut last_sig = {
            let dirty = bg_dirty.lock().map(|d| d.clone()).unwrap_or_default();
            compute_fs_sig(&bg_root, &bg_git_dir, &dirty)
        };
        let mut last_epoch = bg_epoch.load(Ordering::SeqCst);
        let mut tick = 0usize;

        while bg_running.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(300));
            if !bg_running.load(Ordering::SeqCst) {
                break;
            }
            if bg_refresh_running.load(Ordering::SeqCst) || bg_action_running.load(Ordering::SeqCst)
            {
                continue;
            }

            let cur_epoch = bg_epoch.load(Ordering::SeqCst);
            if cur_epoch != last_epoch {
                last_epoch = cur_epoch;
                let dirty = bg_dirty.lock().map(|d| d.clone()).unwrap_or_default();
                last_sig = compute_fs_sig(&bg_root, &bg_git_dir, &dirty);
                continue;
            }

            tick += 1;
            let dirty = bg_dirty.lock().map(|d| d.clone()).unwrap_or_default();
            let cur_sig = compute_fs_sig(&bg_root, &bg_git_dir, &dirty);
            let mut should_refresh = false;
            let mut reason = None;

            if cur_sig != last_sig {
                last_sig = cur_sig;
                should_refresh = true;
                reason = Some("Workspace/git change detected".to_string());
            } else if tick % 15 == 0 {
                let now = now_unix_secs();
                let focused = bg_focused.load(Ordering::SeqCst);
                let since_act = now.saturating_sub(bg_last_activity.load(Ordering::SeqCst));
                let since_foc = now.saturating_sub(bg_last_focus.load(Ordering::SeqCst));
                if (focused && since_act <= 900) || (!focused && since_foc <= 180) {
                    should_refresh = true;
                }
            }

            if should_refresh {
                let lim = bg_limit.load(Ordering::SeqCst);
                let view = bg_view
                    .lock()
                    .map(|v| v.clone())
                    .unwrap_or_else(|_| "default".into());
                let snap = fetch_repo_snapshot(&bg_root, &bg_git_dir, lim, &view);
                let _ = bg_tx.send(BgEvent::RefreshDone {
                    snap,
                    toast: None,
                    reason,
                });
                trigger_wake(wake_w);
            }
        }
    });

    log_msg("startup", &format!("repo={} limit={}", repo_root, limit));
    let (mut last_cols, mut last_rows) = get_terminal_size();
    app.render_frame();

    let mut buf = [0u8; 1024];
    while app.running && !SIGINT_TRIGGERED.load(Ordering::SeqCst) {
        let (cur_cols, cur_rows) = get_terminal_size();
        let cur_cols = app.fixed_cols.unwrap_or(cur_cols);
        let cur_rows = app.fixed_rows.unwrap_or(cur_rows);

        if SIGWINCH_TRIGGERED.swap(false, Ordering::SeqCst)
            || cur_cols != last_cols
            || cur_rows != last_rows
        {
            last_cols = cur_cols;
            last_rows = cur_rows;
            app.doc_dirty = true;
            app.needs_redraw = true;
        }

        if let Some(until) = app.toast_until {
            if Instant::now() >= until {
                app.toast_until = None;
                app.toast_msg.clear();
                app.needs_redraw = true;
            }
        }

        if app.needs_redraw {
            app.render_frame();
        }

        let mut poll_fds = [
            PollFd {
                fd: 0,
                events: POLLIN,
                revents: 0,
            },
            PollFd {
                fd: wake_r,
                events: POLLIN,
                revents: 0,
            },
        ];
        let res = unsafe { crate::sys::poll(poll_fds.as_mut_ptr(), 2, 250) };
        if res < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }

        if (poll_fds[1].revents & POLLIN) != 0 {
            drain_fd(wake_r);
            app.process_bg_events();
        }

        if (poll_fds[0].revents & POLLIN) != 0 {
            let n = unsafe {
                crate::sys::read(0, buf.as_mut_ptr() as *mut std::os::raw::c_void, buf.len())
            };
            if n <= 0 {
                break;
            }
            let s = String::from_utf8_lossy(&buf[..n as usize]);
            app.handle_key_sequence(&s);
            if app.needs_redraw {
                app.render_frame();
            }
        }
    }

    running.store(false, Ordering::SeqCst);
    let _ = bg_handle.join();
    drop(raw_guard);
    log_msg("shutdown", "graceful exit");
}
