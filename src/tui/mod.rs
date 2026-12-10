//! TUI state machine, background worker channels, selection & navigation helpers.

pub mod actions;
pub mod document;
pub mod input;
pub mod render;

use std::collections::{HashMap, HashSet};
use std::os::raw::c_int;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::config::{Config, EnterAction, VIEW_PRESETS};
use crate::git::{
    fetch_branches, fetch_commit_expansion, fetch_commit_file_diff, fetch_github_prs, fetch_reflog,
    fetch_repo_snapshot, fetch_wc_file_diff, run_git_action, BranchEntry, CommitExpansion,
    GhPrInfo, ReflogEntry, RepoSnapshot, RepoState,
};
use crate::logger::log_msg;
use crate::sys::trigger_wake;
use crate::theme::Theme;

#[derive(Clone, Debug, Default)]
pub struct ScreenLine {
    pub text: String,
    pub selectable_key: String,
    pub action: String,
    pub target: String,
    pub secondary: String,
}

#[derive(Clone, Debug)]
pub struct FooterHitbox {
    pub col_start: usize,
    pub col_end: usize,
    pub action: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Overlay {
    None,
    Palette,
    Settings,
    Help,
    Reflog,
    Branches,
    Logs,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PromptMode {
    None,
    CtrlX,
    JumpNext,
    JumpPrev,
    Confirm {
        label: String,
        action_id: String,
        target: String,
    },
    Input {
        kind: InputKind,
        label: String,
        buffer: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InputKind {
    Commit,
    Amend,
    NewBranch,
    Search,
    Filter,
    HelpSearch,
}

pub enum BgEvent {
    RefreshDone {
        snap: RepoSnapshot,
        toast: Option<(String, bool)>,
        reason: Option<String>,
    },
    CommitExpanded {
        hash: String,
        exp: CommitExpansion,
    },
    WcDiffLoaded {
        path: String,
        lines: Vec<String>,
    },
    CommitFileDiffLoaded {
        hash: String,
        path: String,
        lines: Vec<String>,
    },
    GhPrsLoaded(HashMap<String, GhPrInfo>),
    ReflogLoaded(Vec<ReflogEntry>),
    BranchesLoaded(Vec<BranchEntry>),
    ActionFinished {
        ok: bool,
        msg: String,
        needs_refresh: bool,
    },
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub struct TuiApp {
    pub repo: RepoState,
    pub config: Config,
    pub config_path: Option<PathBuf>,
    pub theme: Theme,
    pub enter_action: EnterAction,
    pub running: bool,

    // Terminal / viewport state
    pub fixed_cols: Option<usize>,
    pub fixed_rows: Option<usize>,
    pub cached_doc_cols: usize,
    pub doc_dirty: bool,
    pub needs_redraw: bool,
    pub scroll_offset: usize,
    pub selected_key: String,
    pub screen_lines: Vec<ScreenLine>,
    pub footer_hitboxes: Vec<FooterHitbox>,
    pub last_rendered_lines: Vec<String>,
    pub last_rendered_cols: usize,
    pub last_rendered_rows: usize,

    // Collapsible sections
    pub section_collapsed: HashMap<String, bool>,

    // Overlays & prompts
    pub overlay: Overlay,
    pub prompt: PromptMode,

    // Search & filter
    pub search_query: String,
    pub filter_query: String,
    pub help_search_query: String,

    // Toast
    pub toast_msg: String,
    pub toast_is_err: bool,
    pub toast_until: Option<Instant>,

    // Mouse double-click tracking
    pub last_click_row: Option<usize>,
    pub last_click_time: Option<Instant>,

    // Async workers & watcher coordination
    pub bg_tx: mpsc::Sender<BgEvent>,
    pub bg_rx: mpsc::Receiver<BgEvent>,
    pub wake_write_fd: c_int,
    pub bg_refresh_running: Arc<AtomicBool>,
    pub bg_action_running: Arc<AtomicBool>,
    pub in_app_op_epoch: Arc<AtomicU64>,
    pub terminal_focused: Arc<AtomicBool>,
    pub last_focus_change_secs: Arc<AtomicU64>,
    pub last_activity_secs: Arc<AtomicU64>,
    pub last_refresh_instant: Instant,
    pub shared_log_limit: Arc<AtomicUsize>,
    pub shared_view_key: Arc<Mutex<String>>,
    pub shared_dirty_paths: Arc<Mutex<Vec<String>>>,
    pub log_file_path: String,
}

impl TuiApp {
    pub fn new(
        repo: RepoState,
        config: Config,
        config_path: Option<PathBuf>,
        fixed_cols: Option<usize>,
        fixed_rows: Option<usize>,
        log_file_path: String,
    ) -> Self {
        let (bg_tx, bg_rx) = mpsc::channel();
        let theme = Theme::from_name(&config.theme);
        let enter_action = EnterAction::from_key(&config.enter_action);
        let mut section_collapsed = HashMap::new();
        section_collapsed.insert("status".to_string(), config.collapse_status);
        section_collapsed.insert("diff".to_string(), config.collapse_diff);
        section_collapsed.insert("log".to_string(), config.collapse_log);

        let now = now_unix_secs();
        let shared_log_limit = Arc::new(AtomicUsize::new(repo.log_limit));
        let shared_view_key = Arc::new(Mutex::new(repo.current_view_key().to_string()));
        let shared_dirty_paths = Arc::new(Mutex::new(repo.dirty_paths()));

        Self {
            repo,
            config,
            config_path,
            theme,
            enter_action,
            running: true,
            fixed_cols,
            fixed_rows,
            cached_doc_cols: 0,
            doc_dirty: true,
            needs_redraw: true,
            scroll_offset: 0,
            selected_key: String::new(),
            screen_lines: Vec::new(),
            footer_hitboxes: Vec::new(),
            last_rendered_lines: Vec::new(),
            last_rendered_cols: 0,
            last_rendered_rows: 0,
            section_collapsed,
            overlay: Overlay::None,
            prompt: PromptMode::None,
            search_query: String::new(),
            filter_query: String::new(),
            help_search_query: String::new(),
            toast_msg: String::new(),
            toast_is_err: false,
            toast_until: None,
            last_click_row: None,
            last_click_time: None,
            bg_tx,
            bg_rx,
            wake_write_fd: -1,
            bg_refresh_running: Arc::new(AtomicBool::new(false)),
            bg_action_running: Arc::new(AtomicBool::new(false)),
            in_app_op_epoch: Arc::new(AtomicU64::new(0)),
            terminal_focused: Arc::new(AtomicBool::new(true)),
            last_focus_change_secs: Arc::new(AtomicU64::new(now)),
            last_activity_secs: Arc::new(AtomicU64::new(now)),
            last_refresh_instant: Instant::now(),
            shared_log_limit,
            shared_view_key,
            shared_dirty_paths,
            log_file_path,
        }
    }

    pub fn mark_activity(&self) {
        self.last_activity_secs
            .store(now_unix_secs(), Ordering::SeqCst);
    }

    pub fn show_toast(&mut self, msg: impl Into<String>, is_err: bool) {
        self.toast_msg = msg.into();
        self.toast_is_err = is_err;
        self.toast_until = Some(Instant::now() + Duration::from_secs(if is_err { 4 } else { 2 }));
        self.needs_redraw = true;
    }

    pub fn sync_shared_state(&self) {
        self.shared_log_limit
            .store(self.repo.log_limit, Ordering::SeqCst);
        if let Ok(mut v) = self.shared_view_key.lock() {
            *v = self.repo.current_view_key().to_string();
        }
        if let Ok(mut d) = self.shared_dirty_paths.lock() {
            *d = self.repo.dirty_paths();
        }
    }

    pub fn save_config(&mut self) {
        self.config.theme = self.theme.name.to_string();
        self.config.collapse_status = *self.section_collapsed.get("status").unwrap_or(&false);
        self.config.collapse_diff = *self.section_collapsed.get("diff").unwrap_or(&false);
        self.config.collapse_log = *self.section_collapsed.get("log").unwrap_or(&false);
        self.config.collapse_stacks = self.repo.collapse_stacks;
        self.config.collapse_all = self.repo.collapse_all;
        self.config.show_full_paths = self.repo.show_full_paths;
        self.config.enter_action = self.enter_action.key().to_string();
        self.config.default_view = self.repo.current_view_key().to_string();
        self.config.log_limit = self.repo.log_limit;
        if let Some(ref p) = self.config_path {
            if let Err(e) = self.config.save_to_path(p) {
                self.show_toast(e, true);
            }
        }
    }

    pub fn spawn_refresh(&mut self, toast_on_done: Option<String>) {
        if self.bg_refresh_running.swap(true, Ordering::SeqCst) {
            return;
        }
        let dir = self.repo.repo_root.clone();
        let git_dir = self.repo.git_dir.clone();
        let limit = self.repo.log_limit;
        let view = self.repo.current_view_key().to_string();
        let tx = self.bg_tx.clone();
        let wake = self.wake_write_fd;
        let running_flag = self.bg_refresh_running.clone();
        let epoch = self.in_app_op_epoch.clone();

        std::thread::spawn(move || {
            let snap = fetch_repo_snapshot(&dir, &git_dir, limit, &view);
            epoch.fetch_add(1, Ordering::SeqCst);
            running_flag.store(false, Ordering::SeqCst);
            let _ = tx.send(BgEvent::RefreshDone {
                snap,
                toast: toast_on_done.map(|m| (m, false)),
                reason: None,
            });
            trigger_wake(wake);
        });
    }

    pub fn spawn_commit_expand(&mut self, hash: String) {
        let dir = self.repo.repo_root.clone();
        let tx = self.bg_tx.clone();
        let wake = self.wake_write_fd;
        std::thread::spawn(move || {
            let exp = fetch_commit_expansion(&dir, &hash);
            let _ = tx.send(BgEvent::CommitExpanded { hash, exp });
            trigger_wake(wake);
        });
    }

    pub fn spawn_wc_diff(&mut self, path: String, staged: bool, unstaged: bool, untracked: bool) {
        let dir = self.repo.repo_root.clone();
        let tx = self.bg_tx.clone();
        let wake = self.wake_write_fd;
        std::thread::spawn(move || {
            let lines = fetch_wc_file_diff(&dir, &path, staged, unstaged, untracked);
            let _ = tx.send(BgEvent::WcDiffLoaded { path, lines });
            trigger_wake(wake);
        });
    }

    pub fn spawn_commit_file_diff(&mut self, hash: String, path: String) {
        let dir = self.repo.repo_root.clone();
        let tx = self.bg_tx.clone();
        let wake = self.wake_write_fd;
        std::thread::spawn(move || {
            let lines = fetch_commit_file_diff(&dir, &hash, &path);
            let _ = tx.send(BgEvent::CommitFileDiffLoaded { hash, path, lines });
            trigger_wake(wake);
        });
    }

    pub fn spawn_gh_pr_fetch(&mut self) {
        if !self.repo.github_badges_enabled || !self.repo.is_github_repo {
            return;
        }
        let dir = self.repo.repo_root.clone();
        let tx = self.bg_tx.clone();
        let wake = self.wake_write_fd;
        std::thread::spawn(move || {
            let prs = fetch_github_prs(&dir);
            let _ = tx.send(BgEvent::GhPrsLoaded(prs));
            trigger_wake(wake);
        });
    }

    pub fn spawn_reflog_fetch(&mut self) {
        let dir = self.repo.repo_root.clone();
        let tx = self.bg_tx.clone();
        let wake = self.wake_write_fd;
        std::thread::spawn(move || {
            let entries = fetch_reflog(&dir, 40);
            let _ = tx.send(BgEvent::ReflogLoaded(entries));
            trigger_wake(wake);
        });
    }

    pub fn spawn_branches_fetch(&mut self) {
        let dir = self.repo.repo_root.clone();
        let tx = self.bg_tx.clone();
        let wake = self.wake_write_fd;
        std::thread::spawn(move || {
            let entries = fetch_branches(&dir);
            let _ = tx.send(BgEvent::BranchesLoaded(entries));
            trigger_wake(wake);
        });
    }

    pub fn spawn_git_action(&mut self, args: Vec<String>, ok_label: String) {
        if self.bg_action_running.swap(true, Ordering::SeqCst) {
            self.show_toast("Another git command is already running", false);
            return;
        }
        let dir = self.repo.repo_root.clone();
        let tx = self.bg_tx.clone();
        let wake = self.wake_write_fd;
        let running_flag = self.bg_action_running.clone();
        let epoch = self.in_app_op_epoch.clone();
        self.show_toast(format!("Running {}…", ok_label), false);

        std::thread::spawn(move || {
            let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
            let res = run_git_action(&dir, &refs);
            epoch.fetch_add(1, Ordering::SeqCst);
            running_flag.store(false, Ordering::SeqCst);
            finish_git_action(res, &ok_label, &tx, wake);
        });
    }

    pub fn process_bg_events(&mut self) {
        while let Ok(ev) = self.bg_rx.try_recv() {
            match ev {
                BgEvent::RefreshDone {
                    snap,
                    toast,
                    reason,
                } => {
                    self.repo.apply_snapshot(snap);
                    self.sync_shared_state();
                    self.last_refresh_instant = Instant::now();
                    let open_wc: Vec<(String, bool, bool, bool)> = self
                        .repo
                        .wc_files
                        .iter()
                        .filter(|f| f.expanded_in_diff)
                        .map(|f| {
                            (
                                f.path.clone(),
                                f.is_staged(),
                                f.is_unstaged(),
                                f.is_untracked,
                            )
                        })
                        .collect();
                    for (p, st, un, ut) in open_wc {
                        self.spawn_wc_diff(p, st, un, ut);
                    }
                    if let Some(r) = reason {
                        log_msg("watcher", &r);
                    }
                    if let Some((msg, err)) = toast {
                        self.show_toast(msg, err);
                    }
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                }
                BgEvent::CommitExpanded { hash, exp } => {
                    self.repo.expanded_commits.insert(hash, exp);
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                }
                BgEvent::WcDiffLoaded { path, lines } => {
                    for f in &mut self.repo.wc_files {
                        if f.path == path {
                            f.diff_lines = lines;
                            f.expanded_in_diff = true;
                            break;
                        }
                    }
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                }
                BgEvent::CommitFileDiffLoaded { hash, path, lines } => {
                    if let Some(exp) = self.repo.expanded_commits.get_mut(&hash) {
                        for f in &mut exp.files {
                            if f.path == path {
                                f.diff_lines = lines;
                                break;
                            }
                        }
                    }
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                }
                BgEvent::GhPrsLoaded(prs) => {
                    if prs.len() != self.repo.pr_by_branch.len()
                        || prs.keys().any(|k| !self.repo.pr_by_branch.contains_key(k))
                    {
                        self.repo.pr_by_branch = prs;
                        self.doc_dirty = true;
                        self.needs_redraw = true;
                    } else {
                        self.repo.pr_by_branch = prs;
                    }
                }
                BgEvent::ReflogLoaded(entries) => {
                    self.repo.reflog = entries;
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                }
                BgEvent::BranchesLoaded(entries) => {
                    self.repo.branches = entries;
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                }
                BgEvent::ActionFinished {
                    ok,
                    msg,
                    needs_refresh,
                } => {
                    self.show_toast(msg, !ok);
                    if needs_refresh {
                        self.spawn_refresh(None);
                    }
                }
            }
        }
    }

    pub fn selectable_indices(&self) -> Vec<usize> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for (i, line) in self.screen_lines.iter().enumerate() {
            if !line.selectable_key.is_empty() && seen.insert(line.selectable_key.clone()) {
                out.push(i);
            }
        }
        out
    }

    pub fn ensure_selection_valid(&mut self) {
        let indices = self.selectable_indices();
        if indices.is_empty() {
            self.selected_key.clear();
            return;
        }
        if self.selected_key.is_empty()
            || !indices
                .iter()
                .any(|&i| self.screen_lines[i].selectable_key == self.selected_key)
        {
            self.selected_key = self.screen_lines[indices[0]].selectable_key.clone();
        }
    }

    pub fn selected_line(&self) -> Option<&ScreenLine> {
        if self.selected_key.is_empty() {
            return None;
        }
        self.screen_lines
            .iter()
            .find(|l| l.selectable_key == self.selected_key)
    }

    pub fn move_selection(&mut self, delta: isize) {
        let indices = self.selectable_indices();
        if indices.is_empty() {
            return;
        }
        let cur_pos = indices
            .iter()
            .position(|&i| self.screen_lines[i].selectable_key == self.selected_key)
            .unwrap_or(0);
        let next_pos = if delta < 0 {
            cur_pos.saturating_sub((-delta) as usize)
        } else {
            (cur_pos + delta as usize).min(indices.len() - 1)
        };
        let row_idx = indices[next_pos];
        self.selected_key = self.screen_lines[row_idx].selectable_key.clone();
        self.ensure_row_visible(row_idx);
        self.needs_redraw = true;
    }

    pub fn ensure_row_visible(&mut self, row_idx: usize) {
        let (_, rows) = crate::sys::get_terminal_size();
        let rows = self.fixed_rows.unwrap_or(rows);
        let body_rows = rows.saturating_sub(1).max(1);
        if row_idx < self.scroll_offset {
            self.scroll_offset = row_idx;
        } else if row_idx >= self.scroll_offset + body_rows {
            self.scroll_offset = row_idx + 1 - body_rows;
        }
    }

    pub fn jump_search(&mut self, forward: bool) {
        let q = if self.overlay == Overlay::Help {
            self.help_search_query.to_ascii_lowercase()
        } else {
            self.search_query.to_ascii_lowercase()
        };
        if q.is_empty() {
            return;
        }
        let indices = self.selectable_indices();
        if indices.is_empty() {
            return;
        }
        let cur_pos = indices
            .iter()
            .position(|&i| self.screen_lines[i].selectable_key == self.selected_key)
            .unwrap_or(0);
        let n = indices.len();
        for step in 1..=n {
            let pos = if forward {
                (cur_pos + step) % n
            } else {
                (cur_pos + n - step) % n
            };
            let row_idx = indices[pos];
            let plain =
                crate::ansi::strip_ansi(&self.screen_lines[row_idx].text).to_ascii_lowercase();
            if plain.contains(&q) {
                self.selected_key = self.screen_lines[row_idx].selectable_key.clone();
                self.ensure_row_visible(row_idx);
                self.needs_redraw = true;
                return;
            }
        }
        self.show_toast(format!("No match for '{}'", q), false);
    }

    pub fn jump_kind(&mut self, kind: char, forward: bool) {
        let indices = self.selectable_indices();
        if indices.is_empty() {
            return;
        }
        let cur_pos = indices
            .iter()
            .position(|&i| self.screen_lines[i].selectable_key == self.selected_key)
            .unwrap_or(0);
        let n = indices.len();
        for step in 1..=n {
            let pos = if forward {
                (cur_pos + step) % n
            } else {
                (cur_pos + n - step) % n
            };
            let row_idx = indices[pos];
            let line = &self.screen_lines[row_idx];
            let matched = match kind {
                'f' => line.action == "toggle_wc_file" || line.action == "toggle_commit_file",
                'd' => line.action == "diff_hunk" || line.action == "toggle_wc_file",
                'c' => {
                    crate::ansi::strip_ansi(&line.text).contains("CONFLICT")
                        || crate::ansi::strip_ansi(&line.text).starts_with("  ▸ U ")
                        || crate::ansi::strip_ansi(&line.text).starts_with("  ▾ U ")
                }
                _ => false,
            };
            if matched {
                self.selected_key = line.selectable_key.clone();
                self.ensure_row_visible(row_idx);
                self.needs_redraw = true;
                return;
            }
        }
        self.show_toast(format!("No target for '{}'", kind), false);
    }

    pub fn cycle_view(&mut self) {
        self.repo.view_idx = (self.repo.view_idx + 1) % VIEW_PRESETS.len();
        self.sync_shared_state();
        let lbl = self.repo.current_view_label();
        self.spawn_refresh(Some(format!("View: {}", lbl)));
    }
}

pub(crate) fn finish_git_action(
    res: Result<String, String>,
    ok_label: &str,
    tx: &mpsc::Sender<BgEvent>,
    wake: c_int,
) {
    match res {
        Ok(out) => {
            let msg = if out == "ok" || out.is_empty() {
                format!("✓ {}", ok_label)
            } else {
                format!("✓ {}: {}", ok_label, out)
            };
            let _ = tx.send(BgEvent::ActionFinished {
                ok: true,
                msg,
                needs_refresh: true,
            });
        }
        Err(err) => {
            let _ = tx.send(BgEvent::ActionFinished {
                ok: false,
                msg: format!("✗ {}: {}", ok_label, err),
                needs_refresh: false,
            });
        }
    }
    trigger_wake(wake);
}
