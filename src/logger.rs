//! Rotating file logger + in-memory recent-events ring buffer.

use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_BYTES: u64 = 2 * 1024 * 1024; // 2 MB
const RING_CAP: usize = 60;

#[derive(Clone, Debug)]
pub struct LogRecord {
    pub timestamp: String,
    pub tag: String,
    pub message: String,
    pub is_error: bool,
}

pub fn get_log_path() -> String {
    if let Ok(custom) = std::env::var("WATCHGIT_LOG") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Ok(state_home) = std::env::var("XDG_STATE_HOME") {
        let trimmed = state_home.trim();
        if !trimmed.is_empty() {
            return Path::new(trimmed)
                .join("watchgit")
                .join("watchgit.log")
                .to_string_lossy()
                .into_owned();
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let trimmed = home.trim();
        if !trimmed.is_empty() {
            return Path::new(trimmed)
                .join(".local")
                .join("state")
                .join("watchgit")
                .join("watchgit.log")
                .to_string_lossy()
                .into_owned();
        }
    }
    std::env::temp_dir()
        .join("watchgit.log")
        .to_string_lossy()
        .into_owned()
}

struct LoggerState {
    file: Option<File>,
    ring: VecDeque<LogRecord>,
    error_count: usize,
}

static GLOBAL_LOGGER: Mutex<Option<LoggerState>> = Mutex::new(None);

pub(crate) fn rotate_if_needed(path_str: &str, max_bytes: u64) -> bool {
    let p = Path::new(path_str);
    if let Ok(meta) = p.metadata() {
        if meta.len() >= max_bytes {
            let p2 = format!("{}.2", path_str);
            let p1 = format!("{}.1", path_str);
            let _ = std::fs::remove_file(&p2);
            let _ = std::fs::rename(&p1, &p2);
            let _ = std::fs::rename(path_str, &p1);
            return true;
        }
    }
    false
}

fn open_log_file(path_str: &str) -> Option<File> {
    if let Some(parent) = Path::new(path_str).parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path_str)
        .ok()
}

fn format_hms(secs: u64) -> String {
    let s = secs % 86400;
    format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
}

pub fn init_logger() {
    let mut lock = GLOBAL_LOGGER.lock().unwrap_or_else(|e| e.into_inner());
    if lock.is_none() {
        let path = get_log_path();
        rotate_if_needed(&path, MAX_BYTES);
        let file = open_log_file(&path);
        *lock = Some(LoggerState {
            file,
            ring: VecDeque::with_capacity(RING_CAP),
            error_count: 0,
        });
    }
}

pub fn log_msg(tag: &str, msg: &str) {
    log_entry(tag, msg, false);
}

pub fn log_err(tag: &str, msg: &str) {
    log_entry(tag, msg, true);
}

pub fn log_entry(tag: &str, msg: &str, is_error: bool) {
    let mut lock = GLOBAL_LOGGER.lock().unwrap_or_else(|e| e.into_inner());
    if lock.is_none() {
        let path = get_log_path();
        rotate_if_needed(&path, MAX_BYTES);
        let file = open_log_file(&path);
        *lock = Some(LoggerState {
            file,
            ring: VecDeque::with_capacity(RING_CAP),
            error_count: 0,
        });
    }
    if let Some(state) = lock.as_mut() {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::from_secs(0));
        let secs = now.as_secs();
        let millis = now.subsec_millis();
        let hms = format_hms(secs);

        if state.ring.len() >= RING_CAP {
            state.ring.pop_front();
        }
        if is_error {
            state.error_count += 1;
        }
        state.ring.push_back(LogRecord {
            timestamp: hms,
            tag: tag.to_string(),
            message: msg.to_string(),
            is_error,
        });

        let path = get_log_path();
        if rotate_if_needed(&path, MAX_BYTES) {
            state.file = None;
        }
        if state.file.is_none() {
            state.file = open_log_file(&path);
        }
        if let Some(f) = state.file.as_mut() {
            let line = format!("[{:>10}.{:03}] [{:<8}] {}\n", secs, millis, tag, msg);
            let _ = f.write_all(line.as_bytes());
            let _ = f.flush();
        }
    }
}

pub fn recent_logs() -> Vec<LogRecord> {
    let lock = GLOBAL_LOGGER.lock().unwrap_or_else(|e| e.into_inner());
    match lock.as_ref() {
        Some(s) => s.ring.iter().cloned().collect(),
        None => Vec::new(),
    }
}

pub fn error_count() -> usize {
    let lock = GLOBAL_LOGGER.lock().unwrap_or_else(|e| e.into_inner());
    lock.as_ref().map(|s| s.error_count).unwrap_or(0)
}
