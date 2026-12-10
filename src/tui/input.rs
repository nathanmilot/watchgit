//! Keyboard, C-x chord, SGR mouse (?1000h+?1006h), and DECSET 1004 FocusIn/FocusOut handler.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use super::{now_unix_secs, InputKind, Overlay, PromptMode, TuiApp};
use crate::sys::copy_to_clipboard;
use crate::theme::Theme;

impl TuiApp {
    pub fn handle_key_sequence(&mut self, seq: &str) {
        self.mark_activity();
        let bytes = seq.as_bytes();
        let mut i = 0;

        while i < bytes.len() && self.running {
            // Focus events: \x1b[I (FocusIn) and \x1b[O (FocusOut)
            if i + 2 < bytes.len() && bytes[i] == 0x1b && bytes[i + 1] == b'[' {
                if bytes[i + 2] == b'I' {
                    self.terminal_focused.store(true, Ordering::SeqCst);
                    self.last_focus_change_secs
                        .store(now_unix_secs(), Ordering::SeqCst);
                    if self.last_refresh_instant.elapsed() >= Duration::from_secs(10) {
                        self.spawn_refresh(None);
                        self.spawn_gh_pr_fetch();
                    }
                    i += 3;
                    continue;
                }
                if bytes[i + 2] == b'O' {
                    self.terminal_focused.store(false, Ordering::SeqCst);
                    self.last_focus_change_secs
                        .store(now_unix_secs(), Ordering::SeqCst);
                    i += 3;
                    continue;
                }
                // SGR Mouse: \x1b[<btn;col;rowM or m
                if i + 3 < bytes.len() && bytes[i + 2] == b'<' {
                    let rest = &seq[i + 3..];
                    if let Some(end_rel) = rest.find(['M', 'm']) {
                        let is_press = rest.as_bytes()[end_rel] == b'M';
                        let body = &rest[..end_rel];
                        if body.bytes().all(|b| b.is_ascii_digit() || b == b';') {
                            self.handle_sgr_mouse(body, is_press);
                            i += 3 + end_rel + 1;
                            continue;
                        }
                    }
                }
                // CSI Navigation keys
                if let Some((key, consumed)) = parse_csi_key(&seq[i..]) {
                    self.handle_named_key(key);
                    i += consumed;
                    continue;
                }
                // Consume unrecognized CSI sequences instead of falling through to handle_char
                if let Some(next) = crate::ansi::skip_ansi_escape(bytes, i) {
                    i = next;
                    continue;
                }
            }
            // Consume SS3 sequences (e.g. \x1bOP..S / \x1bOA..D) instead of leaking `O`
            if i + 1 < bytes.len() && bytes[i] == 0x1b && bytes[i + 1] == b'O' {
                i = (i + 3).min(bytes.len());
                continue;
            }

            // Single byte / UTF-8 character
            let ch = seq[i..].chars().next().unwrap();
            i += ch.len_utf8();
            self.handle_char(ch);
        }
    }

