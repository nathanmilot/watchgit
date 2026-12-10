//! Zero-dependency TOML config persistence for watchgit (~/.config/watchgit/config.toml).

use std::path::{Path, PathBuf};

use crate::theme::Theme;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EnterAction {
    Copy,
    Diff,
    Stage,
    Checkout,
    Edit,
    Menu,
}

impl EnterAction {
    pub const ALL: &'static [EnterAction] = &[
        EnterAction::Copy,
        EnterAction::Diff,
        EnterAction::Stage,
        EnterAction::Checkout,
        EnterAction::Edit,
        EnterAction::Menu,
    ];

    pub fn label(self) -> &'static str {
        match self {
            EnterAction::Copy => "Copy",
            EnterAction::Diff => "Diff",
            EnterAction::Stage => "Stage",
            EnterAction::Checkout => "Checkout",
            EnterAction::Edit => "Edit",
            EnterAction::Menu => "Menu",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            EnterAction::Copy => "copy",
            EnterAction::Diff => "diff",
            EnterAction::Stage => "stage",
            EnterAction::Checkout => "checkout",
            EnterAction::Edit => "edit",
            EnterAction::Menu => "menu",
        }
    }

    pub fn from_key(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "diff" | "show" => EnterAction::Diff,
            "stage" | "add" => EnterAction::Stage,
            "checkout" | "co" => EnterAction::Checkout,
            "edit" | "open" => EnterAction::Edit,
            "menu" | "palette" => EnterAction::Menu,
            _ => EnterAction::Copy,
        }
    }

    pub fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&a| a == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }

    pub fn prev(self) -> Self {
        let idx = Self::ALL.iter().position(|&a| a == self).unwrap_or(0);
        Self::ALL[(idx + Self::ALL.len() - 1) % Self::ALL.len()]
    }
}

pub const VIEW_PRESETS: &[(&str, &str)] = &[
    ("default", "Default"),
    ("mine", "Mine"),
    ("branches", "Branches"),
    ("all", "All"),
    ("stashes", "Stashes"),
    ("conflicts", "Conflicts"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub theme: String,
    pub collapse_status: bool,
    pub collapse_diff: bool,
    pub collapse_log: bool,
    pub collapse_stacks: bool,
    pub collapse_all: bool,
    pub always_show_status: bool,
    pub always_show_diff: bool,
    pub show_full_paths: bool,
    pub auto_expand_head: bool,
    pub enter_action: String,
    pub default_view: String,
    pub log_limit: usize,
    pub github_badges: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: "emerald".to_string(),
            collapse_status: false,
            collapse_diff: false,
            collapse_log: false,
            collapse_stacks: false,
            collapse_all: false,
            always_show_status: false,
            always_show_diff: false,
            show_full_paths: false,
            auto_expand_head: false,
            enter_action: "copy".to_string(),
            default_view: "default".to_string(),
            log_limit: 25,
            github_badges: "auto".to_string(),
        }
    }
}

fn strip_toml_comment(val: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (idx, ch) in val.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && in_double {
            escaped = true;
            continue;
        }
        if ch == '"' && !in_single {
            in_double = !in_double;
        } else if ch == '\'' && !in_double {
            in_single = !in_single;
        } else if ch == '#' && !in_single && !in_double {
            return val[..idx].trim();
        }
    }
    val.trim()
}

fn unquote_toml_str(val: &str) -> String {
    let trimmed = strip_toml_comment(val);
    if trimmed.len() >= 2
        && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
            || (trimmed.starts_with('\'') && trimmed.ends_with('\'')))
    {
        trimmed[1..trimmed.len() - 1].trim().to_string()
    } else {
        trimmed.to_string()
    }
}

fn parse_toml_bool(val: &str) -> Option<bool> {
    match unquote_toml_str(val).to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Some(true),
        "false" | "0" | "no" | "off" => Some(false),
        _ => None,
    }
}

