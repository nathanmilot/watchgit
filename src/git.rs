use std::process::Command;
use crate::ansi::strip_ansi;

pub fn run_status() -> Vec<String> {
    Command::new("git")
        .args(["-c", "color.status=always", "status", "--short", "--branch"])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(|line| {
                    // Strip ANSI to detect ## prefix, but keep raw ANSI for file lines
                    let clean = strip_ansi(line);
                    if clean.starts_with("## ") {
                        let branch = clean.strip_prefix("## ").unwrap_or(&clean)
                            .split("...").next().unwrap_or(&clean);
                        format!("Branch: {}", branch)
                    } else {
                        line.to_string()
                    }
                })
                .collect()
        })
        .unwrap_or_else(|_| vec!["Error: git status failed".to_string()])
}

pub fn run_gitsl() -> Vec<String> {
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
        .unwrap_or_else(|_| vec!["Error: git log failed".to_string()])
}

pub fn run_show(hash: &str) -> Vec<String> {
    Command::new("git")
        .args(["show", "--color=always", "--stat", hash])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(String::from)
                .collect()
        })
        .unwrap_or_else(|_| vec!["Error: git show failed".to_string()])
}

pub fn extract_hash(line: &str) -> Option<String> {
    // Skip graph chars, find first hex run of 7+
    let clean = strip_ansi(line);
    let chars: Vec<char> = clean.chars().collect();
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
