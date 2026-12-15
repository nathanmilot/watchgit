//! Synchronized frame diffing (?2026h/?2026l), row-level repainting,
//! responsive clickable bottom bar, and inline prompt bars.

use std::fmt::Write as _;
use std::io::Write;

use super::{FooterHitbox, Overlay, PromptMode, TuiApp};
use crate::ansi::{
    apply_selection_bg_themed, highlight_search_matches, truncate_ansi, v_len, RESET,
};
use crate::logger;

impl TuiApp {
    pub fn invalidate_render_cache(&mut self) {
        self.last_rendered_lines.clear();
        self.last_rendered_cols = 0;
        self.last_rendered_rows = 0;
    }

    pub fn build_bottom_strip_lines(
        &mut self,
        cols: usize,
        total_lines: usize,
        body_rows: usize,
    ) -> Vec<String> {
        self.footer_hitboxes.clear();
        let t = self.theme;
        let fbg = format!("\x1b[{}m", t.footer_bg_param);

        // Inline prompt bars temporarily replace the footer
        match &self.prompt {
            PromptMode::CtrlX => {
                let s = format!(
                    "{}\x1b[1;33m C-x:\x1b[0m{} [c]ommit [a]mend [b]ranch [e]checkout [r]ebase [k]discard [p]ush [f]etch [l]pull [S]tash [P]op [z]undo [o]open [O]reflog [,]settings [?]palette ",
                    fbg, fbg
                );
                let pad = cols.saturating_sub(v_len(&s));
                return vec![format!("{}{}{}{}", s, fbg, " ".repeat(pad), RESET)];
            }
            PromptMode::JumpNext | PromptMode::JumpPrev => {
                let dir = if matches!(self.prompt, PromptMode::JumpNext) {
                    "]"
                } else {
                    "["
                };
                let s = format!(
                    "{}\x1b[1;36m {} jump:\x1b[0m{} [f]ile  [d]iff hunk  [c]onflict  (Esc cancel) ",
                    fbg, dir, fbg
                );
                let pad = cols.saturating_sub(v_len(&s));
                return vec![format!("{}{}{}{}", s, fbg, " ".repeat(pad), RESET)];
            }
            PromptMode::Confirm { label, .. } => {
                let s = format!("{}\x1b[1;33m {} [y/N]: \x1b[0m{}", fbg, label, fbg);
                let pad = cols.saturating_sub(v_len(&s));
                return vec![format!("{}{}{}{}", s, fbg, " ".repeat(pad), RESET)];
            }
            PromptMode::Input { label, buffer, .. } => {
                let s = format!(
                    "{}\x1b[1;36m {}: \x1b[0m{}\x1b[38;5;255m{}█\x1b[0m{}",
                    fbg, label, fbg, buffer, fbg
                );
                let pad = cols.saturating_sub(v_len(&s));
                return vec![format!("{}{}{}{}", s, fbg, " ".repeat(pad), RESET)];
            }
            PromptMode::None => {}
        }

        // Standard responsive clickable footer bar
        let mut left = String::new();
        let mut col = 0usize;

        let push_raw = |buf: &mut String, cur_col: &mut usize, s: &str| {
            buf.push_str(s);
            *cur_col += v_len(s);
        };

        let push_btn = |buf: &mut String,
                        cur_col: &mut usize,
                        hitboxes: &mut Vec<FooterHitbox>,
                        label: &str,
                        active: bool,
                        action: &str| {
            let start = *cur_col;
            let brk = if active {
                t.footer_bracket_fg
            } else {
                t.footer_inactive_bracket_fg
            };
            let fg = if active {
                t.footer_active_fg
            } else {
                t.footer_btn_fg
            };
            let seg = format!(
                "{}{}[{}{}{}{}{}]{}",
                fbg, brk, fg, label, RESET, fbg, brk, RESET
            );
            buf.push_str(&seg);
            let w = v_len(&seg);
            *cur_col += w;
            hitboxes.push(FooterHitbox {
                col_start: start,
                col_end: *cur_col,
                action: action.to_string(),
            });
            buf.push_str(&fbg);
            buf.push(' ');
            *cur_col += 1;
        };

        // Workspace name chip
        let ws = format!(
            "{}\x1b[{}m {} {}",
            fbg, t.workspace_fg_param, self.repo.workspace_name, fbg
        );
        push_raw(&mut left, &mut col, &ws);

        push_btn(
            &mut left,
            &mut col,
            &mut self.footer_hitboxes,
            "↻",
            false,
            "refresh",
        );
        push_btn(
            &mut left,
            &mut col,
            &mut self.footer_hitboxes,
            &format!("Act:{}", self.enter_action.label()),
            true,
            "cycle_enter",
        );

        if cols >= 74 {
            let p_lbl = if self.repo.show_full_paths {
                "Full"
            } else {
                "Short"
            };
            push_btn(
                &mut left,
                &mut col,
                &mut self.footer_hitboxes,
                p_lbl,
                self.repo.show_full_paths,
                "toggle_paths",
            );
        }
        if cols >= 90 {
            let f_lbl = if self.repo.collapse_stacks {
                "Unfold"
            } else {
                "Fold"
            };
            push_btn(
                &mut left,
                &mut col,
                &mut self.footer_hitboxes,
                f_lbl,
                self.repo.collapse_stacks,
                "toggle_fold",
            );
            push_btn(
                &mut left,
                &mut col,
                &mut self.footer_hitboxes,
                "+15",
                false,
                "more_commits",
            );
        }
        if cols >= 104 {
            let errs = logger::error_count();
            let l_lbl = if errs > 0 { "✗ Logs" } else { "Logs" };
            push_btn(
                &mut left,
                &mut col,
                &mut self.footer_hitboxes,
                l_lbl,
                errs > 0,
                "open_logs",
            );
        }
        if cols >= 62 {
            push_btn(
                &mut left,
                &mut col,
                &mut self.footer_hitboxes,
                "?",
                self.overlay == Overlay::Help,
                "open_help",
            );
            push_btn(
                &mut left,
                &mut col,
                &mut self.footer_hitboxes,
                ",",
                self.overlay == Overlay::Settings,
                "open_settings",
            );
        }
        if !self.filter_query.is_empty() {
            push_btn(
                &mut left,
                &mut col,
                &mut self.footer_hitboxes,
                &format!("Filter:{}", self.filter_query),
                true,
                "clear_filter",
            );
        }

        // Right-aligned section toggles
        let compact_sec = cols < 96;
        let s1 = *self.section_collapsed.get("status").unwrap_or(&false);
        let s2 = *self.section_collapsed.get("diff").unwrap_or(&false);
        let s3 = *self.section_collapsed.get("log").unwrap_or(&false);

        let sec_defs = [
            ("sec1", if compact_sec { "1" } else { "1:Status" }, !s1),
            ("sec2", if compact_sec { "2" } else { "2:Diff" }, !s2),
            ("sec3", if compact_sec { "3" } else { "3:Log" }, !s3),
        ];

        let mut right = String::new();
        let mut right_specs: Vec<(usize, usize, String)> = Vec::new();
        let mut rcol = 0usize;
        for (act, lbl, open) in sec_defs {
            let arrow = if open { "▾" } else { "▸" };
            let brk = if open {
                t.footer_bracket_fg
            } else {
                t.footer_inactive_bracket_fg
            };
            let fg = if open {
                t.footer_active_fg
            } else {
                t.footer_inactive_btn_fg
            };
            let seg = format!(
                "{}{}[{}{}{}{}{}{}]{} ",
                fbg, brk, fg, lbl, arrow, RESET, fbg, brk, RESET
            );
            let w = v_len(&seg);
            right_specs.push((rcol, rcol + w.saturating_sub(1), act.to_string()));
            right.push_str(&seg);
            rcol += w;
        }

        // Center toast or viewport range
        let center_text = if !self.toast_msg.is_empty() {
            let tc = if self.toast_is_err {
                "\x1b[1;31m"
            } else {
                "\x1b[1;32m"
            };
            format!("{}{}{}{}", fbg, tc, self.toast_msg, fbg)
        } else {
            let top = if total_lines == 0 {
                0
            } else {
                self.scroll_offset + 1
            };
            let bot = (self.scroll_offset + body_rows).min(total_lines);
            format!(
                "{}{}{}-{}/{}{}",
                fbg, t.footer_muted_fg, top, bot, total_lines, fbg
            )
        };

        let left_w = v_len(&left);
        let right_w = v_len(&right);
        let center_w = v_len(&center_text);

        let mut line = String::with_capacity(cols + 128);
        line.push_str(&left);
        if left_w + center_w + right_w + 2 <= cols {
            let avail = cols - left_w - right_w;
            let pad_l = avail.saturating_sub(center_w) / 2;
            let pad_r = avail.saturating_sub(center_w + pad_l);
            line.push_str(&fbg);
            line.push_str(&" ".repeat(pad_l));
            line.push_str(&center_text);
            line.push_str(&fbg);
            line.push_str(&" ".repeat(pad_r));
            let right_start = cols.saturating_sub(right_w);
            for (rs, re, act) in right_specs {
                self.footer_hitboxes.push(FooterHitbox {
                    col_start: right_start + rs,
                    col_end: right_start + re,
                    action: act,
                });
            }
            line.push_str(&right);
        } else if left_w + right_w < cols {
            let pad = cols - left_w - right_w;
            line.push_str(&fbg);
            line.push_str(&" ".repeat(pad));
            let right_start = cols.saturating_sub(right_w);
            for (rs, re, act) in right_specs {
                self.footer_hitboxes.push(FooterHitbox {
                    col_start: right_start + rs,
                    col_end: right_start + re,
                    action: act,
                });
            }
            line.push_str(&right);
        } else {
            let pad = cols.saturating_sub(left_w);
            line.push_str(&fbg);
            line.push_str(&" ".repeat(pad));
        }
        line.push_str(RESET);
        vec![line]
    }