impl Config {
    pub fn default_path() -> PathBuf {
        if let Ok(custom) = std::env::var("WATCHGIT_CONFIG") {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
            let trimmed = xdg.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed).join("watchgit").join("config.toml");
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            let trimmed = home.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed)
                    .join(".config")
                    .join("watchgit")
                    .join("config.toml");
            }
        }
        std::env::temp_dir().join("watchgit-config.toml")
    }

    pub fn parse_toml(raw: &str) -> Self {
        let mut cfg = Self::default();
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('[') {
                continue;
            }
            let Some(eq_pos) = trimmed.find('=') else {
                continue;
            };
            let key = trimmed[..eq_pos]
                .trim()
                .to_ascii_lowercase()
                .replace('-', "_");
            let raw_val = &trimmed[eq_pos + 1..];

            match key.as_str() {
                "theme" => {
                    let v = unquote_toml_str(raw_val);
                    if !v.is_empty() {
                        cfg.theme = Theme::canonical_name(&v).to_string();
                    }
                }
                "collapse_status" => {
                    if let Some(b) = parse_toml_bool(raw_val) {
                        cfg.collapse_status = b;
                    }
                }
                "collapse_diff" => {
                    if let Some(b) = parse_toml_bool(raw_val) {
                        cfg.collapse_diff = b;
                    }
                }
                "collapse_log" => {
                    if let Some(b) = parse_toml_bool(raw_val) {
                        cfg.collapse_log = b;
                    }
                }
                "collapse_stacks" | "collapse_branches" => {
                    if let Some(b) = parse_toml_bool(raw_val) {
                        cfg.collapse_stacks = b;
                    }
                }
                "collapse_all" => {
                    if let Some(b) = parse_toml_bool(raw_val) {
                        cfg.collapse_all = b;
                    }
                }
                "always_show_status" => {
                    if let Some(b) = parse_toml_bool(raw_val) {
                        cfg.always_show_status = b;
                    }
                }
                "always_show_diff" => {
                    if let Some(b) = parse_toml_bool(raw_val) {
                        cfg.always_show_diff = b;
                    }
                }
                "show_full_paths" | "full_paths" => {
                    if let Some(b) = parse_toml_bool(raw_val) {
                        cfg.show_full_paths = b;
                    }
                }
                "auto_expand_head" | "auto_expand_at" => {
                    if let Some(b) = parse_toml_bool(raw_val) {
                        cfg.auto_expand_head = b;
                    }
                }
                "enter_action" => {
                    let v = unquote_toml_str(raw_val);
                    cfg.enter_action = EnterAction::from_key(&v).key().to_string();
                }
                "default_view" | "view" => {
                    let v = unquote_toml_str(raw_val).to_ascii_lowercase();
                    if VIEW_PRESETS.iter().any(|&(k, _)| k == v) {
                        cfg.default_view = v;
                    }
                }
                "log_limit" | "limit" => {
                    if let Ok(n) = unquote_toml_str(raw_val).parse::<usize>() {
                        cfg.log_limit = n.clamp(5, 500);
                    }
                }
                "github_badges" => {
                    let v = unquote_toml_str(raw_val).to_ascii_lowercase();
                    cfg.github_badges = match v.as_str() {
                        "true" | "1" | "yes" | "on" => "true".to_string(),
                        "false" | "0" | "no" | "off" => "false".to_string(),
                        _ => "auto".to_string(),
                    };
                }
                _ => {}
            }
        }
        cfg
    }

    pub fn to_toml_string(&self) -> String {
        format!(
            concat!(
                "# watchgit configuration\n",
                "# Press `,` or `C-x ,` inside watchgit to edit settings interactively.\n",
                "\n",
                "# Color theme: emerald, dark, light, terminal-green, terminal-cyan,\n",
                "# dracula, nord, catppuccin, gruvbox, solarized-dark\n",
                "theme = \"{}\"\n",
                "\n",
                "# Section visibility & startup defaults\n",
                "collapse_status = {}\n",
                "collapse_diff = {}\n",
                "collapse_log = {}\n",
                "collapse_stacks = {}\n",
                "collapse_all = {}\n",
                "always_show_status = {}\n",
                "always_show_diff = {}\n",
                "show_full_paths = {}\n",
                "auto_expand_head = {}\n",
                "\n",
                "# Interaction & log defaults\n",
                "# enter_action: copy, diff, stage, checkout, edit, menu\n",
                "enter_action = \"{}\"\n",
                "# default_view: default, mine, branches, all, stashes, conflicts\n",
                "default_view = \"{}\"\n",
                "log_limit = {}\n",
                "# github_badges: auto, true, false\n",
                "github_badges = \"{}\"\n"
            ),
            Theme::canonical_name(&self.theme),
            self.collapse_status,
            self.collapse_diff,
            self.collapse_log,
            self.collapse_stacks,
            self.collapse_all,
            self.always_show_status,
            self.always_show_diff,
            self.show_full_paths,
            self.auto_expand_head,
            self.enter_action,
            self.default_view,
            self.log_limit.clamp(5, 500),
            self.github_badges,
        )
    }

    pub fn load_from_path(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(raw) => Self::parse_toml(&raw),
            Err(_) => Self::default(),
        }
    }

    pub fn save_to_path(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create config dir {:?}: {}", parent, e))?;
            }
        }
        let pid = std::process::id();
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("config.toml");
        let tmp_path = path.with_file_name(format!(".{}.tmp.{}", file_name, pid));
        std::fs::write(&tmp_path, self.to_toml_string().as_bytes())
            .map_err(|e| format!("Failed to write temp config: {}", e))?;
        if let Err(e) = std::fs::rename(&tmp_path, path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(format!("Failed to rename config: {}", e));
        }
        Ok(())
    }

    pub fn view_index(&self) -> usize {
        VIEW_PRESETS
            .iter()
            .position(|&(k, _)| k == self.default_view)
            .unwrap_or(0)
    }

    pub fn resolve_github_badges(&self, detected: bool) -> bool {
        match self.github_badges.as_str() {
            "true" => true,
            "false" => false,
            _ => detected,
        }
    }
}
