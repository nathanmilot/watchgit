use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use crate::ansi::{strip_ansi, ansi_to_spans};
use crate::git::extract_hash;

pub const LANE_COLORS: [Color; 8] = [
    Color::Red, Color::Green, Color::Yellow, Color::Blue,
    Color::Magenta, Color::Cyan, Color::LightRed, Color::LightGreen,
];

pub fn is_simple_connector(raw: &str) -> bool {
    // Pure connector AND simple junction (max one |, has / or \)
    // Keep multi-branch verticals like "| |" for visual context
    if extract_hash(raw).is_some() {
        return false;
    }
    let bars = raw.chars().filter(|&c| c == '|').count();
    let has_junction = raw.chars().any(|c| c == '/' || c == '\\');
    bars <= 1 && has_junction
}

pub fn is_empty_jj(raw: &str) -> bool {
    // Line has a hash but no commit message after the graph prefix
    let clean = strip_ansi(raw);
    let prefix_end = clean.char_indices()
        .take_while(|(_, c)| matches!(c, '*' | '|' | '\\' | '/' | '-' | ' '))
        .last()
        .map(|(idx, c)| idx + c.len_utf8())
        .unwrap_or(0);
    let after = clean[prefix_end..].trim();
    !after.is_empty() && after.len() >= 7 && after.chars().all(|c| c.is_ascii_hexdigit())
}

pub fn transform_graph(raw: &str, prev_raw: Option<&str>, next_raw: Option<&str>) -> String {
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

pub fn trim_styled(line: &Line<'static>, skip: usize) -> Line<'static> {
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

pub fn style_graph(graph: &str) -> Vec<Span<'static>> {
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

pub fn ansi_to_line(raw: &str, h_scroll: usize) -> Line<'static> {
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

pub fn style_line_full(graph: &str, raw_ansi: &str) -> Line<'static> {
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
