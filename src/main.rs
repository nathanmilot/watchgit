use std::io;
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, MouseButton, MouseEventKind},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use notify::{RecursiveMode, Watcher};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState, Wrap},
    Frame, Terminal,
};
use ratatui::prelude::CrosstermBackend;

// ── data source ──────────────────────────────────────────────────────────────

fn run_status() -> Vec<String> {
    Command::new("git")
        .args(["status", "--short", "--branch"])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(|line| {
                    if let Some(rest) = line.strip_prefix("## ") {
                        // "feat/foo...origin/feat/foo" → "Branch: feat/foo"
                        let branch = rest.split("...").next().unwrap_or(rest);
                        format!("Branch: {}", branch)
                    } else {
                        line.to_string()
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn run_gitsl() -> Vec<String> {
    // Run git log directly with --color=never so we can apply our own styling
    let primary = Command::new("git")
        .args(["symbolic-ref", "refs/remotes/origin/HEAD"])
        .output()
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .strip_prefix("refs/remotes/origin/")
                .map(String::from)
        })
        .unwrap_or_else(|| "main".to_string());

    // Find the oldest fork point for context-aware log range
    let oldest_fork = Command::new("sh")
        .arg("-c")
        .arg(&format!(
            "git log --pretty=format:%H --branches --tags --not {} 2>/dev/null | tail -n 1",
            primary
        ))
        .output()
        .ok()
        .and_then(|o| {
            let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if s.is_empty() { None } else { Some(s) }
        })
        .map(|hash| format!("{}^", hash))
        .unwrap_or_else(|| "HEAD".to_string());

    Command::new("git")
        .args([
            "log",
            "--oneline",
            "--graph",
            "--decorate",
            "--all",
            "--color=always",
            "-n500",
            &format!("{}^..", oldest_fork),
        ])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

fn run_show(hash: &str) -> Vec<String> {
    Command::new("git")
        .args(["show", "--color=always", "--stat", hash])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

fn extract_hash(line: &str) -> Option<String> {
    // Skip graph chars, find first hex run of 7+
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_hexdigit() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_hexdigit() { i += 1; }
            if i - start >= 7 {
                return Some(chars[start..i].iter().collect());
            }
        }
        i += 1;
    }
    None
}

// ── graph transformation ─────────────────────────────────────────────────────

const LANE_COLORS: [Color; 8] = [
    Color::Red, Color::Green, Color::Yellow, Color::Blue,
    Color::Magenta, Color::Cyan, Color::LightRed, Color::LightGreen,
];

fn is_simple_connector(raw: &str) -> bool {
    // Pure connector AND simple junction (max one |, has / or \)
    // Keep multi-branch verticals like "| |" for visual context
    if extract_hash(raw).is_some() {
        return false;
    }
    let bars = raw.chars().filter(|&c| c == '|').count();
    let has_junction = raw.chars().any(|c| c == '/' || c == '\\');
    bars <= 1 && has_junction
}

fn is_empty_jj(raw: &str) -> bool {
    // Line has a hash but no commit message after the graph prefix
    let prefix_end = raw.char_indices()
        .take_while(|(_, c)| matches!(c, '*' | '|' | '\\' | '/' | '-' | ' '))
        .last()
        .map(|(idx, c)| idx + c.len_utf8())
        .unwrap_or(0);
    let after = raw[prefix_end..].trim();
    !after.is_empty() && after.len() >= 7 && after.chars().all(|c| c.is_ascii_hexdigit())
}

fn transform_graph(raw: &str, prev_raw: Option<&str>, next_raw: Option<&str>) -> String {
    let prefix_len = raw
        .char_indices()
        .take_while(|(_, c)| matches!(c, '*' | '|' | '\\' | '/' | '-' | ' '))
        .count();

    let chars: Vec<char> = raw.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(prefix_len * 3);

    // Detect merge commits: * followed by 2+ spaces before message
    let is_merge =
        chars.get(0) == Some(&'*') && chars.get(1) == Some(&' ') && chars.get(2) == Some(&' ');

    // Detect fork point: commit preceded by |\ simple connector
    let is_fork = chars.get(0) == Some(&'*')
        && chars.get(1) == Some(&' ')
        && chars.get(2) != Some(&' ')
        && prev_raw.map(|p| is_simple_connector(p) && p.contains('\\')).unwrap_or(false);

    // Detect merge-back: commit preceded by |/ simple connector
    let is_join = chars.get(0) == Some(&'*')
        && chars.get(1) == Some(&' ')
        && chars.get(2) != Some(&' ')
        && next_raw.map(|n| is_simple_connector(n) && n.contains('/')).unwrap_or(false);

    if is_merge {
        // ● ┐ message — insert corner after commit dot
        out.push('\u{25cf}'); // ●
        out.push(' ');
        out.push('\u{2510}'); // ┐
        let byte_off = raw.char_indices().nth(2).map(|(idx, _)| idx).unwrap_or(0);
        let rest = &raw[byte_off..];
        let s: String = out.into_iter().collect();
        return s + rest;
    }

    if is_fork {
        // ● ┐ message — fork junction inline
        out.push('\u{25cf}'); // ●
        out.push(' ');
        out.push('\u{2510}'); // ┐
        let byte_off = raw.char_indices().nth(2).map(|(idx, _)| idx).unwrap_or(0);
        let rest = &raw[byte_off..];
        let s: String = out.into_iter().collect();
        return s + rest;
    }

    if is_join {
        // ● ┘ message — merge-back junction inline
        out.push('\u{25cf}'); // ●
        out.push(' ');
        out.push('\u{2518}'); // ┘
        let byte_off = raw.char_indices().nth(2).map(|(idx, _)| idx).unwrap_or(0);
        let rest = &raw[byte_off..];
        let s: String = out.into_iter().collect();
        return s + rest;
    }

    let next_prefix: Vec<char> = next_raw
        .map(|n| n.chars().take_while(|c| matches!(c, '*' | '|' | '\\' | '/' | '-' | ' ')).collect())
        .unwrap_or_default();
    let mut i = 0;

    while i < prefix_len {
        let c = chars[i];
        let next_c = next_prefix.get(i).copied();
        match c {
            '*' => out.push('\u{25cf}'), // ●
            '|' => {
                // ├ when same line has / or \ to the right
                let has_right_branch = chars[i + 1..prefix_len].iter().any(|&c| c == '/' || c == '\\');
                if has_right_branch {
                    out.push('\u{251c}'); // ├
                } else {
                    match next_c {
                        Some('\\') => out.push('\u{2524}'), // ┤
                        _ => out.push('\u{2502}'), // │
                    }
                }
            }
            '\\' => out.push('\u{2510}'), // ┐
            '/' => out.push('\u{2518}'), // ┘
            '-' => out.push('\u{2500}'), // ─
            ' ' => out.push(' '),
            _ => out.push(c),
        }
        i += 1;
    }

    // Pass 2: each ├ fills spaces rightward, inserts ─ if adjacent
    let out_len = out.len();
    let mut result = out.clone();

    let is_g = |c: char| -> bool {
        matches!(c, '\u{25cf}' | '\u{2502}' | '\u{251c}' | '\u{2524}' | '\u{2510}' | '\u{2518}' | '\u{2500}')
    };

    for idx in 0..out_len {
        if result[idx] != '\u{251c}' { continue; }
        let mut r = idx + 1;
        while r < result.len() && result[r] == ' ' { r += 1; }
        if r < result.len() && is_g(result[r]) {
            if r == idx + 1 {
                // Adjacent: insert ─
                result.insert(r, '\u{2500}');
            } else {
                // Fill spaces
                for j in (idx + 1)..r { result[j] = '\u{2500}'; }
            }
        }
    }

    let mut s: String = result.into_iter().collect();
    if prefix_len < chars.len() {
        let byte_off = raw.char_indices().nth(prefix_len).map(|(idx, _)| idx).unwrap_or(raw.len());
        s.push_str(&raw[byte_off..]);
    }
    s
}

// ── parse transformed line into styled spans ────────────────────────────────

fn trim_styled(line: &Line<'static>, skip: usize) -> Line<'static> {
    if skip == 0 { return line.clone(); }
    let mut remaining = skip;
    let spans: Vec<Span> = line.spans.iter().filter_map(|span| {
        if remaining == 0 {
            return Some(span.clone());
        }
        let slen = span.content.chars().count();
        if remaining >= slen {
            remaining -= slen;
            None
        } else {
            let trimmed: String = span.content.chars().skip(remaining).collect();
            remaining = 0;
            Some(Span::styled(trimmed, span.style))
        }
    }).collect();
    if spans.is_empty() { Line::from("") } else { Line::from(spans) }
}

// ── parse transformed line into styled spans (graph + ANSI text) ─────────────

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next(); // consume '['
            while let Some(&d) = chars.peek() {
                if d.is_ascii_alphabetic() || d == 'm' {
                    chars.next();
                    break;
                }
                chars.next();
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn ansi_to_spans(s: &str) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut cur = String::new();
    let mut style = Style::default();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            // Flush current text
            if !cur.is_empty() {
                spans.push(Span::styled(std::mem::take(&mut cur), style));
            }
            chars.next(); // consume '['
            let mut code = String::new();
            while let Some(&d) = chars.peek() {
                if d.is_ascii_alphabetic() || d == 'm' {
                    chars.next();
                    break;
                }
                code.push(chars.next().unwrap());
            }
            // Parse SGR codes
            for part in code.split(';') {
                if let Ok(n) = part.parse::<u8>() {
                    match n {
                        0 => style = Style::default(),
                        1 => style = style.add_modifier(Modifier::BOLD),
                        31 => style = style.fg(Color::Red),
                        32 => style = style.fg(Color::Green),
                        33 => style = style.fg(Color::Yellow),
                        34 => style = style.fg(Color::Blue),
                        35 => style = style.fg(Color::Magenta),
                        36 => style = style.fg(Color::Cyan),
                        37 => style = style.fg(Color::White),
                        90 => style = style.fg(Color::DarkGray),
                        91 => style = style.fg(Color::LightRed),
                        92 => style = style.fg(Color::LightGreen),
                        93 => style = style.fg(Color::LightYellow),
                        94 => style = style.fg(Color::LightBlue),
                        95 => style = style.fg(Color::LightMagenta),
                        96 => style = style.fg(Color::LightCyan),
                        _ => {}
                    }
                }
            }
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        spans.push(Span::styled(cur, style));
    }
    spans
}

fn style_graph(graph: &str) -> Vec<Span<'static>> {
    let is_graph = |c: char| -> bool {
        matches!(c, '\u{25cf}' | '\u{2502}' | '\u{251c}' | '\u{2524}' | '\u{2510}' | '\u{2518}' | '\u{2500}')
    };

    let chars: Vec<char> = graph.chars().collect();
    let mut spans: Vec<Span> = Vec::new();
    let mut pos = 0;
    let len = chars.len();
    let mut gcol = 0;
    let mut active_color: Option<Color> = None;

    while pos < len && is_graph(chars[pos]) {
        gcol += 1;
        let cur = chars[pos];
        let color = match cur {
            '\u{2500}' => {
                let c = LANE_COLORS[(gcol - 1) % LANE_COLORS.len()];
                active_color = Some(c);
                c
            }
            '\u{2518}' | '\u{2510}' => {
                active_color.unwrap_or(LANE_COLORS[(gcol - 1) % LANE_COLORS.len()])
            }
            '\u{251c}' | '\u{2524}' | '\u{2502}' | '\u{25cf}' => {
                active_color = None;
                LANE_COLORS[(gcol - 1) % LANE_COLORS.len()]
            }
            _ => LANE_COLORS[(gcol - 1) % LANE_COLORS.len()],
        };
        spans.push(Span::styled(cur.to_string(), Style::default().fg(color)));
        pos += 1;
    }
    // Whitespace after graph
    while pos < len && chars[pos].is_whitespace() {
        spans.push(Span::raw(" "));
        pos += 1;
    }
    spans
}

fn ansi_to_line(raw: &str, h_scroll: usize) -> Line<'static> {
    let clean = strip_ansi(raw);
    let display: String = if h_scroll > 0 {
        clean.chars().skip(h_scroll).collect()
    } else { clean };
    // Use ANSI spans from raw for coloring, prefixed with dim vertical bar
    let mut spans = vec![Span::styled("│ ", Style::default().fg(Color::DarkGray))];
    let mut byte_off = 0;
    let mut char_count = 0;
    let mut in_ansi = false;
    for (idx, c) in raw.char_indices() {
        if c == '\x1b' { in_ansi = true; continue; }
        if in_ansi {
            if c.is_ascii_alphabetic() || c == 'm' { in_ansi = false; }
            continue;
        }
        if char_count >= h_scroll { byte_off = idx; break; }
        char_count += 1;
    }
    if byte_off > 0 || h_scroll == 0 {
        spans.extend(ansi_to_spans(&raw[byte_off..]));
    }
    if spans.len() <= 1 { Line::from(format!("│ {}", display)) }
    else { Line::from(spans) }
}

