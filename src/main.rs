mod ansi;
mod git;
mod graph;
mod app;
mod ui;
mod tests;

use std::io;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, MouseButton, MouseEventKind},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use notify::{RecursiveMode, Watcher};
use ratatui::prelude::CrosstermBackend;
use ratatui::Terminal;

use crate::app::App;
use crate::ansi::strip_ansi;
use crate::ui::draw;

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().collect();

    // Parse CLI flags
    let mut debounce_ms: u64 = 500;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--help" | "-h" => {
                println!("watchgit — interactive git log TUI\n");
                println!("Usage: watchgit [OPTIONS]\n");
                println!("Options:");
                println!("  --debounce <ms>   File change debounce in ms (default: 500)");
                println!("  --help, -h        Show this help");
                println!("  --version, -V     Show version");
                return Ok(());
            }
            "--version" | "-V" => {
                println!("watchgit {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--debounce" => {
                i += 1;
                if let Some(val) = args.get(i) {
                    debounce_ms = val.parse().unwrap_or(500);
                }
            }
            _ => {}
        }
        i += 1;
    }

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
                                    app.expanded_lines = crate::git::run_show(&hash);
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
                            // Update expanded view if showing a commit
                            if app.expanded_hash.is_some() {
                                if let Some(hash) = app.selected_hash() {
                                    if app.expanded_hash.as_deref() != Some(&hash) {
                                        app.expanded_hash = Some(hash.clone());
                                        app.expanded_lines = crate::git::run_show(&hash);
                                    }
                                }
                            }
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
                            // Update expanded view if showing a commit
                            if app.expanded_hash.is_some() {
                                if let Some(hash) = app.selected_hash() {
                                    if app.expanded_hash.as_deref() != Some(&hash) {
                                        app.expanded_hash = Some(hash.clone());
                                        app.expanded_lines = crate::git::run_show(&hash);
                                    }
                                }
                            }
                        }
                    }
                    KeyCode::PageUp => {
                        if app.focus == 1 {
                            app.status_scroll.scroll_up(app.status_scroll.viewport_height.max(1));
                            app.status_selected = app.status_selected.saturating_sub(
                                app.status_scroll.viewport_height.max(1));
                        } else {
                            let vp = app.scroll.viewport_height.max(1);
                            // Find current visible position and jump back
                            if let Some(pos) = app.visible_indices.iter().position(|&i| i == app.selected) {
                                let new_pos = pos.saturating_sub(vp);
                                app.selected = app.visible_indices[new_pos];
                            }
                            app.clamp_scroll();
                        }
                    }
                    KeyCode::PageDown => {
                        if app.focus == 1 {
                            app.status_scroll.scroll_down(app.status_scroll.viewport_height.max(1), app.status_lines.len());
                            app.status_selected = (app.status_selected + app.status_scroll.viewport_height.max(1))
                                .min(app.status_lines.len().saturating_sub(1));
                        } else {
                            let vp = app.scroll.viewport_height.max(1);
                            // Find current visible position and jump forward
                            if let Some(pos) = app.visible_indices.iter().position(|&i| i == app.selected) {
                                let new_pos = (pos + vp).min(app.visible_indices.len().saturating_sub(1));
                                app.selected = app.visible_indices[new_pos];
                            }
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
                                app.scroll.scroll_down(3, app.visible_indices.len());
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
                        if status_h > 0 && mouse.row >= a.y + 1 && mouse.row < a.y + status_h {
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
                                let visible_idx = app.scroll.offset + rel_row as usize;
                                if visible_idx < app.visible_indices.len() {
                                    let idx = app.visible_indices[visible_idx];
                                    if idx < app.lines.len() {
                                    // Click on already-selected line → toggle expand
                                    if idx == app.selected {
                                        if let Some(hash) = app.selected_hash() {
                                            if app.expanded_hash.as_deref() == Some(&hash) {
                                                app.expanded_hash = None;
                                                app.expanded_lines.clear();
                                            } else {
                                                app.expanded_hash = Some(hash.clone());
                                                app.expanded_lines = crate::git::run_show(&hash);
                                            }
                                        }
                                    }
                                    app.selected = idx;
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                },
                Event::Resize(..) => {
                    app.status_h_scroll = 0;
                    app.h_scroll = 0;
                    app.refresh();
                },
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
