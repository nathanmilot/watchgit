//! Builds the virtual document (`Vec<ScreenLine>`) for the main 3-section view
//! (`1:Status`, `2:Diff`, `3:Log`) and all overlays (Palette, Settings, Help, Reflog, Logs).

use std::collections::HashSet;

use super::{Overlay, ScreenLine, TuiApp};
use crate::ansi::{strip_ansi, truncate_ansi_ellipsis, v_len, wrap_ansi, RESET};
use crate::config::VIEW_PRESETS;
use crate::dag::{
    build_commit_drawer, compute_display_names, format_log_entry_lines, format_section_header,
    format_wc_file_row, format_wc_header_box, LogEntryRenderOpts,
};
use crate::logger;

impl TuiApp {
    pub fn build_document(&mut self, cols: usize) {
        self.screen_lines.clear();
        match self.overlay {
            Overlay::None => self.build_main_document(cols),
            Overlay::Palette => self.build_palette_overlay(cols),
            Overlay::Settings => self.build_settings_overlay(cols),
            Overlay::Help => self.build_help_overlay(cols),
            Overlay::Reflog => self.build_reflog_overlay(cols),
            Overlay::Branches => self.build_branches_overlay(cols),
            Overlay::Logs => self.build_logs_overlay(cols),
        }
        self.ensure_selection_valid();
    }

