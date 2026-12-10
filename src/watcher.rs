#![allow(dead_code)]
//! Fast git repository root resolution and lightweight filesystem signature watcher
//! covering both `.git` state (HEAD, index, refs, logs) and working-tree changes.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::UNIX_EPOCH;

const IGNORED_DIRS: &[&str] = &[
    ".git",
    ".jj",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".venv",
    "__pycache__",
    ".cache",
];

pub fn is_git_repo(dir: &str) -> bool {
    Command::new("git")
        .args(["rev-parse", "--is-inside-work-tree"])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn resolve_repo_root(dir: &str) -> String {
    if let Ok(out) = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return s;
            }
        }
    }
    fs::canonicalize(dir)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|_| dir.to_string())
}

pub fn resolve_git_dir(root: &str) -> PathBuf {
    if let Ok(out) = Command::new("git")
        .args(["rev-parse", "--git-dir"])
        .current_dir(root)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                let p = PathBuf::from(&s);
                return if p.is_absolute() {
                    p
                } else {
                    Path::new(root).join(p)
                };
            }
        }
    }
    Path::new(root).join(".git")
}

fn stat_sig(path: &Path) -> u64 {
    let Ok(meta) = fs::metadata(path) else {
        return 0;
    };
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    mtime ^ meta.len().wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

fn mix(acc: &mut u64, v: u64) {
    *acc = acc
        .wrapping_mul(6364136223846793005)
        .wrapping_add(v ^ 0x517cc1b727220a95);
}

/// Computes a fast signature over `.git` metadata + bounded working-tree directory mtimes
/// + tracked modified files, keeping scan time < 3ms on large repositories.
pub fn compute_fs_sig(root: &str, git_dir: &Path, tracked_dirty: &[String]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;

    // 1. Key `.git` files (HEAD, index, packed-refs, MERGE_HEAD, REBASE_HEAD, refs/stash)
    for rel in &[
        "HEAD",
        "index",
        "packed-refs",
        "MERGE_HEAD",
        "REBASE_HEAD",
        "CHERRY_PICK_HEAD",
        "logs/HEAD",
        "refs/stash",
    ] {
        mix(&mut hash, stat_sig(&git_dir.join(rel)));
    }

    // 2. Branch refs (shallow walk of refs/heads & refs/remotes)
    for sub in &["refs/heads", "refs/remotes"] {
        let dir = git_dir.join(sub);
        walk_dir_sig(&dir, 3, 200, &mut hash);
    }

    // 3. Working-tree shallow directory scan (depth <= 2, capped at 180 dirs)
    let root_path = Path::new(root);
    walk_dir_sig(root_path, 2, 180, &mut hash);

    // 4. Stat currently dirty/untracked files directly so saves trigger immediately
    for rel in tracked_dirty.iter().take(64) {
        mix(&mut hash, stat_sig(&root_path.join(rel)));
    }

    format!("{:016x}", hash)
}

fn walk_dir_sig(dir: &Path, max_depth: usize, max_entries: usize, acc: &mut u64) {
    let mut stack: Vec<(PathBuf, usize)> = vec![(dir.to_path_buf(), 0)];
    let mut seen = 0usize;

    while let Some((cur, depth)) = stack.pop() {
        mix(acc, stat_sig(&cur));
        let Ok(rd) = fs::read_dir(&cur) else { continue };
        for entry in rd.flatten() {
            seen += 1;
            if seen > max_entries {
                return;
            }
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if IGNORED_DIRS.iter().any(|&ig| ig == name_str) {
                continue;
            }
            let p = entry.path();
            mix(acc, stat_sig(&p));
            if depth < max_depth {
                if let Ok(ft) = entry.file_type() {
                    if ft.is_dir() {
                        stack.push((p, depth + 1));
                    }
                }
            }
        }
    }
}
