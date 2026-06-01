use std::time::Instant;
use ratatui::layout::Rect;
use crate::git::{run_status, run_gitsl, run_show, extract_hash};
use crate::graph::{is_simple_connector, is_empty_jj};

#[derive(Default)]
pub struct Scroll {
    pub offset: usize,
    pub viewport_height: usize,
}

impl Scroll {
    pub fn scroll_up(&mut self, lines: usize) {
        self.offset = self.offset.saturating_sub(lines);
    }
    pub fn scroll_down(&mut self, lines: usize, total: usize) {
        let max_off = total.saturating_sub(self.viewport_height);
        self.offset = (self.offset + lines).min(max_off);
    }
}

pub struct App {
    pub lines: Vec<String>,
    pub status_lines: Vec<String>,
    pub visible_indices: Vec<usize>, // precomputed displayable line indices
    pub last_update: Instant,
    pub scroll: Scroll,
    pub status_scroll: Scroll,
    pub selected: usize,
    pub status_selected: usize,
    pub focus: u8, // 0 = log, 1 = status
    pub h_scroll: u16,
    pub status_h_scroll: u16,
    pub expanded_hash: Option<String>,
    pub expanded_lines: Vec<String>,
    pub status_h: u16,     // cached status panel height (0 if hidden)
    pub log_y: u16,        // cached log panel top y (including border)
    pub debounce_ms: u64,
}

impl App {
    pub fn new(debounce_ms: u64) -> Self {
        Self {
            lines: vec![], status_lines: vec![], visible_indices: vec![],
            last_update: Instant::now(),
            scroll: Scroll::default(), status_scroll: Scroll::default(),
            selected: 0, status_selected: 0, focus: 0,
            h_scroll: 0, status_h_scroll: 0,
            expanded_hash: None, expanded_lines: vec![],
            status_h: 0, log_y: 0, debounce_ms,
        }
    }

    pub fn refresh(&mut self) {
        self.status_lines = run_status();
        self.lines = run_gitsl();
        // Precompute displayable line indices (filter connectors + empty jj)
        self.visible_indices = self.lines.iter().enumerate()
            .filter(|(_, l)| !is_simple_connector(l) && !is_empty_jj(l))
            .map(|(i, _)| i)
            .collect();
        // Refresh expanded commit if needed
        if let Some(ref hash) = self.expanded_hash {
            self.expanded_lines = run_show(hash);
        }
        self.last_update = Instant::now();
        if !self.lines.is_empty() {
            self.selected = self.selected.min(self.lines.len() - 1);
        }
        self.status_selected = self.status_selected.min(self.status_lines.len().saturating_sub(1));
    }

    pub fn has_real_status(&self) -> bool {
        self.status_lines.iter().any(|l| {
            let clean = crate::ansi::strip_ansi(l);
            !clean.starts_with("Branch:") || clean == "Branch:"
        })
    }

    pub fn clamp_scroll(&mut self) {
        // Log scroll (visible-line space)
        let total = self.visible_indices.len();
        let vp = self.scroll.viewport_height.max(1);
        if self.selected < self.scroll.offset {
            self.scroll.offset = self.selected;
        } else if self.selected >= self.scroll.offset + vp {
            self.scroll.offset = self.selected.saturating_sub(vp - 1);
        }
        let max_off = total.saturating_sub(vp);
        self.scroll.offset = self.scroll.offset.min(max_off);
        // Status scroll
        let stotal = self.status_lines.len();
        let svp = self.status_scroll.viewport_height.max(1);
        self.status_selected = self.status_selected.min(stotal.saturating_sub(1));
        self.status_scroll.offset = self.status_scroll.offset.min(stotal.saturating_sub(svp));
    }

    pub fn selected_hash(&self) -> Option<String> {
        self.lines.get(self.selected).and_then(|l| extract_hash(l))
    }
}

pub fn inner_rect(outer: Rect) -> Rect {
    Rect {
        x: outer.x + 1,
        y: outer.y + 1,
        width: outer.width.saturating_sub(2),
        height: outer.height.saturating_sub(2),
    }
}
