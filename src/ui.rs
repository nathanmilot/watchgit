use ratatui::{
    layout::{Constraint, Layout},
    style::{Color, Style},
    text::{Line, Span, Text},
    widgets::{Block, Borders, Paragraph},
    Frame,
};
use crate::app::{App, inner_rect};
use crate::ansi::strip_ansi;
use crate::graph::{transform_graph, trim_styled, style_line_full, ansi_to_line};

pub fn draw(f: &mut Frame, app: &App) {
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

    // Status panel — same Paragraph approach as log, avoids manual buffer bugs
    if has_status {
        let inner = inner_rect(chunks[0]);
        let status_vp = (inner.height as usize).max(1);
        let status_total = app.status_lines.len();
        let s_off = app.status_scroll.offset.min(status_total.saturating_sub(status_vp));
        let s_end = (s_off + status_vp).min(status_total);

        let status_lines: Vec<Line> = app.status_lines[s_off..s_end].iter().enumerate().map(|(i, l)| {
            let clean = strip_ansi(l);
            let is_branch = clean.starts_with("Branch:");
            let max_w = (inner.width as usize).max(1);

            let mut line = if is_branch {
                let mut display: String = clean.chars().skip(app.status_h_scroll as usize).collect();
                if display.chars().count() > max_w { display = display.chars().take(max_w).collect(); }
                let w = display.chars().count();
                if w < max_w { display.push_str(&" ".repeat(max_w - w)); }
                Line::styled(display, Style::default().fg(Color::Cyan))
            } else {
                let chars: Vec<char> = clean.chars().collect();
                let c0 = chars.first().copied().unwrap_or(' ');
                let c1 = chars.get(1).copied().unwrap_or(' ');
                let staged = matches!(c0, 'M' | 'A' | 'D' | 'R' | 'C');
                let unstaged = matches!(c1, 'M' | 'D' | 'T');
                let untracked = c0 == '?' && c1 == '?';

                // Build spans: colored prefix + white rest
                let prefix_end = if untracked { 2 } else if staged || unstaged { 2 } else { 0 };
                let rest: String = clean.chars().skip(prefix_end).collect();

                let mut spans: Vec<Span> = Vec::new();
                if untracked {
                    spans.push(Span::styled("??", Style::default().fg(Color::Red)));
                } else if staged && unstaged {
                    spans.push(Span::styled(c0.to_string(), Style::default().fg(Color::Green)));
                    spans.push(Span::styled(c1.to_string(), Style::default().fg(Color::Red)));
                } else if staged {
                    let prefix: String = chars.iter().take(2).collect();
                    spans.push(Span::styled(prefix, Style::default().fg(Color::Green)));
                } else if unstaged {
                    let prefix: String = chars.iter().take(2).collect();
                    spans.push(Span::styled(prefix, Style::default().fg(Color::Red)));
                }
                spans.push(Span::raw(rest));

                let mut line = Line::from(spans);

                // H-scroll
                if app.status_h_scroll > 0 {
                    line = trim_styled(&line, app.status_h_scroll as usize);
                }

                // Truncate from right
                let total: usize = line.spans.iter().map(|s| s.content.chars().count()).sum();
                if total > max_w {
                    let mut remaining = max_w;
                    let trimmed: Vec<Span> = line.spans.iter().filter_map(|span| {
                        if remaining == 0 { return None; }
                        let slen = span.content.chars().count();
                        if slen <= remaining {
                            remaining -= slen;
                            Some(span.clone())
                        } else {
                            let content: String = span.content.chars().take(remaining).collect();
                            remaining = 0;
                            Some(Span::styled(content, span.style))
                        }
                    }).collect();
                    line = Line::from(trimmed);
                }

                // Pad
                let after: usize = line.spans.iter().map(|s| s.content.chars().count()).sum();
                if after < max_w {
                    let mut spans = line.spans;
                    spans.push(Span::raw(" ".repeat(max_w - after)));
                    line = Line::from(spans);
                }

                line
            };

            if app.focus == 1 && i + s_off == app.status_selected {
                line = line.patch_style(Style::default().bg(Color::Indexed(236)).fg(Color::Indexed(252)));
            }

            line
        }).collect();

        let status_block = Block::default().borders(Borders::ALL)
            .title(" Status ")
            .border_style(Style::default().fg(Color::Cyan));
        let para = Paragraph::new(Text::from(status_lines)).block(status_block);
        f.render_widget(para, chunks[0]);
    }

    // Log panel
    let log_area = chunks[1];
    let inner = inner_rect(log_area);
    let vp = (inner.height as usize).max(1);
    let visible_total = app.visible_indices.len();
    let offset = app.scroll.offset.min(visible_total.saturating_sub(vp));

    let vis_slice = &app.visible_indices;
    let visible: Vec<(usize, Line)> = vis_slice.iter().enumerate()
        .skip(offset)
        .take(vp)
        .map(|(visible_pos, &line_idx)| {
            let raw = &app.lines[line_idx];
            // Neighbors from precomputed visible indices (O(1) lookup, no scan)
            let prev_raw = if visible_pos > 0 {
                vis_slice.get(visible_pos - 1).map(|&i| app.lines[i].as_str())
            } else { None };
            let next_raw = vis_slice.get(visible_pos + 1).map(|&i| app.lines[i].as_str());
            let transformed = transform_graph(raw, prev_raw, next_raw);
            let mut styled = style_line_full(&transformed, raw);
            if app.h_scroll > 0 {
                styled = trim_styled(&styled, app.h_scroll as usize);
            }
            if line_idx == app.selected {
                styled = styled.patch_style(
                    Style::default().bg(Color::Indexed(236)).fg(Color::Indexed(252)));
            }
            let mut lines = vec![(line_idx, styled)];
            // Insert expanded commit block after selected line
            if line_idx == app.selected && app.expanded_hash.is_some() && !app.expanded_lines.is_empty() {
                let ex_lines: Vec<Line> = app.expanded_lines.iter().map(|el| {
                    ansi_to_line(el, app.h_scroll as usize)
                }).collect();
                for (j, el) in ex_lines.into_iter().enumerate() {
                    lines.push((line_idx + j + 1, el));
                }
            }
            lines
        }).flatten().collect();

    let title = if visible_total == 0 {
        " Log ".to_string()
    } else if visible_total <= vp {
        format!(" Log ({visible_total}) ")
    } else {
        format!(" Log ({}-{}/{visible_total}) ", offset + 1, (offset + vp).min(visible_total))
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
}
