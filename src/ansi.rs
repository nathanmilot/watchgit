//! ANSI escape parsing, display width calculation, OSC 8 safe truncation, wrapping,
//! search highlighting, and themed selection background remapping.

use crate::theme::Theme;

pub const RESET: &str = "\x1b[0m";
pub const OSC8_CLOSE: &str = "\x1b]8;;\x1b\\";

pub fn char_width(ch: char) -> usize {
    let u = ch as u32;
    if u < 0x20 || (0x7F..=0x9F).contains(&u) {
        return 0;
    }
    if (0x0300..=0x036F).contains(&u)
        || (0x1AB0..=0x1AFF).contains(&u)
        || (0x1DC0..=0x1DFF).contains(&u)
        || (0x20D0..=0x20FF).contains(&u)
        || (0xFE00..=0xFE0F).contains(&u)
        || (0xFE20..=0xFE2F).contains(&u)
        || (0x200B..=0x200F).contains(&u)
        || (0x202A..=0x202E).contains(&u)
        || (0x2060..=0x206F).contains(&u)
        || u == 0xFEFF
    {
        return 0;
    }
    if (0x1100..=0x115F).contains(&u)
        || (0x231A..=0x231B).contains(&u)
        || (0x23E9..=0x23F3).contains(&u)
        || (0x23F8..=0x23FA).contains(&u)
        || (0x2614..=0x2615).contains(&u)
        || (0x2648..=0x2653).contains(&u)
        || u == 0x26A1
        || u == 0x2705
        || u == 0x274C
        || u == 0x274E
        || (0x2E80..=0x303E).contains(&u)
        || (0x3040..=0xA4CF).contains(&u)
        || (0xAC00..=0xD7A3).contains(&u)
        || (0xF900..=0xFAFF).contains(&u)
        || (0xFF00..=0xFF60).contains(&u)
        || (0x1F300..=0x1F64F).contains(&u)
        || (0x1F680..=0x1F6FF).contains(&u)
        || (0x1F900..=0x1F9FF).contains(&u)
        || (0x20000..=0x2FFFD).contains(&u)
    {
        return 2;
    }
    1
}

pub fn skip_ansi_escape(bytes: &[u8], pos: usize) -> Option<usize> {
    let n = bytes.len();
    if pos >= n || bytes[pos] != 0x1b {
        return None;
    }
    if pos + 1 < n && bytes[pos + 1] == b'[' {
        let mut i = pos + 2;
        while i < n && !(0x40..=0x7E).contains(&bytes[i]) {
            i += 1;
        }
        if i < n {
            i += 1;
        }
        Some(i)
    } else if pos + 1 < n && bytes[pos + 1] == b']' {
        let mut i = pos + 2;
        while i < n && bytes[i] != 0x07 && bytes[i] != 0x1b {
            i += 1;
        }
        if i < n && bytes[i] == 0x07 {
            i += 1;
        } else if i + 1 < n && bytes[i] == 0x1b && bytes[i + 1] == b'\\' {
            i += 2;
        }
        Some(i)
    } else {
        None
    }
}

pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if let Some(next) = skip_ansi_escape(bytes, i) {
            i = next;
            continue;
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub fn v_len(s: &str) -> usize {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut width = 0usize;
    while i < bytes.len() {
        if let Some(next) = skip_ansi_escape(bytes, i) {
            i = next;
            continue;
        }
        let ch = s[i..].chars().next().unwrap();
        width += char_width(ch);
        i += ch.len_utf8();
    }
    width
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct SgrState {
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
    pub reverse: bool,
    pub fg: String,
    pub bg: String,
}

impl SgrState {
    pub fn reset(&mut self) {
        self.bold = false;
        self.dim = false;
        self.italic = false;
        self.underline = false;
        self.reverse = false;
        self.fg.clear();
        self.bg.clear();
    }

    pub fn feed(&mut self, seq: &str) {
        if !seq.starts_with("\x1b[") || !seq.ends_with('m') {
            return;
        }
        let body = &seq[2..seq.len() - 1];
        if body.is_empty() {
            self.reset();
            return;
        }
        let parts: Vec<&str> = body.split(';').collect();
        let mut idx = 0;
        while idx < parts.len() {
            let code: u32 = parts[idx].parse().unwrap_or(0);
            match code {
                0 => self.reset(),
                1 => self.bold = true,
                2 => self.dim = true,
                3 => self.italic = true,
                4 => self.underline = true,
                7 => self.reverse = true,
                22 => {
                    self.bold = false;
                    self.dim = false;
                }
                23 => self.italic = false,
                24 => self.underline = false,
                27 => self.reverse = false,
                30..=37 | 90..=97 => self.fg = format!("\x1b[{}m", code),
                38 => {
                    if idx + 2 < parts.len() && parts[idx + 1] == "5" {
                        self.fg = format!("\x1b[38;5;{}m", parts[idx + 2]);
                        idx += 2;
                    } else if idx + 4 < parts.len() && parts[idx + 1] == "2" {
                        self.fg = format!(
                            "\x1b[38;2;{};{};{}m",
                            parts[idx + 2],
                            parts[idx + 3],
                            parts[idx + 4]
                        );
                        idx += 4;
                    }
                }
                39 => self.fg.clear(),
                40..=47 | 100..=107 => self.bg = format!("\x1b[{}m", code),
                48 => {
                    if idx + 2 < parts.len() && parts[idx + 1] == "5" {
                        self.bg = format!("\x1b[48;5;{}m", parts[idx + 2]);
                        idx += 2;
                    } else if idx + 4 < parts.len() && parts[idx + 1] == "2" {
                        self.bg = format!(
                            "\x1b[48;2;{};{};{}m",
                            parts[idx + 2],
                            parts[idx + 3],
                            parts[idx + 4]
                        );
                        idx += 4;
                    }
                }
                49 => self.bg.clear(),
                _ => {}
            }
            idx += 1;
        }
    }

    pub fn to_ansi(&self) -> String {
        let mut out = String::new();
        if self.bold {
            out.push_str("\x1b[1m");
        }
        if self.dim {
            out.push_str("\x1b[2m");
        }
        if self.italic {
            out.push_str("\x1b[3m");
        }
        if self.underline {
            out.push_str("\x1b[4m");
        }
        if self.reverse {
            out.push_str("\x1b[7m");
        }
        if !self.fg.is_empty() {
            out.push_str(&self.fg);
        }
        if !self.bg.is_empty() {
            out.push_str(&self.bg);
        }
        out
    }
}

fn feed_osc8(active_osc8: &mut String, seq: &str) {
    let Some(rest) = seq.strip_prefix("\x1b]8;") else {
        return;
    };
    let body = rest
        .strip_suffix("\x1b\\")
        .or_else(|| rest.strip_suffix('\x07'))
        .unwrap_or("");
    if let Some(semi) = body.find(';') {
        if body[semi + 1..].is_empty() {
            active_osc8.clear();
        } else {
            *active_osc8 = seq.to_string();
        }
    }
}

/// Truncate an ANSI-colored string to at most `max_cols` visible columns,
/// closing any open OSC 8 hyperlink cleanly.
pub fn truncate_ansi(s: &str, max_cols: usize) -> String {
    if max_cols == 0 {
        return String::new();
    }
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len().min(max_cols * 4));
    let mut i = 0;
    let mut col = 0usize;
    let mut active_osc8 = String::new();

    while i < bytes.len() {
        if let Some(next) = skip_ansi_escape(bytes, i) {
            let seq = &s[i..next];
            if seq.starts_with("\x1b]8;") {
                feed_osc8(&mut active_osc8, seq);
            }
            out.push_str(seq);
            i = next;
            continue;
        }
        let ch = s[i..].chars().next().unwrap();
        let w = char_width(ch);
        if col + w > max_cols {
            break;
        }
        out.push(ch);
        col += w;
        i += ch.len_utf8();
    }

    if !active_osc8.is_empty() {
        out.push_str(OSC8_CLOSE);
    }
    out
}

/// Truncate with an ellipsis `…` if the visible width exceeds `max_cols`.
pub fn truncate_ansi_ellipsis(s: &str, max_cols: usize) -> String {
    if v_len(s) <= max_cols {
        return s.to_string();
    }
    if max_cols == 0 {
        return String::new();
    }
    if max_cols == 1 {
        return "…".to_string();
    }
    let mut t = truncate_ansi(s, max_cols - 1);
    t.push('…');
    t.push_str(RESET);
    t
}

/// Wrap an ANSI-colored line into lines of at most `max_cols` visible columns,
/// preserving SGR styling across wrapped lines.
pub fn wrap_ansi(s: &str, max_cols: usize) -> Vec<String> {
    let max_cols = max_cols.max(8);
    if v_len(s) <= max_cols {
        return vec![s.to_string()];
    }

    let bytes = s.as_bytes();
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut col = 0usize;
    let mut sgr = SgrState::default();
    let mut active_osc8 = String::new();
    let mut i = 0;

    while i < bytes.len() {
        if let Some(next) = skip_ansi_escape(bytes, i) {
            let seq = &s[i..next];
            if seq.starts_with("\x1b[") {
                sgr.feed(seq);
            } else if seq.starts_with("\x1b]8;") {
                feed_osc8(&mut active_osc8, seq);
            }
            cur.push_str(seq);
            i = next;
            continue;
        }
        let ch = s[i..].chars().next().unwrap();
        let w = char_width(ch);
        if col + w > max_cols && col > 0 {
            if !active_osc8.is_empty() {
                cur.push_str(OSC8_CLOSE);
            }
            cur.push_str(RESET);
            lines.push(cur);
            cur = sgr.to_ansi();
            if !active_osc8.is_empty() {
                cur.push_str(&active_osc8);
            }
            col = 0;
        }
        cur.push(ch);
        col += w;
        i += ch.len_utf8();
    }

    if !cur.is_empty() || lines.is_empty() {
        if !active_osc8.is_empty() {
            cur.push_str(OSC8_CLOSE);
        }
        lines.push(cur);
    }
    lines
}

/// Highlight case-insensitive occurrences of `query` in an ANSI string using amber pill.
pub fn highlight_search_matches(s: &str, query: &str) -> String {
    if query.is_empty() {
        return s.to_string();
    }
    let plain = strip_ansi(s);
    let plain_lower = plain.to_ascii_lowercase();
    let q_lower = query.to_ascii_lowercase();
    if !plain_lower.contains(&q_lower) {
        return s.to_string();
    }

    // Collect matched character index ranges in plain text
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut search_start = 0;
    while let Some(byte_idx) = plain_lower[search_start..].find(&q_lower) {
        let abs_byte = search_start + byte_idx;
        let char_start = plain_lower[..abs_byte].chars().count();
        let char_len = q_lower.chars().count();
        ranges.push((char_start, char_start + char_len));
        search_start = abs_byte + q_lower.len().max(1);
    }
    if ranges.is_empty() {
        return s.to_string();
    }

    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + ranges.len() * 24);
    let mut sgr = SgrState::default();
    let mut i = 0;
    let mut char_idx = 0usize;
    let mut r_idx = 0usize;
    let mut in_hl = false;

    while i < bytes.len() {
        if let Some(next) = skip_ansi_escape(bytes, i) {
            let seq = &s[i..next];
            if seq.starts_with("\x1b[") {
                sgr.feed(seq);
            }
            if !in_hl {
                out.push_str(seq);
            }
            i = next;
            continue;
        }
        while r_idx < ranges.len() && char_idx >= ranges[r_idx].1 {
            r_idx += 1;
        }
        let should_hl =
            r_idx < ranges.len() && char_idx >= ranges[r_idx].0 && char_idx < ranges[r_idx].1;
        if should_hl && !in_hl {
            out.push_str("\x1b[48;5;220;38;5;16;1m");
            in_hl = true;
        } else if !should_hl && in_hl {
            out.push_str(RESET);
            out.push_str(&sgr.to_ansi());
            in_hl = false;
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
        char_idx += 1;
    }

    if in_hl {
        out.push_str(RESET);
        out.push_str(&sgr.to_ansi());
    }
    out
}

pub fn transform_sgr_for_selection(
    sgr: &str,
    sel_bg_param: &str,
    default_fg_param: &str,
    is_light_selection: bool,
    custom_bg_active: &mut bool,
) -> String {
    if !sgr.starts_with("\x1b[") || !sgr.ends_with('m') {
        return sgr.to_string();
    }
    let inner = &sgr[2..sgr.len() - 1];
    if inner.is_empty() || inner == "0" {
        *custom_bg_active = false;
        return format!("\x1b[0;{};{}m", sel_bg_param, default_fg_param);
    }

    let parts: Vec<&str> = inner.split(';').collect();
    let mut out_parts: Vec<String> = Vec::with_capacity(parts.len() + 3);
    let mut idx = 0;

    while idx < parts.len() {
        let p = parts[idx];
        if p.is_empty() || p == "0" {
            *custom_bg_active = false;
            out_parts.push("0".to_string());
            out_parts.push(sel_bg_param.to_string());
            out_parts.push(default_fg_param.to_string());
            idx += 1;
        } else if p == "49" {
            *custom_bg_active = false;
            out_parts.push(sel_bg_param.to_string());
            idx += 1;
        } else if p == "48" && idx + 2 < parts.len() && parts[idx + 1] == "5" {
            *custom_bg_active = true;
            out_parts.push(format!("48;5;{}", parts[idx + 2]));
            idx += 3;
        } else if p == "48" && idx + 4 < parts.len() && parts[idx + 1] == "2" {
            *custom_bg_active = true;
            out_parts.push(format!(
                "48;2;{};{};{}",
                parts[idx + 2],
                parts[idx + 3],
                parts[idx + 4]
            ));
            idx += 5;
        } else if matches!(
            p,
            "40" | "41"
                | "42"
                | "43"
                | "44"
                | "45"
                | "46"
                | "47"
                | "100"
                | "101"
                | "102"
                | "103"
                | "104"
                | "105"
                | "106"
                | "107"
        ) {
            *custom_bg_active = true;
            out_parts.push(p.to_string());
            idx += 1;
        } else if p == "38" && idx + 2 < parts.len() && parts[idx + 1] == "5" {
            let n: u16 = parts[idx + 2].parse().unwrap_or(255);
            if *custom_bg_active {
                out_parts.push(format!("38;5;{}", n));
            } else if is_light_selection {
                let mapped = match n {
                    7 | 15 | 249..=255 => default_fg_param.to_string(),
                    8 | 240..=248 => "38;5;238".to_string(),
                    _ => format!("38;5;{}", n),
                };
                out_parts.push(mapped);
            } else {
                let mapped = match n {
                    4 | 12 | 17..=27 => "1;38;5;159".to_string(),
                    8 | 232..=244 => "38;5;252".to_string(),
                    _ => format!("38;5;{}", n),
                };
                out_parts.push(mapped);
            }
            idx += 3;
        } else if p == "38" && idx + 4 < parts.len() && parts[idx + 1] == "2" {
            out_parts.push(format!(
                "38;2;{};{};{}",
                parts[idx + 2],
                parts[idx + 3],
                parts[idx + 4]
            ));
            idx += 5;
        } else if p == "2" && !*custom_bg_active {
            out_parts.push("22".to_string());
            out_parts.push(
                if is_light_selection {
                    "38;5;238"
                } else {
                    "38;5;252"
                }
                .to_string(),
            );
            idx += 1;
        } else if p == "39" {
            out_parts.push(default_fg_param.to_string());
            idx += 1;
        } else {
            out_parts.push(p.to_string());
            idx += 1;
        }
    }

    format!("\x1b[{}m", out_parts.join(";"))
}

pub fn apply_selection_bg_themed(line_text: &str, cols: usize, theme: &Theme) -> String {
    let sel_bg_param = theme.sel_bg_param;
    let default_fg_param = theme.sel_fg_param;
    let mut out = String::with_capacity(line_text.len() + 64);
    out.push_str(&format!("\x1b[{};{}m", sel_bg_param, default_fg_param));

    let bytes = line_text.as_bytes();
    let mut i = 0;
    let mut custom_bg_active = false;
    while i < bytes.len() {
        if let Some(next) = skip_ansi_escape(bytes, i) {
            let seq = &line_text[i..next];
            out.push_str(&transform_sgr_for_selection(
                seq,
                sel_bg_param,
                default_fg_param,
                theme.is_light_selection,
                &mut custom_bg_active,
            ));
            i = next;
        } else {
            let start = i;
            while i < bytes.len() && bytes[i] != 0x1b {
                i += 1;
            }
            out.push_str(&line_text[start..i]);
        }
    }

    let pad = cols.saturating_sub(v_len(line_text));
    out.push_str(&format!(
        "\x1b[{}m{}{}",
        sel_bg_param,
        " ".repeat(pad),
        RESET
    ));
    out
}