fn style_line_full(graph: &str, raw_ansi: &str) -> Line<'static> {
    let mut spans = style_graph(graph);

    // Find where graph prefix ends in raw (skip ANSI codes)
    let raw_clean = strip_ansi(raw_ansi);
    let prefix_chars = raw_clean.chars()
        .take_while(|c| matches!(c, '*' | '|' | '\\' | '/' | '-' | ' '))
        .count();

    // Extract text portion (clean, no ANSI)
    let text = raw_clean.chars().skip(prefix_chars).collect::<String>();
    let text_chars: Vec<char> = text.chars().collect();
    let mut pos = 0;
    let len = text_chars.len();

    // Skip leading whitespace
    while pos < len && text_chars[pos].is_whitespace() {
        spans.push(Span::raw(" "));
        pos += 1;
    }

    // Hash (amber)
    let hash_start = pos;
    while pos < len && text_chars[pos].is_ascii_hexdigit() { pos += 1; }
    if pos > hash_start && pos - hash_start >= 7 {
        spans.push(Span::styled(
            text_chars[hash_start..pos].iter().collect::<String>(),
            Style::default().fg(Color::Yellow),
        ));
    }
    // Whitespace after hash
    while pos < len && text_chars[pos].is_whitespace() {
        spans.push(Span::raw(" "));
        pos += 1;
    }
    // Rest (refs + message): use ANSI from original raw line
    if pos < len && raw_ansi.len() > 0 {
        // Map back to original ANSI offset
        let mut byte_off = 0;
        let mut char_count = 0;
        let mut in_ansi = false;
        for (idx, c) in raw_ansi.char_indices() {
            if c == '\x1b' { in_ansi = true; continue; }
            if in_ansi {
                if c.is_ascii_alphabetic() || c == 'm' { in_ansi = false; }
                continue;
            }
            char_count += 1;
            if char_count > prefix_chars + pos { byte_off = idx; break; }
        }
        if byte_off > 0 {
            spans.extend(ansi_to_spans(&raw_ansi[byte_off..]));
        }
    }

    if spans.is_empty() { Line::from(graph.to_string()) } else { Line::from(spans) }
}

