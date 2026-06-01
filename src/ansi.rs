use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

pub fn strip_ansi(s: &str) -> String {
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

pub fn ansi_to_spans(s: &str) -> Vec<Span<'static>> {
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
                if let Some(c) = chars.next() { code.push(c); }
            }
            // Parse SGR codes
            for part in code.split(';') {
                if let Ok(n) = part.parse::<u8>() {
                    match n {
                        0 => style = Style::default(),
                        1 => style = style.add_modifier(Modifier::BOLD),
                        2 => style = style.add_modifier(Modifier::DIM),
                        3 => style = style.add_modifier(Modifier::ITALIC),
                        4 => style = style.add_modifier(Modifier::UNDERLINED),
                        7 => style = style.add_modifier(Modifier::REVERSED),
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