    fn handle_sgr_mouse(&mut self, body: &str, is_press: bool) {
        if !is_press {
            return;
        }
        let parts: Vec<&str> = body.split(';').collect();
        if parts.len() != 3 {
            return;
        }
        let btn: u32 = parts[0].parse().unwrap_or(99);
        let col: usize = parts[1].parse::<usize>().unwrap_or(1).saturating_sub(1);
        let row: usize = parts[2].parse::<usize>().unwrap_or(1).saturating_sub(1);

        let (_, rows) = crate::sys::get_terminal_size();
        let rows = self.fixed_rows.unwrap_or(rows);
        let body_rows = rows.saturating_sub(1).max(1);
        let max_scroll = self.screen_lines.len().saturating_sub(body_rows);

        // Wheel up (64) / down (65)
        if btn == 64 {
            self.scroll_offset = self.scroll_offset.saturating_sub(3);
            self.needs_redraw = true;
            return;
        }
        if btn == 65 {
            self.scroll_offset = self.scroll_offset.saturating_add(3).min(max_scroll);
            self.needs_redraw = true;
            return;
        }

        // Only handle left click (btn == 0); ignore right/middle so native terminal selection works
        if btn != 0 {
            return;
        }

        let footer_row = rows.saturating_sub(1);

        if row >= footer_row {
            // Check clickable footer hitboxes
            let hit = self
                .footer_hitboxes
                .iter()
                .find(|h| col >= h.col_start && col < h.col_end)
                .map(|h| h.action.clone());
            if let Some(act) = hit {
                self.handle_footer_click(&act);
            }
            return;
        }

        // Body click
        let doc_idx = self.scroll_offset + row;
        if doc_idx >= self.screen_lines.len() {
            return;
        }

        let is_double = self.last_click_row == Some(doc_idx)
            && self
                .last_click_time
                .map(|t| t.elapsed() <= Duration::from_millis(400))
                .unwrap_or(false);
        self.last_click_row = Some(doc_idx);
        self.last_click_time = Some(Instant::now());

        let line = self.screen_lines[doc_idx].clone();
        if self.overlay == Overlay::None {
            if let Some((start, end)) = crate::dag::ref_toggle_span(&line.text) {
                if col >= start && col < end {
                    self.toggle_refs_at(&line);
                    return;
                }
            }
        }
        if line.action == "refs_cont" {
            self.selected_key = format!("stack:{}", line.target);
            self.needs_redraw = true;
            return;
        }
        if line.action == "toggle_paths" {
            self.repo.show_full_paths = !self.repo.show_full_paths;
            self.doc_dirty = true;
            self.needs_redraw = true;
            return;
        }

        if line.action == "commit_body" && !line.target.is_empty() {
            self.selected_key = format!("commit:{}", line.target);
            self.needs_redraw = true;
            if is_double && self.overlay == Overlay::None {
                self.toggle_selected_item();
            }
            return;
        }

        if !line.selectable_key.is_empty() {
            self.selected_key = line.selectable_key.clone();
            self.needs_redraw = true;
            if is_double {
                match self.overlay {
                    Overlay::None => self.toggle_selected_item(),
                    Overlay::Palette => {
                        if line.action == "palette_item" {
                            self.run_palette_action(&line.target);
                        }
                    }
                    Overlay::Settings => {
                        if line.action == "setting_item" {
                            self.adjust_setting(&line.target, true);
                        }
                    }
                    Overlay::Reflog => {
                        if line.action == "reflog_item" {
                            self.safe_checkout(&line.target, false);
                        }
                    }
                    Overlay::Branches => {
                        if line.action == "branch_item" {
                            self.checkout_branch_item(&line.target, line.secondary == "remote");
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// Show all ref blocks of the clicked commit row, or fold them back to the capped list.
    fn toggle_refs_at(&mut self, line: &super::ScreenLine) {
        let hash = match line.action.as_str() {
            "toggle_stack" | "refs_cont" => line.secondary.clone(),
            _ => line.target.clone(),
        };
        if !self.repo.refs_expanded.remove(&hash) {
            self.repo.refs_expanded.insert(hash);
        }
        self.doc_dirty = true;
        self.needs_redraw = true;
    }

    fn handle_footer_click(&mut self, action: &str) {
        match action {
            "refresh" => {
                self.spawn_refresh(Some("Refreshed".into()));
                self.spawn_gh_pr_fetch();
            }
            "cycle_enter" => {
                self.enter_action = self.enter_action.next();
                self.save_config();
                self.show_toast(format!("Enter -> {}", self.enter_action.label()), false);
            }
            "toggle_paths" => {
                self.repo.show_full_paths = !self.repo.show_full_paths;
                self.doc_dirty = true;
                self.needs_redraw = true;
            }
            "toggle_fold" => {
                self.repo.collapse_stacks = !self.repo.collapse_stacks;
                self.repo.unfolded_commits.clear();
                self.repo.folded_spans.clear();
                self.doc_dirty = true;
                self.needs_redraw = true;
            }
            "more_commits" => {
                self.repo.log_limit = (self.repo.log_limit + 15).min(500);
                self.sync_shared_state();
                self.spawn_refresh(Some(format!("Log limit: {}", self.repo.log_limit)));
            }
            "open_logs" => {
                self.overlay = if self.overlay == Overlay::Logs {
                    Overlay::None
                } else {
                    Overlay::Logs
                };
                self.doc_dirty = true;
                self.needs_redraw = true;
            }
            "open_help" => {
                self.overlay = if self.overlay == Overlay::Help {
                    Overlay::None
                } else {
                    Overlay::Help
                };
                self.doc_dirty = true;
                self.needs_redraw = true;
            }
            "open_settings" => {
                self.overlay = if self.overlay == Overlay::Settings {
                    Overlay::None
                } else {
                    Overlay::Settings
                };
                self.doc_dirty = true;
                self.needs_redraw = true;
            }
            "clear_filter" => {
                self.filter_query.clear();
                self.doc_dirty = true;
                self.needs_redraw = true;
            }
            "sec1" => self.toggle_section("status"),
            "sec2" => self.toggle_section("diff"),
            "sec3" => self.toggle_section("log"),
            _ => {}
        }
    }

    fn toggle_section(&mut self, sec: &str) {
        let cur = *self.section_collapsed.get(sec).unwrap_or(&false);
        self.section_collapsed.insert(sec.to_string(), !cur);
        self.doc_dirty = true;
        self.needs_redraw = true;
    }

    fn handle_named_key(&mut self, key: &str) {
        if matches!(self.prompt, PromptMode::Input { .. }) {
            return;
        }
        match key {
            "Up" => self.move_selection(-1),
            "Down" => self.move_selection(1),
            "PgUp" => self.move_selection(-12),
            "PgDn" => self.move_selection(12),
            "Home" => {
                self.scroll_offset = 0;
                self.move_selection(-9999);
            }
            "End" => self.move_selection(9999),
            "Right" => {
                if self.overlay == Overlay::Settings {
                    if let Some(line) = self.selected_line().cloned() {
                        if line.action == "setting_item" {
                            self.adjust_setting(&line.target, true);
                        }
                    }
                } else if self.overlay == Overlay::None {
                    self.expand_or_unfold_selected();
                }
            }
            "Left" => {
                if self.overlay == Overlay::Settings {
                    if let Some(line) = self.selected_line().cloned() {
                        if line.action == "setting_item" {
                            self.adjust_setting(&line.target, false);
                        }
                    }
                } else if self.overlay == Overlay::None {
                    self.collapse_or_fold_selected();
                }
            }
            _ => {}
        }
    }

    fn handle_char(&mut self, ch: char) {
        // Ctrl-C always exits cleanly
        if ch == '\x03' {
            self.running = false;
            return;
        }

        // 1. Active prompt modes intercept input first
        match self.prompt.clone() {
            PromptMode::Input {
                kind,
                label,
                mut buffer,
            } => {
                match ch {
                    '\x1b' => {
                        self.prompt = PromptMode::None;
                        self.needs_redraw = true;
                    }
                    '\r' | '\n' => {
                        self.prompt = PromptMode::None;
                        self.submit_text_input(kind, buffer);
                    }
                    '\x7f' | '\x08' => {
                        buffer.pop();
                        self.prompt = PromptMode::Input {
                            kind,
                            label,
                            buffer,
                        };
                        self.needs_redraw = true;
                    }
                    '\x15' => {
                        buffer.clear();
                        self.prompt = PromptMode::Input {
                            kind,
                            label,
                            buffer,
                        };
                        self.needs_redraw = true;
                    }
                    c if !c.is_control() => {
                        buffer.push(c);
                        self.prompt = PromptMode::Input {
                            kind,
                            label,
                            buffer,
                        };
                        self.needs_redraw = true;
                    }
                    _ => {}
                }
                return;
            }
            PromptMode::Confirm {
                action_id, target, ..
            } => {
                self.prompt = PromptMode::None;
                self.needs_redraw = true;
                if ch == 'y' || ch == 'Y' {
                    self.run_confirm_action(&action_id, &target);
                } else {
                    self.show_toast("Cancelled", false);
                }
                return;
            }
            PromptMode::CtrlX => {
                self.prompt = PromptMode::None;
                self.needs_redraw = true;
                match ch {
                    'c' => self.run_palette_action("commit"),
                    'a' => self.run_palette_action("amend"),
                    'b' => self.run_palette_action("new_branch"),
                    'e' => self.run_palette_action("checkout"),
                    'r' => self.run_palette_action("rebase"),
                    'k' => self.run_palette_action("discard_file"),
                    'p' => self.run_palette_action("push"),
                    'f' => self.run_palette_action("fetch"),
                    'l' => self.run_palette_action("pull_rebase"),
                    'S' => self.run_palette_action("stash_push"),
                    'P' => self.run_palette_action("stash_pop"),
                    'z' => self.run_palette_action("undo_commit"),
                    'o' => self.open_selected_in_tmux(),
                    'O' => self.run_palette_action("reflog"),
                    ',' => {
                        self.overlay = Overlay::Settings;
                        self.doc_dirty = true;
                    }
                    '?' => {
                        self.overlay = Overlay::Palette;
                        self.doc_dirty = true;
                    }
                    _ => {}
                }
                return;
            }
            PromptMode::JumpNext => {
                self.prompt = PromptMode::None;
                self.jump_kind(ch, true);
                return;
            }
            PromptMode::JumpPrev => {
                self.prompt = PromptMode::None;
                self.jump_kind(ch, false);
                return;
            }
            PromptMode::None => {}
        }

        // 2. Active overlay keys
        if self.overlay != Overlay::None {
            match ch {
                '\x1b' | 'q' => {
                    if self.overlay == Overlay::Help && !self.help_search_query.is_empty() {
                        self.help_search_query.clear();
                    } else {
                        self.overlay = Overlay::None;
                    }
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                }
                'j' => self.move_selection(1),
                'k' => self.move_selection(-1),
                'g' => self.move_selection(-9999),
                'G' => self.move_selection(9999),
                '\x04' => self.move_selection(12),
                '\x15' => self.move_selection(-12),
                '\r' | '\n' | ' ' => match self.overlay {
                    Overlay::Palette => {
                        if let Some(line) = self.selected_line().cloned() {
                            if line.action == "palette_item" {
                                self.run_palette_action(&line.target);
                            }
                        }
                    }
                    Overlay::Settings => {
                        if let Some(line) = self.selected_line().cloned() {
                            if line.action == "setting_item" {
                                self.adjust_setting(&line.target, true);
                            }
                        }
                    }
                    Overlay::Reflog => {
                        if let Some(line) = self.selected_line().cloned() {
                            if line.action == "reflog_item" {
                                self.safe_checkout(&line.target, false);
                            }
                        }
                    }
                    Overlay::Branches => {
                        if let Some(line) = self.selected_line().cloned() {
                            if line.action == "branch_item" {
                                self.checkout_branch_item(&line.target, line.secondary == "remote");
                            }
                        }
                    }
                    _ => {}
                },
                'b' if self.overlay == Overlay::Palette => self.run_palette_action("branches"),
                'n' if self.overlay == Overlay::Branches => self.run_palette_action("new_branch"),
                'd' if self.overlay == Overlay::Branches => {
                    if let Some(line) = self.selected_line().cloned() {
                        if line.action == "branch_item" {
                            if line.secondary == "remote" {
                                self.show_toast("Select a local branch to delete", false);
                            } else {
                                self.overlay = Overlay::None;
                                self.doc_dirty = true;
                                self.prompt = PromptMode::Confirm {
                                    label: format!("Delete local branch {}", line.target),
                                    action_id: "delete_branch".into(),
                                    target: line.target,
                                };
                            }
                        }
                    }
                }
                'y' if self.overlay == Overlay::Branches => {
                    if let Some(line) = self.selected_line().cloned() {
                        if line.action == "branch_item" {
                            copy_to_clipboard(&line.target);
                            self.show_toast(format!("Copied branch: {}", line.target), false);
                        }
                    }
                }
                'R' if self.overlay == Overlay::Settings => self.reset_settings_defaults(),
                'r' if self.overlay == Overlay::Reflog => {
                    if let Some(line) = self.selected_line().cloned() {
                        if line.action == "reflog_item" {
                            self.overlay = Overlay::None;
                            self.doc_dirty = true;
                            self.prompt = PromptMode::Confirm {
                                label: format!(
                                    "Soft-reset to {} ({})",
                                    line.secondary, line.target
                                ),
                                action_id: "reflog_reset".into(),
                                target: line.target,
                            };
                        }
                    }
                }
                'y' if self.overlay == Overlay::Reflog => {
                    if let Some(line) = self.selected_line().cloned() {
                        if line.action == "reflog_item" {
                            copy_to_clipboard(&line.target);
                            self.show_toast(format!("Copied {}", line.target), false);
                        }
                    }
                }
                'L' if self.overlay == Overlay::Logs => {
                    let p = self.log_file_path.clone();
                    copy_to_clipboard(&p);
                    self.show_toast(format!("Copied {}", p), false);
                }
                '/' if self.overlay == Overlay::Help => {
                    self.prompt = PromptMode::Input {
                        kind: InputKind::HelpSearch,
                        label: "Help search".into(),
                        buffer: self.help_search_query.clone(),
                    };
                    self.needs_redraw = true;
                }
                'n' if self.overlay == Overlay::Help => self.jump_search(true),
                'N' if self.overlay == Overlay::Help => self.jump_search(false),
                '?' if self.overlay == Overlay::Help => {
                    self.overlay = Overlay::None;
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                }
                ',' if self.overlay == Overlay::Settings => {
                    self.overlay = Overlay::None;
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                }
                _ => {}
            }
            return;
        }

        // 3. Normal mode keys
        match ch {
            'q' => self.running = false,
            '\x1b' => {
                if !self.filter_query.is_empty() || !self.search_query.is_empty() {
                    self.filter_query.clear();
                    self.search_query.clear();
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                }
            }
            '\x18' => {
                // Ctrl-X chord prefix
                self.prompt = PromptMode::CtrlX;
                self.needs_redraw = true;
            }
            'j' => self.move_selection(1),
            'k' => self.move_selection(-1),
            'g' => {
                self.scroll_offset = 0;
                self.move_selection(-9999);
            }
            'G' => self.move_selection(9999),
            '\x04' => self.move_selection(12),
            '\x15' => self.move_selection(-12),
            '\t' | ' ' | 'e' => self.toggle_selected_item(),
            '\r' | '\n' => self.execute_enter_action(),
            '1' => self.toggle_section("status"),
            '2' => self.toggle_section("diff"),
            '3' => self.toggle_section("log"),
            's' => self.stage_or_unstage_selected(Some(true)),
            'u' => self.stage_or_unstage_selected(Some(false)),
            'S' => self.run_palette_action("stage_all"),
            'U' => self.run_palette_action("unstage_all"),
            'd' => self.toggle_selected_item(),
            'D' => {
                // Toggle expand all working-copy diffs
                let any_closed = self.repo.wc_files.iter().any(|f| !f.expanded_in_diff);
                if any_closed {
                    self.section_collapsed.insert("diff".into(), false);
                    let to_load: Vec<(String, bool, bool, bool)> = self
                        .repo
                        .wc_files
                        .iter()
                        .map(|f| {
                            (
                                f.path.clone(),
                                f.is_staged(),
                                f.is_unstaged(),
                                f.is_untracked,
                            )
                        })
                        .collect();
                    for (p, st, un, ut) in to_load {
                        self.repo.expanded_diff_files.insert(p.clone());
                        self.spawn_wc_diff(p, st, un, ut);
                    }
                } else {
                    self.repo.expanded_diff_files.clear();
                    for f in &mut self.repo.wc_files {
                        f.expanded_in_diff = false;
                    }
                }
                self.doc_dirty = true;
                self.needs_redraw = true;
            }
            'c' => {
                self.repo.expanded_commits.clear();
                self.repo.expanded_diff_files.clear();
                for f in &mut self.repo.wc_files {
                    f.expanded_in_diff = false;
                }
                self.doc_dirty = true;
                self.needs_redraw = true;
            }
            'z' => {
                if let Some(line) = self.selected_line().cloned() {
                    if line.action == "toggle_stack" {
                        self.repo.folded_spans.remove(&line.target);
                        self.repo.folded_stacks.remove(&line.target);
                        self.repo.collapse_stacks = false;
                        self.selected_key = format!("commit:{}", line.secondary);
                    } else if line.action == "toggle_commit"
                        && !self.repo.folded_stacks.remove(&line.secondary)
                    {
                        self.fold_commit_run(&line.target);
                    }
                    self.doc_dirty = true;
                    self.needs_redraw = true;
                }
            }
            'Z' => {
                self.repo.collapse_stacks = !self.repo.collapse_stacks;
                self.repo.unfolded_commits.clear();
                self.repo.folded_spans.clear();
                self.doc_dirty = true;
                self.needs_redraw = true;
            }
            'p' => {
                self.repo.show_full_paths = !self.repo.show_full_paths;
                self.doc_dirty = true;
                self.needs_redraw = true;
            }
            'v' => self.cycle_view(),
            '+' | '=' => {
                self.repo.log_limit = (self.repo.log_limit + 15).min(500);
                self.sync_shared_state();
                self.spawn_refresh(Some(format!("Log limit: {}", self.repo.log_limit)));
            }
            '-' => {
                self.repo.log_limit = self.repo.log_limit.saturating_sub(15).max(5);
                self.sync_shared_state();
                self.spawn_refresh(Some(format!("Log limit: {}", self.repo.log_limit)));
            }
            'r' => {
                self.spawn_refresh(Some("Refreshed".into()));
                self.spawn_gh_pr_fetch();
            }
            'm' => {
                self.enter_action = self.enter_action.next();
                self.save_config();
                self.show_toast(format!("Enter -> {}", self.enter_action.label()), false);
            }
            'M' => {
                self.enter_action = self.enter_action.prev();
                self.save_config();
                self.show_toast(format!("Enter -> {}", self.enter_action.label()), false);
            }
            't' => {
                let next = Theme::next_name(self.theme.name);
                self.theme = Theme::from_name(next);
                self.save_config();
                self.doc_dirty = true;
                self.invalidate_render_cache();
                self.show_toast(format!("Theme: {}", self.theme.display_name), false);
            }
            'T' => {
                let prev = Theme::prev_name(self.theme.name);
                self.theme = Theme::from_name(prev);
                self.save_config();
                self.doc_dirty = true;
                self.invalidate_render_cache();
                self.show_toast(format!("Theme: {}", self.theme.display_name), false);
            }
            '/' => {
                self.prompt = PromptMode::Input {
                    kind: InputKind::Search,
                    label: "Search".into(),
                    buffer: self.search_query.clone(),
                };
                self.needs_redraw = true;
            }
            'F' => {
                self.prompt = PromptMode::Input {
                    kind: InputKind::Filter,
                    label: "Filter".into(),
                    buffer: self.filter_query.clone(),
                };
                self.needs_redraw = true;
            }
            'n' => self.jump_search(true),
            'N' => self.jump_search(false),
            ']' => {
                self.prompt = PromptMode::JumpNext;
                self.needs_redraw = true;
            }
            '[' => {
                self.prompt = PromptMode::JumpPrev;
                self.needs_redraw = true;
            }
            'C' => self.jump_kind('c', true),
            'a' => {
                self.overlay = Overlay::Palette;
                self.doc_dirty = true;
                self.needs_redraw = true;
            }
            ',' => {
                self.overlay = Overlay::Settings;
                self.doc_dirty = true;
                self.needs_redraw = true;
            }
            '?' | 'h' => {
                self.overlay = Overlay::Help;
                self.doc_dirty = true;
                self.needs_redraw = true;
            }
            'O' => {
                self.overlay = Overlay::Reflog;
                self.doc_dirty = true;
                self.needs_redraw = true;
                self.spawn_reflog_fetch();
            }
            'B' => {
                self.overlay = Overlay::Branches;
                self.doc_dirty = true;
                self.needs_redraw = true;
                self.spawn_branches_fetch();
            }
            'l' | '!' => {
                self.overlay = Overlay::Logs;
                self.doc_dirty = true;
                self.needs_redraw = true;
            }
            'L' => {
                let p = self.log_file_path.clone();
                copy_to_clipboard(&p);
                self.show_toast(format!("Copied {}", p), false);
            }
            'o' => self.open_selected_in_editor(),
            'w' => self.open_pr_in_browser(),
            'y' => self.copy_selected(false),
            'Y' => self.copy_selected(true),
            _ => {}
        }
    }
}

fn parse_csi_key(s: &str) -> Option<(&'static str, usize)> {
    if s.starts_with("\x1b[A") {
        return Some(("Up", 3));
    }
    if s.starts_with("\x1b[B") {
        return Some(("Down", 3));
    }
    if s.starts_with("\x1b[C") {
        return Some(("Right", 3));
    }
    if s.starts_with("\x1b[D") {
        return Some(("Left", 3));
    }
    if s.starts_with("\x1b[H") {
        return Some(("Home", 3));
    }
    if s.starts_with("\x1b[F") {
        return Some(("End", 3));
    }
    if s.starts_with("\x1b[1~") {
        return Some(("Home", 4));
    }
    if s.starts_with("\x1b[4~") {
        return Some(("End", 4));
    }
    if s.starts_with("\x1b[5~") {
        return Some(("PgUp", 4));
    }
    if s.starts_with("\x1b[6~") {
        return Some(("PgDn", 4));
    }
    None
}