// ── scroll state ─────────────────────────────────────────────────────────────

#[derive(Default)]
struct Scroll {
    offset: usize,
    viewport_height: usize,
}

impl Scroll {
    fn scroll_up(&mut self, lines: usize) {
        self.offset = self.offset.saturating_sub(lines);
    }
    fn scroll_down(&mut self, lines: usize, total: usize) {
        let max_off = total.saturating_sub(self.viewport_height);
        self.offset = (self.offset + lines).min(max_off);
    }
}

// ── app state ────────────────────────────────────────────────────────────────

struct App {
    lines: Vec<String>,
    status_lines: Vec<String>,
    last_update: Instant,
    scroll: Scroll,
    status_scroll: Scroll,
    selected: usize,
    status_selected: usize,
    focus: u8, // 0 = log, 1 = status
    h_scroll: u16,
    status_h_scroll: u16,
    expanded_hash: Option<String>,
    expanded_lines: Vec<String>,
    status_h: u16,     // cached status panel height (0 if hidden)
    log_y: u16,        // cached log panel top y (including border)
    debounce_ms: u64,
}

impl App {
    fn new(debounce_ms: u64) -> Self {
        Self {
            lines: vec![], status_lines: vec![], last_update: Instant::now(),
            scroll: Scroll::default(), status_scroll: Scroll::default(),
            selected: 0, status_selected: 0, focus: 0,
            h_scroll: 0, status_h_scroll: 0,
            expanded_hash: None, expanded_lines: vec![],
            status_h: 0, log_y: 0, debounce_ms,
        }
    }

