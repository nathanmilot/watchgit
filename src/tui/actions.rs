//! Action Palette, Enter-action dispatch, git command helpers, settings editor,
//! and external editor / tmux popup / browser launchers.

use std::path::Path;
use std::process::{Command, Stdio};

use super::{finish_git_action, InputKind, Overlay, PromptMode, TuiApp};
use crate::config::{Config, EnterAction, VIEW_PRESETS};
use crate::sys::{copy_to_clipboard, resume_terminal, suspend_terminal};
use crate::theme::Theme;

fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

fn resolve_editor() -> String {
    for var in ["VISUAL", "EDITOR"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    "vi".to_string()
}

pub struct PaletteItem {
    pub id: &'static str,
    pub group: &'static str,
    pub chord: &'static str,
    pub label: &'static str,
    pub desc: &'static str,
}

impl TuiApp {
    pub fn palette_items(&self) -> Vec<PaletteItem> {
        vec![
            PaletteItem {
                id: "stage_toggle",
                group: "Working Copy & Stage",
                chord: "s / u",
                label: "Stage / Unstage File",
                desc: "Toggle staging for selected file",
            },
            PaletteItem {
                id: "stage_all",
                group: "Working Copy & Stage",
                chord: "S",
                label: "Stage All Changes",
                desc: "git add -A",
            },
            PaletteItem {
                id: "unstage_all",
                group: "Working Copy & Stage",
                chord: "U",
                label: "Unstage All",
                desc: "git reset",
            },
            PaletteItem {
                id: "discard_file",
                group: "Working Copy & Stage",
                chord: "C-x k",
                label: "Discard File Changes",
                desc: "git checkout -- <file> (with confirm)",
            },
            PaletteItem {
                id: "commit",
                group: "Commits & Branches",
                chord: "C-x c",
                label: "Commit Staged",
                desc: "git commit -m <message>",
            },
            PaletteItem {
                id: "amend",
                group: "Commits & Branches",
                chord: "C-x a",
                label: "Amend HEAD",
                desc: "git commit --amend (empty = --no-edit)",
            },
            PaletteItem {
                id: "branches",
                group: "Commits & Branches",
                chord: "b",
                label: "List All Branches",
                desc: "Browse local & remote branches, checkout/delete",
            },
            PaletteItem {
                id: "new_branch",
                group: "Commits & Branches",
                chord: "C-x b",
                label: "New Branch",
                desc: "git checkout -b <name>",
            },
            PaletteItem {
                id: "checkout",
                group: "Commits & Branches",
                chord: "C-x e",
                label: "Checkout Commit",
                desc: "git checkout <selected commit>",
            },
            PaletteItem {
                id: "rebase",
                group: "Commits & Branches",
                chord: "C-x r",
                label: "Rebase Onto Selected",
                desc: "git rebase <selected commit>",
            },
            PaletteItem {
                id: "stash_push",
                group: "Commits & Branches",
                chord: "C-x S",
                label: "Stash Push (-u)",
                desc: "git stash push -u",
            },
            PaletteItem {
                id: "stash_pop",
                group: "Commits & Branches",
                chord: "C-x P",
                label: "Stash Pop",
                desc: "git stash pop",
            },
            PaletteItem {
                id: "undo_commit",
                group: "Commits & Branches",
                chord: "C-x z",
                label: "Undo Last Commit (Soft)",
                desc: "git reset --soft HEAD~1 (with confirm)",
            },
            PaletteItem {
                id: "reflog",
                group: "Commits & Branches",
                chord: "O",
                label: "Reflog Drawer",
                desc: "Browse & restore past HEAD states",
            },
            PaletteItem {
                id: "push",
                group: "Remote & GitHub",
                chord: "C-x p",
                label: "Git Push",
                desc: "git push",
            },
            PaletteItem {
                id: "pull_rebase",
                group: "Remote & GitHub",
                chord: "C-x l",
                label: "Git Pull (--rebase)",
                desc: "git pull --rebase",
            },
            PaletteItem {
                id: "fetch",
                group: "Remote & GitHub",
                chord: "C-x f",
                label: "Git Fetch (--all --prune)",
                desc: "git fetch --all --prune",
            },
            PaletteItem {
                id: "open_pr",
                group: "Remote & GitHub",
                chord: "w",
                label: "Open PR in Browser",
                desc: "Open active branch GitHub PR",
            },
            PaletteItem {
                id: "open_editor",
                group: "Utilities & Settings",
                chord: "o",
                label: "Open File in $EDITOR",
                desc: "Suspend TUI and edit selected file",
            },
            PaletteItem {
                id: "open_tmux",
                group: "Utilities & Settings",
                chord: "C-x o",
                label: "Open in Tmux Popup",
                desc: "Open selected file in a tmux popup",
            },
            PaletteItem {
                id: "settings",
                group: "Utilities & Settings",
                chord: ",",
                label: "Settings Drawer",
                desc: "Theme, defaults & config.toml",
            },
            PaletteItem {
                id: "logs",
                group: "Utilities & Settings",
                chord: "l",
                label: "Interaction Logs",
                desc: "View recent commands & errors",
            },
        ]
    }

    pub fn selected_file_path(&self) -> Option<String> {
        let line = self.selected_line()?;
        match line.action.as_str() {
            "toggle_wc_file" => Some(line.target.clone()),
            "toggle_commit_file" => Some(line.secondary.clone()),
            _ => None,
        }
    }

    pub fn selected_commit_hash(&self) -> Option<String> {
        let line = self.selected_line()?;
        match line.action.as_str() {
            "toggle_commit" | "toggle_commit_file" => Some(line.target.clone()),
            "toggle_stack" => Some(line.secondary.clone()),
            _ => None,
        }
    }

    pub fn toggle_selected_item(&mut self) {
        let Some(line) = self.selected_line().cloned() else {
            return;
        };
        match line.action.as_str() {
            "toggle_section" => {
                let cur = *self.section_collapsed.get(&line.target).unwrap_or(&false);
                self.section_collapsed.insert(line.target, !cur);
                self.doc_dirty = true;
                self.needs_redraw = true;
            }
            "toggle_wc_file" => {
                let path = line.target;
                if self.repo.expanded_diff_files.contains(&path) {
                    self.repo.expanded_diff_files.remove(&path);
                    for f in &mut self.repo.wc_files {
                        if f.path == path {
                            f.expanded_in_diff = false;
                        }
                    }
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                } else {
                    self.repo.expanded_diff_files.insert(path.clone());
                    let mut flags = None;
                    for f in &mut self.repo.wc_files {
                        if f.path == path {
                            f.expanded_in_diff = true;
                            flags = Some((f.is_staged(), f.is_unstaged(), f.is_untracked));
                        }
                    }
                    // Auto-open Diff section if collapsed so user sees the diff
                    if self.selected_key.starts_with("wc:") {
                        self.section_collapsed.insert("diff".to_string(), false);
                    }
                    if let Some((st, un, ut)) = flags {
                        self.spawn_wc_diff(path, st, un, ut);
                    }
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                }
            }
            "toggle_commit" => {
                let hash = line.target;
                if self.repo.expanded_commits.contains_key(&hash) {
                    self.repo.expanded_commits.remove(&hash);
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                } else {
                    self.spawn_commit_expand(hash);
                }
            }
            "toggle_commit_file" => {
                let hash = line.target;
                let path = line.secondary;
                let set = self
                    .repo
                    .expanded_commit_files
                    .entry(hash.clone())
                    .or_default();
                if set.contains(&path) {
                    set.remove(&path);
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                } else {
                    set.insert(path.clone());
                    let needs_fetch = self
                        .repo
                        .expanded_commits
                        .get(&hash)
                        .and_then(|e| e.files.iter().find(|f| f.path == path))
                        .map(|f| f.diff_lines.is_empty())
                        .unwrap_or(true);
                    if needs_fetch {
                        self.spawn_commit_file_diff(hash, path);
                    }
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                }
            }
            "toggle_stack" => {
                self.repo.folded_spans.remove(&line.target);
                self.repo.folded_stacks.remove(&line.target);
                if self.repo.collapse_all || self.repo.collapse_stacks {
                    if let Some(idx) = self
                        .repo
                        .log_entries
                        .iter()
                        .position(|e| !e.is_connector_only && e.hash == line.secondary)
                    {
                        let end = self.repo.stack_end(idx, false);
                        for e in &self.repo.log_entries[idx..end] {
                            self.repo.unfolded_commits.insert(e.short_hash.clone());
                        }
                    }
                }
                self.doc_dirty = true;
                self.needs_redraw = true;
            }
            "toggle_paths" => {
                self.repo.show_full_paths = !self.repo.show_full_paths;
                self.doc_dirty = true;
                self.needs_redraw = true;
            }
            _ => {}
        }
    }

    /// Fold `hash` and its stack (the ref-less commits below it on its first-parent chain) into one pill.
    /// Commits above it are untouched. Clears unfold/fold overrides inside the span, otherwise the
    /// renderer stops merging at them.
    pub fn fold_commit_run(&mut self, hash: &str) {
        let Some(pos) = self
            .repo
            .log_entries
            .iter()
            .position(|e| !e.is_connector_only && e.hash == hash)
        else {
            return;
        };
        if self.repo.log_entries[pos].is_stash {
            return;
        }
        let end = self.repo.stack_end(pos, false);
        let shorts: Vec<String> = self.repo.log_entries[pos..end]
            .iter()
            .map(|e| e.short_hash.clone())
            .collect();
        for s in &shorts {
            self.repo.unfolded_commits.remove(s);
            self.repo.folded_stacks.remove(s);
        }
        self.repo.folded_stacks.insert(shorts[0].clone());
        self.selected_key = format!("stack:{}", shorts[0]);
        self.doc_dirty = true;
        self.needs_redraw = true;
    }

    /// Directional Left: collapse expanded item, or fold linear commit stack.
    pub fn collapse_or_fold_selected(&mut self) {
        let Some(line) = self.selected_line().cloned() else {
            return;
        };
        match line.action.as_str() {
            "toggle_section" => {
                if !*self.section_collapsed.get(&line.target).unwrap_or(&false) {
                    self.section_collapsed.insert(line.target, true);
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                }
            }
            "toggle_wc_file" => {
                if self.repo.expanded_diff_files.remove(&line.target) {
                    for f in &mut self.repo.wc_files {
                        if f.path == line.target {
                            f.expanded_in_diff = false;
                        }
                    }
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                }
            }
            "toggle_commit_file" => {
                let collapsed_file = self
                    .repo
                    .expanded_commit_files
                    .get_mut(&line.target)
                    .map(|s| s.remove(&line.secondary))
                    .unwrap_or(false);
                if collapsed_file {
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                } else {
                    // File already collapsed -> collapse parent commit and move selection to it
                    self.repo.expanded_commits.remove(&line.target);
                    self.selected_key = format!("commit:{}", line.target);
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                }
            }
            "toggle_commit" => {
                if self.repo.expanded_commits.remove(&line.target).is_some() {
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                } else {
                    // Commit already collapsed -> fold it (or its linear stack)!
                    self.fold_commit_run(&line.target);
                }
            }
            // Pill: re-merge a run split by an unfolded neighbor, else fold everything below it
            "toggle_stack" => {
                let Some(idx) = self
                    .repo
                    .log_entries
                    .iter()
                    .position(|e| !e.is_connector_only && e.hash == line.secondary)
                else {
                    return;
                };
                if self.repo.stack_end(idx, true) < self.repo.stack_end(idx, false) {
                    self.fold_commit_run(&line.secondary);
                } else if self.repo.log_entries[idx].span_end > self.repo.stack_end(idx, true)
                    && self.repo.folded_spans.insert(line.target.clone())
                {
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                }
            }
            _ => {}
        }
    }

    /// Directional Right: expand collapsed item or unfold folded stack (never closes open items).
    pub fn expand_or_unfold_selected(&mut self) {
        let Some(line) = self.selected_line().cloned() else {
            return;
        };
        match line.action.as_str() {
            "toggle_section" => {
                if *self.section_collapsed.get(&line.target).unwrap_or(&false) {
                    self.section_collapsed.insert(line.target, false);
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                }
            }
            "toggle_wc_file" => {
                if !self.repo.expanded_diff_files.contains(&line.target) {
                    self.toggle_selected_item();
                }
            }
            "toggle_commit" => {
                if !self.repo.expanded_commits.contains_key(&line.target) {
                    self.toggle_selected_item();
                }
            }
            "toggle_commit_file" => {
                let open = self
                    .repo
                    .expanded_commit_files
                    .get(&line.target)
                    .map(|s| s.contains(&line.secondary))
                    .unwrap_or(false);
                if !open {
                    self.toggle_selected_item();
                }
            }
            "toggle_stack" if self.repo.folded_spans.remove(&line.target) => {
                self.doc_dirty = true;
                self.needs_redraw = true;
            }
            "toggle_stack" => {
                self.toggle_selected_item();
                self.selected_key = format!("commit:{}", line.secondary);
            }
            _ => {}
        }
    }

    pub fn execute_enter_action(&mut self) {
        if let Some(line) = self.selected_line().cloned() {
            if line.action == "toggle_section" {
                self.toggle_selected_item();
                return;
            }
        }
        match self.enter_action {
            EnterAction::Copy => self.copy_branch_or_selected(),
            EnterAction::Diff => self.toggle_selected_item(),
            EnterAction::Stage => self.stage_or_unstage_selected(None),
            EnterAction::Checkout => {
                if let Some(h) = self.selected_commit_hash() {
                    self.safe_checkout(&h, false);
                }
            }
            EnterAction::Edit => self.open_selected_in_editor(),
            EnterAction::Menu => {
                self.overlay = Overlay::Palette;
                self.doc_dirty = true;
                self.needs_redraw = true;
            }
        }
    }

    /// Enter in Copy mode: the commit's branch name when it has one, else what `y` copies.
    fn copy_branch_or_selected(&mut self) {
        let hash = self.selected_commit_hash();
        let pick = hash.as_deref().and_then(|h| {
            let e = self
                .repo
                .log_entries
                .iter()
                .find(|e| !e.is_connector_only && e.hash == h)?;
            crate::git::pick_copy_ref(&e.refs, |r| {
                crate::git::ref_moved_at(&self.repo.repo_root, r)
            })
        });
        match pick {
            Some(name) if self.selected_file_path().is_none() => {
                copy_to_clipboard(&name);
                self.show_toast(format!("Copied branch: {}", name), false);
            }
            _ => self.copy_selected(false),
        }
    }

    pub fn copy_selected(&mut self, full_hash: bool) {
        if let Some(path) = self.selected_file_path() {
            copy_to_clipboard(&path);
            self.show_toast(format!("Copied path: {}", path), false);
        } else if let Some(hash) = self.selected_commit_hash() {
            let val = if full_hash {
                hash
            } else {
                hash.chars().take(7).collect()
            };
            copy_to_clipboard(&val);
            self.show_toast(format!("Copied: {}", val), false);
        } else if !self.repo.branch.is_empty() {
            let br = self.repo.branch.clone();
            copy_to_clipboard(&br);
            self.show_toast(format!("Copied branch: {}", br), false);
        }
    }

    pub fn stage_or_unstage_selected(&mut self, force_stage: Option<bool>) {
        let Some(path) = self.selected_file_path() else {
            self.show_toast("Select a file to stage/unstage", false);
            return;
        };
        let is_staged = self
            .repo
            .wc_files
            .iter()
            .find(|f| f.path == path)
            .map(|f| f.is_staged() && !f.is_unstaged())
            .unwrap_or(false);
        let do_stage = force_stage.unwrap_or(!is_staged);
        if do_stage {
            self.spawn_git_action(
                vec!["add".into(), "--".into(), path.clone()],
                format!("stage {}", path),
            );
        } else {
            self.spawn_git_action(
                vec![
                    "restore".into(),
                    "--staged".into(),
                    "--".into(),
                    path.clone(),
                ],
                format!("unstage {}", path),
            );
        }
    }

    pub fn run_palette_action(&mut self, id: &str) {
        self.overlay = Overlay::None;
        self.doc_dirty = true;
        self.needs_redraw = true;

        match id {
            "stage_toggle" => self.stage_or_unstage_selected(None),
            "stage_all" => {
                self.spawn_git_action(vec!["add".into(), "-A".into()], "stage all".into())
            }
            "unstage_all" => self.spawn_git_action(vec!["reset".into()], "unstage all".into()),
            "discard_file" => {
                if let Some(path) = self.selected_file_path() {
                    self.prompt = PromptMode::Confirm {
                        label: format!("Discard changes to {}", path),
                        action_id: "discard_file".into(),
                        target: path,
                    };
                } else {
                    self.show_toast("Select a file first", false);
                }
            }
            "commit" => {
                self.prompt = PromptMode::Input {
                    kind: InputKind::Commit,
                    label: "Commit message".into(),
                    buffer: String::new(),
                };
            }
            "amend" => {
                self.prompt = PromptMode::Input {
                    kind: InputKind::Amend,
                    label: "Amend message (empty = --no-edit)".into(),
                    buffer: String::new(),
                };
            }
            "branches" => {
                self.overlay = Overlay::Branches;
                self.spawn_branches_fetch();
            }
            "new_branch" => {
                self.prompt = PromptMode::Input {
                    kind: InputKind::NewBranch,
                    label: "New branch name".into(),
                    buffer: String::new(),
                };
            }
            "checkout" => {
                if let Some(h) = self.selected_commit_hash() {
                    self.safe_checkout(&h, false);
                } else {
                    self.show_toast("Select a commit first", false);
                }
            }
            "rebase" => {
                if let Some(h) = self.selected_commit_hash() {
                    self.prompt = PromptMode::Confirm {
                        label: format!("Rebase onto {}", truncate_chars(&h, 7)),
                        action_id: "rebase".into(),
                        target: h,
                    };
                } else {
                    self.show_toast("Select a commit first", false);
                }
            }
            "stash_push" => self.spawn_git_action(
                vec!["stash".into(), "push".into(), "-u".into()],
                "stash push".into(),
            ),
            "stash_pop" => {
                self.spawn_git_action(vec!["stash".into(), "pop".into()], "stash pop".into())
            }
            "undo_commit" => {
                self.prompt = PromptMode::Confirm {
                    label: "Soft-reset HEAD~1 (keep staged)".into(),
                    action_id: "undo_commit".into(),
                    target: "HEAD~1".into(),
                };
            }
            "reflog" => {
                self.overlay = Overlay::Reflog;
                self.spawn_reflog_fetch();
            }
            "push" => self.spawn_git_action(vec!["push".into()], "push".into()),
            "pull_rebase" => self.spawn_git_action(
                vec!["pull".into(), "--rebase".into()],
                "pull --rebase".into(),
            ),
            "fetch" => self.spawn_git_action(
                vec!["fetch".into(), "--all".into(), "--prune".into()],
                "fetch".into(),
            ),
            "open_pr" => self.open_pr_in_browser(),
            "open_editor" => self.open_selected_in_editor(),
            "open_tmux" => self.open_selected_in_tmux(),
            "settings" => {
                self.overlay = Overlay::Settings;
            }
            "logs" => {
                self.overlay = Overlay::Logs;
            }
            _ => {}
        }
    }

    pub fn run_confirm_action(&mut self, action_id: &str, target: &str) {
        match action_id {
            "discard_file" => {
                let is_untracked = self
                    .repo
                    .wc_files
                    .iter()
                    .find(|f| f.path == target)
                    .map(|f| f.is_untracked)
                    .unwrap_or(false);
                if is_untracked {
                    self.spawn_git_action(
                        vec![
                            "clean".into(),
                            "-fd".into(),
                            "--".into(),
                            target.to_string(),
                        ],
                        format!("discard untracked {}", target),
                    );
                } else {
                    self.spawn_git_action(
                        vec!["checkout".into(), "--".into(), target.to_string()],
                        format!("discard {}", target),
                    );
                }
            }
            "rebase" => {
                if target.starts_with('-') {
                    self.show_toast("Invalid rebase target", true);
                    return;
                }
                self.spawn_git_action(
                    vec!["rebase".into(), target.to_string()],
                    format!("rebase {}", truncate_chars(target, 7)),
                );
            }
            "undo_commit" => {
                self.spawn_git_action(
                    vec!["reset".into(), "--soft".into(), "HEAD~1".into()],
                    "soft-reset HEAD~1".into(),
                );
            }
            "reflog_reset" => {
                self.spawn_git_action(
                    vec!["reset".into(), "--soft".into(), target.to_string()],
                    format!("soft-reset {}", target),
                );
            }
            "delete_branch" => {
                self.spawn_git_action(
                    vec![
                        "branch".into(),
                        "-d".into(),
                        "--".into(),
                        target.to_string(),
                    ],
                    format!("delete branch {}", target),
                );
            }
            _ => {}
        }
    }

    pub fn submit_text_input(&mut self, kind: InputKind, text: String) {
        let trimmed = text.trim().to_string();
        match kind {
            InputKind::Commit => {
                if !trimmed.is_empty() {
                    self.spawn_git_action(
                        vec!["commit".into(), "-m".into(), trimmed],
                        "commit".into(),
                    );
                }
            }
            InputKind::Amend => {
                if trimmed.is_empty() {
                    self.spawn_git_action(
                        vec!["commit".into(), "--amend".into(), "--no-edit".into()],
                        "amend --no-edit".into(),
                    );
                } else {
                    self.spawn_git_action(
                        vec!["commit".into(), "--amend".into(), "-m".into(), trimmed],
                        "amend".into(),
                    );
                }
            }
            InputKind::NewBranch => {
                if trimmed.starts_with('-') {
                    self.show_toast("Invalid branch name", true);
                } else if !trimmed.is_empty() {
                    self.spawn_git_action(
                        vec!["checkout".into(), "-b".into(), trimmed.clone()],
                        format!("branch {}", trimmed),
                    );
                }
            }
            InputKind::Search => {
                self.search_query = trimmed;
                self.doc_dirty = true;
                self.needs_redraw = true;
                self.jump_search(true);
            }
            InputKind::Filter => {
                self.filter_query = trimmed;
                self.doc_dirty = true;
                self.needs_redraw = true;
            }
            InputKind::HelpSearch => {
                self.help_search_query = trimmed;
                self.doc_dirty = true;
                self.needs_redraw = true;
                self.jump_search(true);
            }
        }
    }

    pub fn adjust_setting(&mut self, id: &str, forward: bool) {
        match id {
            "theme" => {
                let next = if forward {
                    Theme::next_name(self.theme.name)
                } else {
                    Theme::prev_name(self.theme.name)
                };
                self.theme = Theme::from_name(next);
            }
            "collapse_status" => {
                let v = !*self.section_collapsed.get("status").unwrap_or(&false);
                self.section_collapsed.insert("status".into(), v);
            }
            "collapse_diff" => {
                let v = !*self.section_collapsed.get("diff").unwrap_or(&false);
                self.section_collapsed.insert("diff".into(), v);
            }
            "collapse_log" => {
                let v = !*self.section_collapsed.get("log").unwrap_or(&false);
                self.section_collapsed.insert("log".into(), v);
            }
            "collapse_stacks" => {
                self.repo.collapse_stacks = !self.repo.collapse_stacks;
                self.repo.unfolded_commits.clear();
                self.repo.folded_spans.clear();
            }
            "collapse_all" => {
                self.repo.collapse_all = !self.repo.collapse_all;
                self.repo.folded_stacks.clear();
                self.repo.unfolded_commits.clear();
                self.repo.folded_spans.clear();
            }
            "always_show_status" => {
                self.config.always_show_status = !self.config.always_show_status
            }
            "always_show_diff" => self.config.always_show_diff = !self.config.always_show_diff,
            "show_full_paths" => self.repo.show_full_paths = !self.repo.show_full_paths,
            "auto_expand_head" => self.config.auto_expand_head = !self.config.auto_expand_head,
            "enter_action" => {
                self.enter_action = if forward {
                    self.enter_action.next()
                } else {
                    self.enter_action.prev()
                };
            }
            "default_view" => {
                let n = VIEW_PRESETS.len();
                self.repo.view_idx = if forward {
                    (self.repo.view_idx + 1) % n
                } else {
                    (self.repo.view_idx + n - 1) % n
                };
                self.sync_shared_state();
                self.spawn_refresh(None);
            }
            "log_limit" => {
                if forward {
                    self.repo.log_limit = (self.repo.log_limit + 10).min(500);
                } else {
                    self.repo.log_limit = self.repo.log_limit.saturating_sub(10).max(5);
                }
                self.sync_shared_state();
                self.spawn_refresh(None);
            }
            "github_badges" => {
                self.config.github_badges = match self.config.github_badges.as_str() {
                    "auto" => "true".into(),
                    "true" => "false".into(),
                    _ => "auto".into(),
                };
                self.repo.github_badges_enabled =
                    self.config.resolve_github_badges(self.repo.is_github_repo);
                if self.repo.github_badges_enabled {
                    self.spawn_gh_pr_fetch();
                } else {
                    self.repo.pr_by_branch.clear();
                }
            }
            _ => {}
        }
        self.save_config();
        self.doc_dirty = true;
        self.invalidate_render_cache();
        self.needs_redraw = true;
    }

    pub fn reset_settings_defaults(&mut self) {
        self.config = Config::default();
        self.theme = Theme::from_name(&self.config.theme);
        self.enter_action = EnterAction::from_key(&self.config.enter_action);
        self.section_collapsed
            .insert("status".into(), self.config.collapse_status);
        self.section_collapsed
            .insert("diff".into(), self.config.collapse_diff);
        self.section_collapsed
            .insert("log".into(), self.config.collapse_log);
        self.repo.collapse_stacks = self.config.collapse_stacks;
        self.repo.collapse_all = self.config.collapse_all;
        self.repo.folded_stacks.clear();
        self.repo.unfolded_commits.clear();
        self.repo.folded_spans.clear();
        self.repo.show_full_paths = self.config.show_full_paths;
        self.repo.log_limit = self.config.log_limit;
        self.repo.view_idx = 0;
        self.save_config();
        self.doc_dirty = true;
        self.invalidate_render_cache();
        self.show_toast("Settings reset to defaults", false);
    }

    pub fn open_selected_in_editor(&mut self) {
        let Some(rel) = self.selected_file_path() else {
            self.show_toast("Select a file to open in $EDITOR", false);
            return;
        };
        let full = Path::new(&self.repo.repo_root).join(&rel);
        let editor = resolve_editor();
        let parts: Vec<&str> = editor.split_whitespace().collect();
        if parts.is_empty() {
            return;
        }
        suspend_terminal();
        let res = Command::new(parts[0])
            .args(&parts[1..])
            .arg(&full)
            .current_dir(&self.repo.repo_root)
            .status();
        resume_terminal();
        self.invalidate_render_cache();
        match res {
            Ok(_) => self.spawn_refresh(Some(format!("Edited {}", rel))),
            Err(e) => self.show_toast(format!("✗ Failed to launch {}: {}", parts[0], e), true),
        }
    }

    pub fn open_selected_in_tmux(&mut self) {
        let Some(rel) = self.selected_file_path() else {
            self.show_toast("Select a file to open in tmux popup", false);
            return;
        };
        if std::env::var_os("TMUX").is_none() {
            self.open_selected_in_editor();
            return;
        }
        let full = Path::new(&self.repo.repo_root).join(&rel);
        let custom_opener = std::env::var("WATCHGIT_TMUX_OPENER")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let spawn_res = if let Some(opener) = custom_opener {
            Command::new("tmux")
                .args([
                    "display-popup",
                    "-E",
                    "-w",
                    "85%",
                    "-h",
                    "80%",
                    "-d",
                    &self.repo.repo_root,
                    "--",
                    &opener,
                    &rel,
                    &self.repo.repo_root,
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        } else {
            let editor = resolve_editor();
            let parts: Vec<String> = editor.split_whitespace().map(str::to_string).collect();
            if parts.is_empty() {
                return;
            }
            let mut cmd = Command::new("tmux");
            cmd.args([
                "display-popup",
                "-E",
                "-w",
                "85%",
                "-h",
                "80%",
                "-d",
                &self.repo.repo_root,
                "--",
            ]);
            cmd.args(&parts);
            cmd.arg(&full);
            cmd.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        };

        match spawn_res {
            Ok(_) => self.show_toast(format!("Opened {} in popup", rel), false),
            Err(e) => self.show_toast(format!("✗ tmux popup failed: {}", e), true),
        }
    }

    /// Returns count of staged, modified, deleted, or conflicted tracked files.
    pub fn dirty_tracked_count(&self) -> usize {
        self.repo
            .wc_files
            .iter()
            .filter(|f| f.is_conflict || f.is_staged() || (f.is_unstaged() && !f.is_untracked))
            .count()
    }

    /// Safe checkout guard: blocks if tracked files are staged/modified/conflicted
    /// or if a merge/rebase/cherry-pick is in progress, AND re-checks live
    /// `git status --porcelain --untracked-files=no` inside the worker before running `git checkout`.
    pub fn safe_checkout(&mut self, name: &str, is_remote: bool) {
        if let Some(ref op) = self.repo.in_progress_op {
            self.show_toast(format!("✗ Checkout blocked: {} in progress", op), true);
            return;
        }
        let dirty = self.dirty_tracked_count();
        if dirty > 0 {
            self.show_toast(
                format!(
                    "✗ Checkout blocked: {} staged/modified file{} (commit or C-x S stash first)",
                    dirty,
                    if dirty == 1 { "" } else { "s" }
                ),
                true,
            );
            return;
        }

        let target = if is_remote {
            name.split_once('/')
                .map(|(_, r)| r)
                .unwrap_or(name)
                .to_string()
        } else {
            name.to_string()
        };
        if target.is_empty() || target.starts_with('-') {
            self.show_toast("✗ Invalid checkout target", true);
            return;
        }
        let label = format!("checkout {}", truncate_chars(&target, 24));

        if self
            .bg_action_running
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            self.show_toast("Another git command is already running", false);
            return;
        }

        self.overlay = Overlay::None;
        self.doc_dirty = true;

        let dir = self.repo.repo_root.clone();
        let tx = self.bg_tx.clone();
        let wake = self.wake_write_fd;
        let running_flag = self.bg_action_running.clone();
        let epoch = self.in_app_op_epoch.clone();
        self.show_toast(format!("Running {}…", label), false);

        std::thread::spawn(move || {
            // Double-check live git status right before checkout to close any watcher race
            let live_dirty = crate::git::run_git_output(
                &dir,
                &["status", "--porcelain", "--untracked-files=no"],
            )
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);

            if live_dirty {
                running_flag.store(false, std::sync::atomic::Ordering::SeqCst);
                let _ = tx.send(crate::tui::BgEvent::ActionFinished {
                    ok: false,
                    msg: "✗ Checkout blocked: uncommitted changes (commit or C-x S stash first)"
                        .into(),
                    needs_refresh: true,
                });
                crate::sys::trigger_wake(wake);
                return;
            }

            let res = crate::git::run_git_action(&dir, &["checkout", &target]);
            epoch.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            running_flag.store(false, std::sync::atomic::Ordering::SeqCst);
            finish_git_action(res, &label, &tx, wake);
        });
    }

    pub fn checkout_branch_item(&mut self, name: &str, is_remote: bool) {
        self.safe_checkout(name, is_remote);
    }

    pub fn open_pr_in_browser(&mut self) {
        let pr_url = self
            .repo
            .pr_by_branch
            .get(&self.repo.branch)
            .map(|p| p.url.clone())
            .filter(|u| u.starts_with("https://") || u.starts_with("http://"));
        if let Some(url) = pr_url {
            let opener = if cfg!(target_os = "macos") {
                "open"
            } else {
                "xdg-open"
            };
            match Command::new(opener)
                .arg(&url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(_) => self.show_toast(format!("Opened {}", url), false),
                Err(e) => self.show_toast(format!("✗ Failed to open browser: {}", e), true),
            }
        } else {
            self.show_toast("No open GitHub PR for current branch", false);
        }
    }
}