    pub fn render_frame_diff(&mut self, cols: usize, rows: usize) -> String {
        if self.doc_dirty || cols != self.cached_doc_cols {
            self.build_document(cols);
            self.cached_doc_cols = cols;
            self.doc_dirty = false;
        }

        let total = self.screen_lines.len();
        let est_body_rows = rows.saturating_sub(1).max(1);
        let max_scroll = total.saturating_sub(est_body_rows);
        if self.scroll_offset > max_scroll {
            self.scroll_offset = max_scroll;
        }
        let bottom_lines = self.build_bottom_strip_lines(cols, total, est_body_rows);
        let footer_rows = bottom_lines.len();
        let body_rows = rows.saturating_sub(footer_rows).max(1);

        let max_scroll = total.saturating_sub(body_rows);
        if self.scroll_offset > max_scroll {
            self.scroll_offset = max_scroll;
        }

        let visible = if self.scroll_offset < total {
            let end = total.min(self.scroll_offset + body_rows);
            &self.screen_lines[self.scroll_offset..end]
        } else {
            &[]
        };

        let active_query = if self.overlay == Overlay::Help {
            self.help_search_query.clone()
        } else {
            self.search_query.clone()
        };

        let mut seen_selected = false;
        let total_rows = body_rows + footer_rows;
        let mut next_lines = Vec::with_capacity(total_rows);

        for idx in 0..body_rows {
            if idx < visible.len() {
                let sline = &visible[idx];
                let is_sel = !self.selected_key.is_empty()
                    && sline.selectable_key == self.selected_key
                    && !seen_selected;
                let base = if !active_query.is_empty() && !sline.selectable_key.is_empty() {
                    highlight_search_matches(&sline.text, &active_query)
                } else {
                    sline.text.clone()
                };
                let rendered = if is_sel {
                    seen_selected = true;
                    apply_selection_bg_themed(&base, cols, &self.theme)
                } else {
                    base
                };
                next_lines.push(truncate_ansi(&rendered, cols));
            } else {
                next_lines.push(String::new());
            }
        }

        for bline in &bottom_lines {
            next_lines.push(truncate_ansi(bline, cols));
        }

        let need_full_repaint = cols != self.last_rendered_cols
            || rows != self.last_rendered_rows
            || self.last_rendered_lines.len() != next_lines.len();

        let buf = if need_full_repaint {
            let mut buf = String::with_capacity(cols * rows + 256);
            buf.push_str("\x1b[?2026h\x1b[H");
            for (idx, line) in next_lines.iter().enumerate() {
                buf.push_str(line);
                if idx + 1 < total_rows {
                    buf.push_str("\x1b[0m\x1b[K\r\n");
                } else {
                    buf.push_str("\x1b[0m\x1b[K\x1b[?2026l");
                }
            }
            buf
        } else {
            let changed: Vec<usize> = (0..total_rows)
                .filter(|&i| next_lines[i] != self.last_rendered_lines[i])
                .collect();
            if changed.is_empty() {
                self.needs_redraw = false;
                return String::new();
            }
            let mut buf = String::with_capacity(changed.len() * (cols + 24) + 32);
            buf.push_str("\x1b[?2026h");
            for idx in changed {
                let _ = write!(buf, "\x1b[{};1H{}\x1b[0m\x1b[K", idx + 1, next_lines[idx]);
            }
            buf.push_str("\x1b[?2026l");
            buf
        };

        self.last_rendered_lines = next_lines;
        self.last_rendered_cols = cols;
        self.last_rendered_rows = rows;
        self.needs_redraw = false;
        buf
    }

    pub fn render_frame(&mut self) {
        let (cols, rows) = crate::sys::get_terminal_size();
        let cols = self.fixed_cols.unwrap_or(cols);
        let rows = self.fixed_rows.unwrap_or(rows);
        let buf = self.render_frame_diff(cols, rows);
        if !buf.is_empty() {
            let mut stdout = std::io::stdout();
            let _ = stdout.write_all(buf.as_bytes());
            let _ = stdout.flush();
        }
    }

    pub fn render_once_plain(&mut self) -> String {
        let (cols, _) = crate::sys::get_terminal_size();
        let cols = self.fixed_cols.unwrap_or(cols);
        self.build_document(cols);
        self.screen_lines
            .iter()
            .map(|s| truncate_ansi(&s.text, cols))
            .collect::<Vec<_>>()
            .join("\n")
    }
}