    fn refresh(&mut self) {
        self.status_lines = run_status();
        self.lines = run_gitsl();
        // Refresh expanded commit if needed
        if let Some(ref hash) = self.expanded_hash {
            self.expanded_lines = run_show(hash);
        }
        self.last_update = Instant::now();
        if !self.lines.is_empty() {
            self.selected = self.selected.min(self.lines.len() - 1);
        }
    }

    fn has_real_status(&self) -> bool {
        self.status_lines.iter().any(|l| !l.starts_with("Branch:"))
    }

    fn clamp_scroll(&mut self) {
        let total = self.lines.len();
        let vp = self.scroll.viewport_height.max(1);
        if self.selected < self.scroll.offset {
            self.scroll.offset = self.selected;
        } else if self.selected >= self.scroll.offset + vp {
            self.scroll.offset = self.selected.saturating_sub(vp - 1);
        }
        let max_off = total.saturating_sub(vp);
        self.scroll.offset = self.scroll.offset.min(max_off);
    }

    fn selected_hash(&self) -> Option<String> {
        self.lines.get(self.selected).and_then(|l| extract_hash(l))
    }
}

// ── drawing ──────────────────────────────────────────────────────────────────

fn draw(f: &mut Frame, app: &App) {
    let area = f.area();

    // Layout: status (if has changes) | log | footer hint in title
    let has_status = app.has_real_status();
    let status_h = if has_status {
        (app.status_lines.len() as u16 + 2).min(area.height / 3)
    } else { 0 };

    let chunks = Layout::vertical([
        Constraint::Length(status_h),
        Constraint::Min(1),
    ]).split(area);

    // Status panel
    if has_status {
        let inner = inner_rect(chunks[0]);
        let status_vp = (inner.height as usize).max(1);
        let status_total = app.status_lines.len();
        let s_off = app.status_scroll.offset.min(status_total.saturating_sub(status_vp));
        let s_end = (s_off + status_vp).min(status_total);

        let status_text: Text = app.status_lines[s_off..s_end].iter().enumerate().map(|(idx, l)| {
            let style = if l.starts_with("M ") || l.starts_with(" M") { Color::Yellow }
            else if l.starts_with("A ") { Color::Green }
            else if l.starts_with("D ") { Color::Red }
            else if l.starts_with("??") { Color::Magenta }
            else if l.starts_with("Branch:") { Color::Cyan }
            else { Color::White };
            let display = if app.status_h_scroll > 0 {
                l.chars().skip(app.status_h_scroll as usize).collect::<String>()
            } else { l.clone() };
            let mut line = Line::styled(display, Style::default().fg(style));
            if app.focus == 1 && idx + s_off == app.status_selected {
                line = line.patch_style(
                    Style::default().bg(Color::Indexed(236)).fg(Color::Indexed(252)));
            }
            line
        }).collect();
        let status_block = Block::default().borders(Borders::ALL)
            .title(" Status ")
            .border_style(Style::default().fg(Color::Cyan));
        f.render_widget(status_block, chunks[0]);
        f.render_widget(Paragraph::new(status_text).wrap(Wrap { trim: false }), inner);

        // Status horizontal scrollbar
        let max_w: usize = app.status_lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
        let view_w = (inner.width as usize).max(1);
        if max_w > view_w {
            let mut h_state = ScrollbarState::new(max_w).position(app.status_h_scroll as usize);
            let h_inner = Rect {
                x: inner.x,
                y: inner.y + inner.height.saturating_sub(1),
                width: inner.width,
                height: 1,
            };
            let h_sb = Scrollbar::new(ScrollbarOrientation::HorizontalBottom)
                .thumb_symbol("█").track_symbol(Some("╌"))
                .begin_symbol(Some("◀")).end_symbol(Some("▶"))
                .thumb_style(Style::default().fg(Color::DarkGray));
            f.render_stateful_widget(h_sb, h_inner, &mut h_state);
        }
    }

    // Log panel
    let log_area = chunks[1];
    let inner = inner_rect(log_area);
    let vp = (inner.height as usize).max(1);
    let total = app.lines.len();
    let offset = app.scroll.offset.min(total.saturating_sub(vp));
    let end = (offset + vp).min(total);

    let visible: Vec<(usize, Line)> = {
        app.lines[offset..end].iter().enumerate()
            .filter(|(_, raw)| !is_simple_connector(raw) && !is_empty_jj(raw))
            .map(|(i, raw)| {
                let abs_idx = offset + i;
                // Find prev non-connector for fork detection
                let prev_raw = if abs_idx > 0 {
                    app.lines[..abs_idx].iter().rev()
                        .find(|l| !is_simple_connector(l))
                        .map(|s| s.as_str())
                } else { None };
                // Find next non-connector line for transform context
                let next_raw = app.lines[abs_idx + 1..end].iter()
                    .find(|l| !is_simple_connector(l))
                    .map(|s| s.as_str());
                let transformed = transform_graph(raw, prev_raw, next_raw);
            let mut styled = style_line_full(&transformed, raw);
            if app.h_scroll > 0 {
                styled = trim_styled(&styled, app.h_scroll as usize);
            }
            if abs_idx == app.selected {
                styled = styled.patch_style(
                    Style::default().bg(Color::Indexed(236)).fg(Color::Indexed(252)));
            }
            let mut lines = vec![(abs_idx, styled)];
            // Insert expanded commit block after selected line
            if abs_idx == app.selected && app.expanded_hash.is_some() && !app.expanded_lines.is_empty() {
                let ex_lines: Vec<Line> = app.expanded_lines.iter().map(|el| {
                    ansi_to_line(el, app.h_scroll as usize)
                }).collect();
                for (j, el) in ex_lines.into_iter().enumerate() {
                    lines.push((abs_idx + j + 1, el));
                }
            }
            lines
        }).flatten().collect()
    };

    let title = if total == 0 {
        " Log ".to_string()
    } else if total <= vp {
        format!(" Log ({total}) ")
    } else {
        format!(" Log ({}-{}/{total}) ", offset + 1, end)
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .title(title)
        .border_style(Style::default().fg(Color::Blue));

    let para = Paragraph::new(Text::from(if visible.is_empty() {
        vec![Line::styled("no commits", Style::default().fg(Color::DarkGray))]
    } else {
        visible.iter().map(|(_, line)| line.clone()).collect::<Vec<_>>()
    }))
    .block(block);

    f.render_widget(para, log_area);

    // Horizontal scrollbar
    let max_w: usize = app.lines[offset..end].iter().map(|l| l.len()).max().unwrap_or(0);
    let view_w = (inner.width as usize).max(1);
    if max_w > view_w {
        let mut h_state = ScrollbarState::new(max_w).position(app.h_scroll as usize);
        let h_inner = Rect {
            x: inner.x,
            y: inner.y + inner.height.saturating_sub(1),
            width: inner.width,
            height: 1,
        };
        let h_sb = Scrollbar::new(ScrollbarOrientation::HorizontalBottom)
            .thumb_symbol("█").track_symbol(Some("╌"))
            .begin_symbol(Some("◀")).end_symbol(Some("▶"))
            .thumb_style(Style::default().fg(Color::DarkGray));
        f.render_stateful_widget(h_sb, h_inner, &mut h_state);
    }
}

fn inner_rect(outer: Rect) -> Rect {
    Rect {
        x: outer.x + 1,
        y: outer.y + 1,
        width: outer.width.saturating_sub(2),
        height: outer.height.saturating_sub(2),
    }
}

// ── main ─────────────────────────────────────────────────────────────────────

fn main() -> io::Result<()> {
    let debounce_ms = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(500);

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, crossterm::event::EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new(debounce_ms);
    app.refresh();

    let (tx, rx) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |res: Result<notify::Event, notify::Error>| {
        if res.is_ok() {
            let _ = tx.send(());
        }
    }).expect("watcher");
    watcher.watch(std::path::Path::new(".git"), RecursiveMode::Recursive).expect("watch .git");

    let tick = Duration::from_millis(250);
    let mut last_fs = Instant::now();
    let debounce = Duration::from_millis(debounce_ms);
    let mut last_poll = Instant::now();
    let poll_interval = Duration::from_secs(3);

    loop {
        // Update viewport (account for status panel + borders)
        let total_h = terminal.get_frame().area().height;
        let status_h = if app.has_real_status() {
            (app.status_lines.len() as u16 + 2).min(total_h / 3)
        } else { 0 };
        app.status_h = status_h;
        app.log_y = status_h; // log block starts right after status block
        let available = total_h.saturating_sub(status_h + 3);
        app.scroll.viewport_height = (available as usize).max(1);
        // Status viewport: inner area of status panel (height - 2 borders)
        if status_h > 0 {
            app.status_scroll.viewport_height = (status_h.saturating_sub(2) as usize).max(1);
        }
        app.clamp_scroll();

        terminal.draw(|f| draw(f, &app))?;

        if event::poll(tick)? {
            match event::read()? {
                Event::Key(key) if key.kind != KeyEventKind::Release => match key.code {
                    KeyCode::Char('q') => break,
                    KeyCode::Char('c') if key.modifiers.contains(event::KeyModifiers::CONTROL) => break,
                    KeyCode::Tab => {
                        if app.focus == 0 {
                            // Toggle expand/collapse for selected commit
                            if let Some(hash) = app.selected_hash() {
                                if app.expanded_hash.as_deref() == Some(&hash) {
                                    app.expanded_hash = None;
                                    app.expanded_lines.clear();
                                } else {
                                    app.expanded_hash = Some(hash.clone());
                                    app.expanded_lines = run_show(&hash);
                                }
                            }
                        } else {
                            app.focus = 0; // toggle back to log
                        }
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        if app.focus == 1 {
                            if app.status_selected > 0 { app.status_selected -= 1; }
                        } else {
                            if app.selected > 0 {
                                app.selected -= 1;
                                while app.selected > 0 && app.selected_hash().is_none() {
                                    app.selected -= 1;
                                }
                            }
                            app.clamp_scroll();
                        }
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if app.focus == 1 {
                            if app.status_selected + 1 < app.status_lines.len() { app.status_selected += 1; }
                        } else {
                            if app.selected + 1 < app.lines.len() {
                                app.selected += 1;
                                while app.selected + 1 < app.lines.len() && app.selected_hash().is_none() {
                                    app.selected += 1;
                                }
                            }
                            app.clamp_scroll();
                        }
                    }
                    KeyCode::PageUp => {
                        if app.focus == 1 {
                            app.status_scroll.scroll_up(app.status_scroll.viewport_height.max(1));
                        } else {
                            app.scroll.scroll_up(app.scroll.viewport_height.max(1));
                            app.clamp_scroll();
                        }
                    }
                    KeyCode::PageDown => {
                        if app.focus == 1 {
                            app.status_scroll.scroll_down(app.status_scroll.viewport_height.max(1), app.status_lines.len());
                        } else {
                            app.scroll.scroll_down(app.scroll.viewport_height.max(1), app.lines.len());
                            app.clamp_scroll();
                        }
                    }
                    KeyCode::Home => {
                        if app.focus == 1 { app.status_h_scroll = 0; }
                        else { app.h_scroll = 0; }
                    }
                    KeyCode::End => {
                        if app.focus == 1 {
                            if let Some(line) = app.status_lines.get(app.status_selected) {
                                let view_w = ((terminal.get_frame().area().width.saturating_sub(2)) as usize).max(1);
                                let line_w = line.chars().count();
                                app.status_h_scroll = line_w.saturating_sub(view_w) as u16;
                            }
                        } else {
                            if let Some(line) = app.lines.get(app.selected) {
                                let view_w = ((terminal.get_frame().area().width.saturating_sub(2)) as usize).max(1);
                                let line_w = strip_ansi(line).chars().count();
                                app.h_scroll = line_w.saturating_sub(view_w) as u16;
                            }
                        }
                    }
                    KeyCode::Enter => {
                        if app.focus == 1 {
                            // Copy selected status line (file path)
                            if let Some(line) = app.status_lines.get(app.status_selected) {
                                // Extract file path: strip leading status flags (M, A, D, ??)
                                let path = line.trim_start_matches(|c: char| c == 'M' || c == 'A' || c == 'D' || c == '?' || c == ' ').to_string();
                                let _ = arboard::Clipboard::new().and_then(|mut c| c.set_text(path));
                            }
                        } else if let Some(hash) = app.selected_hash() {
                            let _ = arboard::Clipboard::new().and_then(|mut c| c.set_text(hash));
                        }
                    }
                    KeyCode::Left | KeyCode::Char('h') => {
                        if app.focus == 1 { app.status_h_scroll = app.status_h_scroll.saturating_sub(1); }
                        else { app.h_scroll = app.h_scroll.saturating_sub(1); }
                    }
                    KeyCode::Right | KeyCode::Char('l') => {
                        if app.focus == 1 { app.status_h_scroll = app.status_h_scroll.saturating_add(1); }
                        else { app.h_scroll = app.h_scroll.saturating_add(1); }
                    }
                    _ => {}
                },
                Event::Mouse(mouse) => match mouse.kind {
                    MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                        if app.status_h > 0 && mouse.row < app.log_y {
                            // Scroll status panel + move selection
                            if matches!(mouse.kind, MouseEventKind::ScrollDown) {
                                app.status_scroll.scroll_down(3, app.status_lines.len());
                                app.status_selected = (app.status_selected + 3).min(app.status_lines.len().saturating_sub(1));
                            } else {
                                app.status_scroll.scroll_up(3);
                                app.status_selected = app.status_selected.saturating_sub(3);
                            }
                        } else {
                            // Scroll log panel + move selection
                            if matches!(mouse.kind, MouseEventKind::ScrollDown) {
                                app.scroll.scroll_down(3, app.lines.len());
                                app.selected = (app.selected + 3).min(app.lines.len().saturating_sub(1));
                            } else {
                                app.scroll.scroll_up(3);
                                app.selected = app.selected.saturating_sub(3);
                            }
                            app.clamp_scroll();
                        }
                    }
                    MouseEventKind::Down(MouseButton::Left) => {
                        let a = terminal.get_frame().area();
                        let has_status = app.has_real_status();
                        let status_h = if has_status {
                            (app.status_lines.len() as u16 + 2).min(a.height / 3)
                        } else { 0 };
                        if status_h > 0 && mouse.row < a.y + status_h {
                            // Click in status panel: focus it, select line
                            app.focus = 1;
                            let rel_row = mouse.row.saturating_sub(a.y + 1);
                            if (rel_row as usize) < app.status_scroll.viewport_height {
                                let idx = app.status_scroll.offset + rel_row as usize;
                                if idx < app.status_lines.len() {
                                    app.status_selected = idx;
                                }
                            }
                        } else {
                            // Click in log panel
                            app.focus = 0;
                            let log_y = a.y + status_h + 1; // first inner row of log block
                            let rel_row = mouse.row.saturating_sub(log_y);
                            if (rel_row as usize) < app.scroll.viewport_height {
                                let idx = app.scroll.offset + rel_row as usize;
                                if idx < app.lines.len() {
                                    // Click on already-selected line → toggle expand
                                    if idx == app.selected {
                                        if let Some(hash) = app.selected_hash() {
                                            if app.expanded_hash.as_deref() == Some(&hash) {
                                                app.expanded_hash = None;
                                                app.expanded_lines.clear();
                                            } else {
                                                app.expanded_hash = Some(hash.clone());
                                                app.expanded_lines = run_show(&hash);
                                            }
                                        }
                                    }
                                    app.selected = idx;
                                }
                            }
                        }
                    }
                    _ => {}
                },
                Event::Resize(..) => app.refresh(),
                _ => {}
            }
        }

        while rx.try_recv().is_ok() { last_fs = Instant::now(); }
        if last_fs.elapsed() >= debounce && app.last_update.elapsed() >= debounce {
            app.refresh();
        }
        // Fallback poll: refresh every N seconds even if watcher missed events
        if last_poll.elapsed() >= poll_interval {
            last_poll = Instant::now();
            if app.last_update.elapsed() >= debounce {
                app.refresh();
            }
        }
    }

    drop(watcher);
    execute!(terminal.backend_mut(), crossterm::event::DisableMouseCapture, LeaveAlternateScreen)?;
    disable_raw_mode()?;
    terminal.show_cursor()?;
    Ok(())
}