    fn build_main_document(&mut self, cols: usize) {
        let theme = self.theme;
        let filter_q = self.filter_query.to_ascii_lowercase();
        let filtering = !filter_q.is_empty();

        let wc_disp_map = if !self.repo.wc_files.is_empty() {
            let paths: Vec<String> = self.repo.wc_files.iter().map(|f| f.path.clone()).collect();
            compute_display_names(&paths, self.repo.show_full_paths)
        } else {
            std::collections::HashMap::new()
        };

        // ── 1. Status Section ────────────────────────────────────────────────
        let show_status = self.repo.has_wc_changes()
            || self.repo.in_progress_op.is_some()
            || self.config.always_show_status;
        if show_status {
            let collapsed = *self.section_collapsed.get("status").unwrap_or(&false);
            let badge = if self.repo.wc_files.is_empty() {
                "\x1b[2mclean\x1b[0m".to_string()
            } else {
                format!("\x1b[33m({})\x1b[0m", self.repo.wc_files.len())
            };
            self.screen_lines.push(ScreenLine {
                text: format_section_header("1:Status", &badge, collapsed, cols, &theme),
                selectable_key: "sec:status".to_string(),
                action: "toggle_section".to_string(),
                target: "status".to_string(),
                secondary: String::new(),
            });

            if !collapsed {
                // Framed working-copy summary box
                for bl in format_wc_header_box(&self.repo, cols, &theme) {
                    self.screen_lines.push(ScreenLine {
                        text: bl,
                        selectable_key: String::new(),
                        action: String::new(),
                        target: String::new(),
                        secondary: String::new(),
                    });
                }

                for f in &self.repo.wc_files {
                    if filtering && !f.path.to_ascii_lowercase().contains(&filter_q) {
                        continue;
                    }
                    let disp = wc_disp_map
                        .get(&f.path)
                        .map(|s| s.as_str())
                        .unwrap_or(&f.path);
                    let row = format_wc_file_row(f, disp, f.expanded_in_diff, cols, &theme);
                    self.screen_lines.push(ScreenLine {
                        text: row,
                        selectable_key: format!("wc:{}", f.path),
                        action: "toggle_wc_file".to_string(),
                        target: f.path.clone(),
                        secondary: String::new(),
                    });
                }
            }
        }

        // ── 2. Diff Section ──────────────────────────────────────────────────
        let show_diff = self.repo.has_wc_changes() || self.config.always_show_diff;
        if show_diff {
            let collapsed = *self.section_collapsed.get("diff").unwrap_or(&false);
            let exp_cnt = self
                .repo
                .wc_files
                .iter()
                .filter(|f| f.expanded_in_diff)
                .count();
            let badge = if exp_cnt > 0 {
                format!(
                    "\x1b[32m({}/{} open)\x1b[0m",
                    exp_cnt,
                    self.repo.wc_files.len()
                )
            } else {
                format!("\x1b[2m({} files)\x1b[0m", self.repo.wc_files.len())
            };
            self.screen_lines.push(ScreenLine {
                text: format_section_header("2:Diff", &badge, collapsed, cols, &theme),
                selectable_key: "sec:diff".to_string(),
                action: "toggle_section".to_string(),
                target: "diff".to_string(),
                secondary: String::new(),
            });

            if !collapsed {
                let diff_w = cols.saturating_sub(5).max(12);

                if self.repo.wc_files.is_empty() {
                    self.screen_lines.push(ScreenLine {
                        text: "  \x1b[2m(no working tree changes)\x1b[0m".to_string(),
                        ..Default::default()
                    });
                } else {
                    for f in &self.repo.wc_files {
                        if filtering && !f.path.to_ascii_lowercase().contains(&filter_q) {
                            continue;
                        }
                        let disp = wc_disp_map
                            .get(&f.path)
                            .map(|s| s.as_str())
                            .unwrap_or(&f.path);
                        let row = format_wc_file_row(f, disp, f.expanded_in_diff, cols, &theme);
                        self.screen_lines.push(ScreenLine {
                            text: row,
                            selectable_key: format!("diff:{}", f.path),
                            action: "toggle_wc_file".to_string(),
                            target: f.path.clone(),
                            secondary: String::new(),
                        });

                        if f.expanded_in_diff {
                            if f.diff_lines.is_empty() {
                                self.screen_lines.push(ScreenLine {
                                    text: format!(
                                        "    {}│{} \x1b[2m(no diff / loading…)\x1b[0m",
                                        theme.diff_guide_fg, RESET
                                    ),
                                    ..Default::default()
                                });
                            } else {
                                for dline in &f.diff_lines {
                                    for w in wrap_ansi(dline, diff_w) {
                                        self.screen_lines.push(ScreenLine {
                                            text: format!(
                                                "    {}│{} {}",
                                                theme.diff_guide_fg, RESET, w
                                            ),
                                            selectable_key: String::new(),
                                            action: "diff_hunk".to_string(),
                                            target: f.path.clone(),
                                            secondary: strip_ansi(&w),
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // ── 3. Log Section ───────────────────────────────────────────────────
        let log_collapsed = *self.section_collapsed.get("log").unwrap_or(&false);
        let view_lbl = self.repo.current_view_label();
        let commit_cnt = self
            .repo
            .log_entries
            .iter()
            .filter(|e| !e.is_connector_only)
            .count();
        let log_badge = format!("\x1b[2m({} · {})\x1b[0m", commit_cnt, view_lbl);
        self.screen_lines.push(ScreenLine {
            text: format_section_header("3:Log", &log_badge, log_collapsed, cols, &theme),
            selectable_key: "sec:log".to_string(),
            action: "toggle_section".to_string(),
            target: "log".to_string(),
            secondary: String::new(),
        });

        if !log_collapsed {
            // If status was hidden (clean repo), show compact WC header box at top of log
            if !show_status {
                for bl in format_wc_header_box(&self.repo, cols, &theme) {
                    self.screen_lines.push(ScreenLine {
                        text: bl,
                        ..Default::default()
                    });
                }
            }

            // Detect linear foldable commit runs (consecutive non-HEAD, non-ref, single-parent commits)
            let mut idx = 0;
            let entries = &self.repo.log_entries;
            while idx < entries.len() {
                let e = &entries[idx];
                if e.is_connector_only {
                    if !filtering {
                        self.screen_lines.push(ScreenLine {
                            text: crate::dag::style_jj_graph(&e.graph, false, false, false),
                            ..Default::default()
                        });
                    }
                    idx += 1;
                    continue;
                }

                if filtering {
                    let hay = format!(
                        "{} {} {} {}",
                        e.short_hash,
                        e.refs.join(" "),
                        e.author,
                        e.subject
                    )
                    .to_ascii_lowercase();
                    if !hay.contains(&filter_q) {
                        idx += 1;
                        continue;
                    }
                }

                // Deep fold: the commit, its stack and the side branches that start and end inside it
                if !filtering
                    && e.span_end > idx + 1
                    && self.repo.folded_spans.contains(&e.short_hash)
                    && !self.repo.expanded_commits.contains_key(&e.hash)
                {
                    self.screen_lines.extend(format_log_entry_lines(
                        e,
                        &self.repo.pr_by_branch,
                        LogEntryRenderOpts {
                            is_expanded: false,
                            refs_expanded: self.repo.refs_expanded.contains(&e.hash),
                            folded_count: Some(e.span_count),
                            has_graph_above: idx > 0,
                            has_graph_below: e.span_end < entries.len(),
                            cols,
                        },
                        &theme,
                    ));
                    idx = e.span_end;
                    continue;
                }

                // Check explicitly folded commit, collapse_all default, or auto-folded linear run
                let is_unfolded_override = self.repo.unfolded_commits.contains(&e.short_hash);
                let explicitly_folded = !filtering
                    && !e.is_stash
                    && (self.repo.folded_stacks.contains(&e.short_hash)
                        || (self.repo.collapse_all && !is_unfolded_override))
                    && !self.repo.expanded_commits.contains_key(&e.hash);
                let auto_run_head = !filtering
                    && !e.is_head
                    && !e.is_stash
                    && e.parent_count == 1
                    && e.refs.is_empty()
                    && self.repo.collapse_stacks
                    && !is_unfolded_override
                    && !self.repo.expanded_commits.contains_key(&e.hash);

                if explicitly_folded || auto_run_head {
                    let run_end = self.repo.stack_end(idx, true);
                    let run_len = run_end - idx;
                    if (explicitly_folded && run_len >= 1) || (auto_run_head && run_len >= 2) {
                        self.screen_lines.extend(format_log_entry_lines(
                            e,
                            &self.repo.pr_by_branch,
                            LogEntryRenderOpts {
                                is_expanded: false,
                                refs_expanded: self.repo.refs_expanded.contains(&e.hash),
                                folded_count: Some(run_len),
                                has_graph_above: idx > 0,
                                has_graph_below: run_end < entries.len(),
                                cols,
                            },
                            &theme,
                        ));
                        idx = run_end;
                        continue;
                    }
                }

                let is_exp = self.repo.expanded_commits.contains_key(&e.hash);
                self.screen_lines.extend(format_log_entry_lines(
                    e,
                    &self.repo.pr_by_branch,
                    LogEntryRenderOpts {
                        is_expanded: is_exp,
                        refs_expanded: self.repo.refs_expanded.contains(&e.hash),
                        folded_count: None,
                        has_graph_above: idx > 0,
                        has_graph_below: idx + 1 < entries.len(),
                        cols,
                    },
                    &theme,
                ));

                if let Some(exp) = self.repo.expanded_commits.get(&e.hash) {
                    let empty = HashSet::new();
                    let exp_files = self
                        .repo
                        .expanded_commit_files
                        .get(&e.hash)
                        .unwrap_or(&empty);
                    self.screen_lines.extend(build_commit_drawer(
                        exp,
                        exp_files,
                        self.repo.show_full_paths,
                        cols,
                        &theme,
                    ));
                }

                idx += 1;
            }
        }
    }

    fn push_modal_header(&mut self, title: &str, subtitle: &str, cols: usize, border_fg: &str) {
        let inner = cols.saturating_sub(4).max(16);
        let hdr = format!(" {} ", title);
        let fill = inner.saturating_sub(v_len(&hdr)).max(1);
        self.screen_lines.push(ScreenLine {
            text: format!(
                "{}╭─{}{}{}{}{}╮{}",
                border_fg,
                self.theme.section_title_fg,
                hdr,
                RESET,
                border_fg,
                "─".repeat(fill),
                RESET
            ),
            ..Default::default()
        });
        if !subtitle.is_empty() {
            let sub = truncate_ansi_ellipsis(subtitle, inner);
            let pad = inner.saturating_sub(v_len(&sub));
            self.screen_lines.push(ScreenLine {
                text: format!(
                    "{}│{} \x1b[2m{}\x1b[0m{} {}│{}",
                    border_fg,
                    RESET,
                    sub,
                    " ".repeat(pad),
                    border_fg,
                    RESET
                ),
                ..Default::default()
            });
        }
    }

    fn push_modal_row(&mut self, bdr: &str, inner: usize, mut line: ScreenLine) {
        format_modal_row(bdr, inner, &mut line);
        self.screen_lines.push(line);
    }

    fn push_modal_footer(&mut self, cols: usize, border_fg: &str) {
        let inner = cols.saturating_sub(4).max(16);
        self.screen_lines.push(ScreenLine {
            text: format!("{}╰{}╯{}", border_fg, "─".repeat(inner + 2), RESET),
            ..Default::default()
        });
    }

    fn build_palette_overlay(&mut self, cols: usize) {
        let bdr = self.theme.modal_border_fg;
        let inner = cols.saturating_sub(4).max(16);
        self.push_modal_header(
            "Action Palette",
            "j/k move · Enter run · Esc close",
            cols,
            bdr,
        );
        let items = self.palette_items();
        let mut last_group = "";
        for (i, item) in items.iter().enumerate() {
            if item.group != last_group {
                last_group = item.group;
                let ghdr = format!("── {} ", item.group);
                let fill = inner.saturating_sub(v_len(&ghdr)).max(1);
                self.screen_lines.push(ScreenLine {
                    text: format!(
                        "{}│{} {}{}{}{} {}│{}",
                        bdr,
                        RESET,
                        self.theme.accent_fg,
                        ghdr,
                        "─".repeat(fill),
                        RESET,
                        bdr,
                        RESET
                    ),
                    ..Default::default()
                });
            }
            let key_pill = format!("\x1b[1;33m{:<8}\x1b[0m", item.chord);
            self.push_modal_row(
                bdr,
                inner,
                ScreenLine {
                    text: format!(" {}  {}  \x1b[2m{}\x1b[0m", key_pill, item.label, item.desc),
                    selectable_key: format!("pal:{}", i),
                    action: "palette_item".to_string(),
                    target: item.id.to_string(),
                    secondary: String::new(),
                },
            );
        }
        self.push_modal_footer(cols, bdr);
    }

    fn build_settings_overlay(&mut self, cols: usize) {
        let bdr = self.theme.modal_border_fg;
        let inner = cols.saturating_sub(4).max(16);
        let cfg_disp = self
            .config_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "~/.config/watchgit/config.toml".to_string());
        self.push_modal_header(
            "Settings",
            &format!(
                "Enter/Left/Right toggle · R reset · Esc close · {}",
                cfg_disp
            ),
            cols,
            bdr,
        );

        let rows: Vec<(&str, &str, String)> = vec![
            (
                "theme",
                "Theme",
                format!("{} ({})", self.theme.display_name, self.theme.name),
            ),
            (
                "collapse_status",
                "Start Status Collapsed",
                yn(*self.section_collapsed.get("status").unwrap_or(&false)),
            ),
            (
                "collapse_diff",
                "Start Diff Collapsed",
                yn(*self.section_collapsed.get("diff").unwrap_or(&false)),
            ),
            (
                "collapse_log",
                "Start Log Collapsed",
                yn(*self.section_collapsed.get("log").unwrap_or(&false)),
            ),
            (
                "collapse_stacks",
                "Fold Linear Stacks",
                yn(self.repo.collapse_stacks),
            ),
            (
                "collapse_all",
                "Collapse All by Default",
                yn(self.repo.collapse_all),
            ),
            (
                "always_show_status",
                "Always Show Status",
                yn(self.config.always_show_status),
            ),
            (
                "always_show_diff",
                "Always Show Diff",
                yn(self.config.always_show_diff),
            ),
            (
                "show_full_paths",
                "Show Full Paths",
                yn(self.repo.show_full_paths),
            ),
            (
                "auto_expand_head",
                "Auto-Expand HEAD",
                yn(self.config.auto_expand_head),
            ),
            (
                "enter_action",
                "Enter Key Action",
                self.enter_action.label().to_string(),
            ),
            (
                "default_view",
                "Default Log View",
                VIEW_PRESETS[self.repo.view_idx % VIEW_PRESETS.len()]
                    .1
                    .to_string(),
            ),
            (
                "log_limit",
                "Log Commit Limit",
                self.repo.log_limit.to_string(),
            ),
            (
                "github_badges",
                "GitHub PR/CI Badges",
                self.config.github_badges.clone(),
            ),
        ];

        for (id, label, val) in rows {
            self.push_modal_row(
                bdr,
                inner,
                ScreenLine {
                    text: format!(" {:<26} {}{}{}", label, self.theme.accent_fg, val, RESET),
                    selectable_key: format!("set:{}", id),
                    action: "setting_item".to_string(),
                    target: id.to_string(),
                    secondary: String::new(),
                },
            );
        }
        self.push_modal_footer(cols, bdr);
    }

    fn build_help_overlay(&mut self, cols: usize) {
        let bdr = self.theme.help_border_fg;
        let inner = cols.saturating_sub(4).max(16);
        let sub = if self.help_search_query.is_empty() {
            "j/k scroll · / search · n/N next/prev · Esc/? close".to_string()
        } else {
            format!(
                "Search: '{}' · n/N next/prev · Esc clear/close",
                self.help_search_query
            )
        };
        self.push_modal_header("watchgit Help", &sub, cols, bdr);

        let help_rows: &[(&str, &str)] = &[
            ("── Navigation", ""),
            ("j / k / ↑ / ↓", "Move selection down / up"),
            ("g / G", "Jump to top / bottom"),
            ("C-d / C-u / PgDn / PgUp", "Half-page down / up"),
            (
                "Tab / Space / → / ←",
                "Expand / collapse commit, file diff, or section",
            ),
            ("1 / 2 / 3", "Toggle Status / Diff / Log sections"),
            ("d / D", "Toggle inline diff on selected item / all files"),
            ("z / Z", "Fold selected stack / toggle fold all stacks"),
            ("c", "Collapse all expanded commits & diffs"),
            ("p", "Toggle short disambiguated paths vs full repo paths"),
            (
                "v",
                "Cycle log view (Default / Mine / Branches / All / Stashes / Conflicts)",
            ),
            ("+ / -", "Increase / decrease log commit limit"),
            (
                "t / T",
                "Next / previous color theme (10 themes, Emerald default)",
            ),
            ("r", "Force async refresh (+ GitHub PR badges)"),
            ("── Search & Jumps", ""),
            ("/  |  n / N", "Search document | next / previous match"),
            ("F", "Filter document rows (Esc clears filter)"),
            ("]f / [f", "Next / previous file"),
            ("]d / [d", "Next / previous diff hunk"),
            ("]c / [c", "Next / previous merge conflict"),
            ("── Actions (Enter / Palette / C-x chords)", ""),
            (
                "Enter  |  m / M",
                "Run active Enter action | cycle Enter mode",
            ),
            ("a  |  C-x ?", "Open Action Palette"),
            (
                "s / u / S / U",
                "Stage / unstage file | Stage / unstage all",
            ),
            ("C-x c / C-x a", "Commit (-m) / Amend (--no-edit or -m)"),
            ("C-x b / C-x e", "New branch / Checkout selected commit"),
            (
                "C-x r / C-x k",
                "Rebase onto selected / Discard file changes",
            ),
            ("C-x p / C-x f / C-x l", "Push / Fetch / Pull (--rebase)"),
            ("C-x S / C-x P", "Stash push (-u) / Stash pop"),
            ("C-x z", "Undo last commit (git reset --soft HEAD~1)"),
            ("o / C-x o", "Open file in $EDITOR / open in tmux popup"),
            ("w", "Open active branch GitHub PR in browser"),
            ("y / Y", "Copy hash or path (OSC 52 + tmux + clipboard)"),
            ("── Drawers & Overlays", ""),
            (
                ",  |  C-x ,",
                "Settings drawer (persisted to ~/.config/watchgit/config.toml)",
            ),
            (
                "O  |  C-x O",
                "Reflog drawer (checkout or soft-reset past HEAD)",
            ),
            (
                "a b  |  B",
                "Branches view (list all local/remote branches, checkout/delete)",
            ),
            ("l  |  !", "Interaction & command log (L copies log path)"),
            ("? / h  |  q / C-c", "Help overlay | Quit"),
        ];

        for (i, (k, desc)) in help_rows.iter().enumerate() {
            if desc.is_empty() {
                self.push_modal_row(
                    bdr,
                    inner,
                    ScreenLine {
                        text: format!(" {}{}{}", self.theme.accent_fg, k, RESET),
                        ..Default::default()
                    },
                );
            } else {
                self.push_modal_row(
                    bdr,
                    inner,
                    ScreenLine {
                        text: format!(" \x1b[1;33m{:<24}\x1b[0m {}", k, desc),
                        selectable_key: format!("help:{}", i),
                        ..Default::default()
                    },
                );
            }
        }
        self.push_modal_footer(cols, bdr);
    }

    fn build_reflog_overlay(&mut self, cols: usize) {
        let bdr = self.theme.modal_border_fg;
        let inner = cols.saturating_sub(4).max(16);
        self.push_modal_header(
            "Reflog Drawer",
            "j/k move · Enter checkout · r soft-reset · y copy hash · Esc close",
            cols,
            bdr,
        );
        if self.repo.reflog.is_empty() {
            self.push_modal_row(
                bdr,
                inner,
                ScreenLine {
                    text: " \x1b[2m(loading reflog…)\x1b[0m".to_string(),
                    ..Default::default()
                },
            );
        } else {
            for (i, r) in self.repo.reflog.iter().enumerate() {
                let mut line = ScreenLine {
                    text: format!(
                        " \x1b[36m{:<10}\x1b[0m \x1b[33m{}\x1b[0m  {}  \x1b[2m{}\x1b[0m",
                        r.selector, r.short_hash, r.action, r.rel_date
                    ),
                    selectable_key: format!("reflog:{}", i),
                    action: "reflog_item".to_string(),
                    target: r.short_hash.clone(),
                    secondary: r.selector.clone(),
                };
                format_modal_row(bdr, inner, &mut line);
                self.screen_lines.push(line);
            }
        }
        self.push_modal_footer(cols, bdr);
    }

    fn build_branches_overlay(&mut self, cols: usize) {
        let bdr = self.theme.modal_border_fg;
        let inner = cols.saturating_sub(4).max(16);
        self.push_modal_header(
            "Branches",
            "j/k move · Enter checkout · n new · d delete · y copy · Esc close",
            cols,
            bdr,
        );
        if self.repo.branches.is_empty() {
            self.push_modal_row(
                bdr,
                inner,
                ScreenLine {
                    text: " \x1b[2m(loading branches…)\x1b[0m".to_string(),
                    ..Default::default()
                },
            );
        } else {
            let mut shown_remote_hdr = false;
            for (i, b) in self.repo.branches.iter().enumerate() {
                if b.is_remote && !shown_remote_hdr {
                    shown_remote_hdr = true;
                    let ghdr = "── Remote Branches ";
                    let fill = inner.saturating_sub(v_len(ghdr)).max(1);
                    self.screen_lines.push(ScreenLine {
                        text: format!(
                            "{}│{} {}{}{}{} {}│{}",
                            bdr,
                            RESET,
                            self.theme.accent_fg,
                            ghdr,
                            "─".repeat(fill),
                            RESET,
                            bdr,
                            RESET
                        ),
                        ..Default::default()
                    });
                }

                let icon = if b.is_current {
                    "\x1b[1;38;2;19;161;14m@\x1b[0m"
                } else if b.is_remote {
                    "\x1b[38;2;59;120;255m◇\x1b[0m"
                } else {
                    "◯"
                };
                let name_styled = if b.is_current {
                    format!("\x1b[48;2;19;161;14;38;2;12;12;12;1m {} \x1b[0m", b.name)
                } else if b.is_remote {
                    format!("\x1b[38;2;59;120;255m{}\x1b[0m", b.name)
                } else {
                    format!("\x1b[1;38;2;59;120;255m{}\x1b[0m", b.name)
                };
                let track_part = if b.track.is_empty() {
                    String::new()
                } else {
                    format!(" \x1b[33m[{}]\x1b[0m", b.track)
                };
                let pr_part = self
                    .repo
                    .pr_by_branch
                    .get(&b.name)
                    .map(|pr| format!(" {}", crate::dag::format_pr_badges(pr)))
                    .unwrap_or_default();

                let mut line = ScreenLine {
                    text: format!(
                        " {} {} \x1b[33m{}\x1b[0m{}{} {} \x1b[2m{}\x1b[0m",
                        icon, name_styled, b.short_hash, track_part, pr_part, b.subject, b.rel_date
                    ),
                    selectable_key: format!("branch:{}", i),
                    action: "branch_item".to_string(),
                    target: b.name.clone(),
                    secondary: if b.is_remote {
                        "remote".to_string()
                    } else {
                        "local".to_string()
                    },
                };
                format_modal_row(bdr, inner, &mut line);
                self.screen_lines.push(line);
            }
        }
        self.push_modal_footer(cols, bdr);
    }

    fn build_logs_overlay(&mut self, cols: usize) {
        let bdr = self.theme.modal_border_fg;
        let inner = cols.saturating_sub(4).max(16);
        self.push_modal_header(
            "Interaction Logs",
            &format!("L copy log path · Esc close · {}", self.log_file_path),
            cols,
            bdr,
        );
        let logs = logger::recent_logs();
        if logs.is_empty() {
            self.push_modal_row(
                bdr,
                inner,
                ScreenLine {
                    text: " \x1b[2m(no commands logged yet)\x1b[0m".to_string(),
                    ..Default::default()
                },
            );
        } else {
            for (i, rec) in logs.iter().rev().enumerate() {
                let col = if rec.is_error {
                    "\x1b[1;31m"
                } else {
                    "\x1b[32m"
                };
                self.push_modal_row(
                    bdr,
                    inner,
                    ScreenLine {
                        text: format!(
                            " \x1b[2m{}\x1b[0m {}[{:<7}]\x1b[0m {}",
                            rec.timestamp, col, rec.tag, rec.message
                        ),
                        selectable_key: format!("log:{}", i),
                        ..Default::default()
                    },
                );
            }
        }
        self.push_modal_footer(cols, bdr);
    }
}

fn format_modal_row(bdr: &str, inner: usize, line: &mut ScreenLine) {
    let trimmed = truncate_ansi_ellipsis(&line.text, inner);
    let pad = inner.saturating_sub(v_len(&trimmed));
    line.text = format!(
        "{}│{} {}{} {}│{}",
        bdr,
        RESET,
        trimmed,
        " ".repeat(pad),
        bdr,
        RESET
    );
}

fn yn(b: bool) -> String {
    if b {
        "On".to_string()
    } else {
        "Off".to_string()
    }
}
