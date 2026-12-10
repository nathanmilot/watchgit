//! Git backend, working-copy/log/diff/reflog queries, async GitHub PR/CI badges,
//! and git action runners. All non-interactive child procs use Stdio::null() stdin.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::{Command, Stdio};

use crate::config::VIEW_PRESETS;
use crate::logger::{log_err, log_msg};

#[derive(Clone, Debug, Default)]
pub struct WcFile {
    pub path: String,
    pub index_status: char,
    pub worktree_status: char,
    pub is_conflict: bool,
    pub is_untracked: bool,
    pub added: usize,
    pub removed: usize,
    pub is_binary: bool,
    pub expanded_in_diff: bool,
    pub diff_lines: Vec<String>,
}

impl WcFile {
    pub fn is_staged(&self) -> bool {
        !self.is_untracked && self.index_status != '.' && self.index_status != ' '
    }

    pub fn is_unstaged(&self) -> bool {
        self.is_untracked || (self.worktree_status != '.' && self.worktree_status != ' ')
    }

    pub fn status_badge(&self) -> (&'static str, &'static str) {
        if self.is_conflict {
            ("U ", "\x1b[1;31m")
        } else if self.is_untracked {
            ("? ", "\x1b[38;5;245m")
        } else if self.is_staged() && self.is_unstaged() {
            ("MM", "\x1b[1;33m")
        } else if self.is_staged() {
            match self.index_status {
                'A' => ("A ", "\x1b[1;32m"),
                'D' => ("D ", "\x1b[1;31m"),
                'R' => ("R ", "\x1b[1;36m"),
                _ => ("M ", "\x1b[1;32m"),
            }
        } else {
            match self.worktree_status {
                'D' => (" D", "\x1b[31m"),
                'A' => (" A", "\x1b[32m"),
                _ => (" M", "\x1b[33m"),
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct LogEntry {
    pub graph: String,
    pub hash: String,
    pub short_hash: String,
    pub refs: Vec<String>,
    pub author: String,
    pub rel_date: String,
    pub subject: String,
    pub parent_count: usize,
    pub parents: Vec<String>,
    pub lane: usize,       // graph column the commit sits in
    pub run: usize, // id of the lane's life (one first-parent chain between a fork and its join)
    pub span_end: usize, // rows [self, span_end) hide when this commit is deep-folded
    pub span_count: usize, // commits inside that span, self included
    pub is_head: bool,
    pub is_stash: bool,
    pub is_connector_only: bool,
}

#[derive(Clone, Debug, Default)]
pub struct CommitFile {
    pub path: String,
    pub added: usize,
    pub removed: usize,
    pub is_binary: bool,
    pub diff_lines: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct CommitExpansion {
    pub hash: String,
    pub short_hash: String,
    pub author: String,
    pub date: String,
    pub refs: String,
    pub message_lines: Vec<String>,
    pub files: Vec<CommitFile>,
}

#[derive(Clone, Debug, Default)]
pub struct ReflogEntry {
    pub selector: String,
    pub short_hash: String,
    pub action: String,
    pub rel_date: String,
}

#[derive(Clone, Debug, Default)]
pub struct BranchEntry {
    pub is_current: bool,
    pub is_remote: bool,
    pub name: String,
    pub short_hash: String,
    pub track: String,
    pub rel_date: String,
    pub subject: String,
}

#[derive(Clone, Debug, Default)]
pub struct GhPrInfo {
    pub number: u64,
    pub review_decision: String, // APPROVED, CHANGES_REQUESTED, REVIEW_REQUIRED, ""
    pub checks_pass: usize,
    pub checks_fail: usize,
    pub checks_pending: usize,
    pub comments: usize,
    pub url: String,
}

#[derive(Clone, Debug, Default)]
pub struct RepoSnapshot {
    pub branch: String,
    pub upstream: String,
    pub head_oid: String,
    pub ahead: usize,
    pub behind: usize,
    pub in_progress_op: Option<String>,
    pub wc_files: Vec<WcFile>,
    pub log_entries: Vec<LogEntry>,
    pub stash_count: usize,
}

pub struct RepoState {
    pub repo_root: String,
    pub git_dir: std::path::PathBuf,
    pub workspace_name: String,
    pub branch: String,
    pub upstream: String,
    pub head_oid: String,
    pub ahead: usize,
    pub behind: usize,
    pub in_progress_op: Option<String>,
    pub wc_files: Vec<WcFile>,
    pub log_entries: Vec<LogEntry>,
    pub stash_count: usize,
    pub log_limit: usize,
    pub view_idx: usize,
    pub show_full_paths: bool,
    pub collapse_stacks: bool,
    pub collapse_all: bool,
    pub github_badges_enabled: bool,
    pub is_github_repo: bool,

    // Expansion caches
    pub expanded_diff_files: HashSet<String>,
    pub expanded_commits: HashMap<String, CommitExpansion>,
    pub expanded_commit_files: HashMap<String, HashSet<String>>,
    pub folded_stacks: HashSet<String>, // top short_hash of folded commits/runs
    pub unfolded_commits: HashSet<String>, // overrides when collapse_all is enabled
    pub folded_spans: HashSet<String>, // short_hashes deep-folded to `LogEntry::span_end` (side branches included)
    pub refs_expanded: HashSet<String>, // full hashes whose `+N` ref blocks are shown in full
    pub pr_by_branch: HashMap<String, GhPrInfo>,
    pub reflog: Vec<ReflogEntry>,
    pub branches: Vec<BranchEntry>,
}

impl RepoState {
    pub fn new(repo_root: &str, git_dir: std::path::PathBuf, limit: usize) -> Self {
        let workspace_name = Path::new(repo_root)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("repo")
            .to_string();
        let is_github_repo = detect_github_remote(repo_root);
        Self {
            repo_root: repo_root.to_string(),
            git_dir,
            workspace_name,
            branch: String::new(),
            upstream: String::new(),
            head_oid: String::new(),
            ahead: 0,
            behind: 0,
            in_progress_op: None,
            wc_files: Vec::new(),
            log_entries: Vec::new(),
            stash_count: 0,
            log_limit: limit.clamp(5, 500),
            view_idx: 0,
            show_full_paths: false,
            collapse_stacks: false,
            collapse_all: false,
            github_badges_enabled: is_github_repo,
            is_github_repo,
            expanded_diff_files: HashSet::new(),
            expanded_commits: HashMap::new(),
            expanded_commit_files: HashMap::new(),
            folded_stacks: HashSet::new(),
            unfolded_commits: HashSet::new(),
            folded_spans: HashSet::new(),
            refs_expanded: HashSet::new(),
            pr_by_branch: HashMap::new(),
            reflog: Vec::new(),
            branches: Vec::new(),
        }
    }

    pub fn current_view_key(&self) -> &'static str {
        VIEW_PRESETS
            .get(self.view_idx % VIEW_PRESETS.len())
            .map(|&(k, _)| k)
            .unwrap_or("default")
    }

    pub fn current_view_label(&self) -> &'static str {
        VIEW_PRESETS
            .get(self.view_idx % VIEW_PRESETS.len())
            .map(|&(_, l)| l)
            .unwrap_or("Default")
    }

    /// End (exclusive) of the stack headed by `log_entries[idx]`: the commits below it on its first-parent
    /// chain that carry no refs of their own. Any commit can head one, so a branch tip folds with its stack.
    /// `respect_overrides` stops at commits the user unfolded one by one.
    pub fn stack_end(&self, idx: usize, respect_overrides: bool) -> usize {
        let entries = &self.log_entries;
        let mut end = idx + 1;
        if entries[idx].is_stash {
            return end;
        }
        while end < entries.len() {
            let (prev, nxt) = (&entries[end - 1], &entries[end]);
            if nxt.is_connector_only
                || nxt.is_head
                || nxt.is_stash
                || !nxt.refs.is_empty()
                || nxt.parent_count != 1
                || prev.parents.first() != Some(&nxt.hash)
                || self.expanded_commits.contains_key(&nxt.hash)
                || (respect_overrides && self.unfolded_commits.contains(&nxt.short_hash))
            {
                break;
            }
            end += 1;
        }
        end
    }

    pub fn has_wc_changes(&self) -> bool {
        !self.wc_files.is_empty()
    }

    pub fn dirty_paths(&self) -> Vec<String> {
        self.wc_files.iter().map(|f| f.path.clone()).collect()
    }

    pub fn refresh_sync(&mut self) {
        let snap = fetch_repo_snapshot(
            &self.repo_root,
            &self.git_dir,
            self.log_limit,
            self.current_view_key(),
        );
        self.apply_snapshot(snap);
    }

    pub fn apply_snapshot(&mut self, mut snap: RepoSnapshot) {
        self.branch = snap.branch;
        self.upstream = snap.upstream;
        self.head_oid = snap.head_oid;
        self.ahead = snap.ahead;
        self.behind = snap.behind;
        self.in_progress_op = snap.in_progress_op;
        self.stash_count = snap.stash_count;
        self.log_entries = snap.log_entries;

        // Preserve expanded diff lines for still-dirty files
        let prev_diffs: HashMap<String, Vec<String>> = self
            .wc_files
            .drain(..)
            .filter(|f| f.expanded_in_diff)
            .map(|f| (f.path, f.diff_lines))
            .collect();

        for f in &mut snap.wc_files {
            if self.expanded_diff_files.contains(&f.path) {
                f.expanded_in_diff = true;
                if let Some(lines) = prev_diffs.get(&f.path) {
                    f.diff_lines = lines.clone();
                } else {
                    f.diff_lines = fetch_wc_file_diff(
                        &self.repo_root,
                        &f.path,
                        f.is_staged(),
                        f.is_unstaged(),
                        f.is_untracked,
                    );
                }
            }
        }
        self.wc_files = snap.wc_files;
    }

    pub fn resolve_commit_hash(&self, target: &str) -> Option<String> {
        if target == "HEAD" || target == "@" {
            if !self.head_oid.is_empty() {
                return Some(self.head_oid.clone());
            }
            return self
                .log_entries
                .iter()
                .find(|e| e.is_head)
                .map(|e| e.hash.clone());
        }
        self.log_entries
            .iter()
            .find(|e| !e.hash.is_empty() && (e.hash.starts_with(target) || e.short_hash == target))
            .map(|e| e.hash.clone())
    }
}

/// Unix time `refname` last moved (newest reflog entry); 0 when it has no reflog.
pub fn ref_moved_at(dir: &str, refname: &str) -> i64 {
    run_git_output(
        dir,
        &[
            "reflog",
            "show",
            "--date=unix",
            "--format=%gd",
            "-1",
            refname,
        ],
    )
    .and_then(|o| {
        o.trim()
            .rsplit_once("@{")?
            .1
            .strip_suffix('}')?
            .parse()
            .ok()
    })
    .unwrap_or(0)
}

/// Branch name Enter copies for a commit decorated with full `refs` (`--decorate=full`), if any.
/// `main`/`master` wins, else the branch that moved most recently. Within a branch the remote-tracking
/// name beats the local one (several remotes: `upstream`, then most recently moved, then `origin`).
pub fn pick_copy_ref(refs: &[String], moved_at: impl Fn(&str) -> i64) -> Option<String> {
    // (branch, remote or "" for local, full ref, moved_at)
    let mut cands: Vec<(&str, &str, &str, i64)> = Vec::new();
    for r in refs {
        let r = r.trim();
        let r = r.strip_prefix("HEAD -> ").unwrap_or(r);
        if let Some(b) = r.strip_prefix("refs/heads/") {
            cands.push((b, "", r, moved_at(r)));
        } else if let Some((remote, b)) = r
            .strip_prefix("refs/remotes/")
            .and_then(|x| x.split_once('/'))
        {
            if b != "HEAD" {
                cands.push((b, remote, r, moved_at(r)));
            }
        }
    }
    let group_key = |b: &str| {
        let newest = cands
            .iter()
            .filter(|c| c.0 == b)
            .map(|c| c.3)
            .max()
            .unwrap_or(0);
        (matches!(b, "main" | "master"), newest)
    };
    let branch = cands
        .iter()
        .map(|c| c.0)
        .max_by(|a, b| group_key(a).cmp(&group_key(b)).then(b.cmp(a)))?;
    let best = cands
        .iter()
        .filter(|c| c.0 == branch)
        .max_by_key(|c| (!c.1.is_empty(), c.1 == "upstream", c.3, c.1 == "origin"))?;
    let full = best.2;
    Some(
        full.strip_prefix("refs/heads/")
            .or_else(|| full.strip_prefix("refs/remotes/"))
            .unwrap_or(full)
            .to_string(),
    )
}

pub fn run_git_output(dir: &str, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        None
    }
}

pub fn run_git_action(dir: &str, args: &[&str]) -> Result<String, String> {
    log_msg("git", &format!("git {}", args.join(" ")));
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Failed to spawn git: {}", e))?;

    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if out.status.success() {
        let summary = if !stdout.is_empty() {
            stdout.lines().next().unwrap_or("ok").to_string()
        } else if !stderr.is_empty() {
            stderr.lines().next().unwrap_or("ok").to_string()
        } else {
            "ok".to_string()
        };
        log_msg("git", &format!("ok: {}", summary));
        Ok(summary)
    } else {
        let err = if !stderr.is_empty() {
            stderr.lines().next().unwrap_or("git failed").to_string()
        } else if !stdout.is_empty() {
            stdout.lines().next().unwrap_or("git failed").to_string()
        } else {
            format!("git exited with {}", out.status)
        };
        log_err("git", &format!("err ({}): {}", args.join(" "), err));
        Err(err)
    }
}

pub fn detect_in_progress_op(git_dir: &Path) -> Option<String> {
    if git_dir.join("rebase-merge").exists() || git_dir.join("rebase-apply").exists() {
        Some("REBASING".to_string())
    } else if git_dir.join("MERGE_HEAD").exists() {
        Some("MERGING".to_string())
    } else if git_dir.join("CHERRY_PICK_HEAD").exists() {
        Some("CHERRY-PICK".to_string())
    } else if git_dir.join("BISECT_LOG").exists() {
        Some("BISECTING".to_string())
    } else {
        None
    }
}

pub fn detect_github_remote(dir: &str) -> bool {
    let Some(url) = run_git_output(dir, &["remote", "get-url", "origin"]) else {
        return false;
    };
    if !url.contains("github.com") {
        return false;
    }
    Command::new("gh")
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub(crate) fn parse_numstat(raw: &str) -> HashMap<String, (usize, usize, bool)> {
    let mut map = HashMap::new();
    for line in raw.lines() {
        let parts: Vec<&str> = line.splitn(3, '\t').collect();
        if parts.len() != 3 {
            continue;
        }
        let path = parts[2].trim().to_string();
        if parts[0] == "-" || parts[1] == "-" {
            map.insert(path, (0, 0, true));
        } else {
            let add = parts[0].parse::<usize>().unwrap_or(0);
            let del = parts[1].parse::<usize>().unwrap_or(0);
            let entry = map.entry(path).or_insert((0, 0, false));
            entry.0 += add;
            entry.1 += del;
        }
    }
    map
}

pub fn fetch_repo_snapshot(
    dir: &str,
    git_dir: &Path,
    limit: usize,
    view_key: &str,
) -> RepoSnapshot {
    let mut snap = RepoSnapshot {
        in_progress_op: detect_in_progress_op(git_dir),
        ..Default::default()
    };

    // 1. Parse `git -c core.quotepath=false status --porcelain=v2 --branch`
    if let Some(raw) = run_git_output(
        dir,
        &[
            "-c",
            "core.quotepath=false",
            "status",
            "--porcelain=v2",
            "--branch",
        ],
    ) {
        for line in raw.lines() {
            if let Some(rest) = line.strip_prefix("# branch.head ") {
                snap.branch = rest.trim().to_string();
            } else if let Some(rest) = line.strip_prefix("# branch.oid ") {
                let oid = rest.trim();
                if oid != "(initial)" {
                    snap.head_oid = oid.to_string();
                }
            } else if let Some(rest) = line.strip_prefix("# branch.upstream ") {
                snap.upstream = rest.trim().to_string();
            } else if let Some(rest) = line.strip_prefix("# branch.ab ") {
                for tok in rest.split_whitespace() {
                    if let Some(a) = tok.strip_prefix('+') {
                        snap.ahead = a.parse().unwrap_or(0);
                    } else if let Some(b) = tok.strip_prefix('-') {
                        snap.behind = b.parse().unwrap_or(0);
                    }
                }
            } else if let Some(rest) = line.strip_prefix("1 ") {
                // 1 XY sub mH mI mW hH hI path
                let mut iter = rest.splitn(8, ' ');
                let xy = iter.next().unwrap_or("..");
                let path = iter.nth(6).unwrap_or("").to_string();
                let mut chs = xy.chars();
                let x = chs.next().unwrap_or('.');
                let y = chs.next().unwrap_or('.');
                if !path.is_empty() {
                    snap.wc_files.push(WcFile {
                        path,
                        index_status: x,
                        worktree_status: y,
                        ..Default::default()
                    });
                }
            } else if let Some(rest) = line.strip_prefix("2 ") {
                // 2 XY sub mH mI mW hH hI Xscore path\torigPath
                let mut iter = rest.splitn(9, ' ');
                let xy = iter.next().unwrap_or("..");
                let path_pair = iter.nth(7).unwrap_or("");
                let mut pp = path_pair.splitn(2, '\t');
                let path = pp.next().unwrap_or("").to_string();
                let mut chs = xy.chars();
                let x = chs.next().unwrap_or('.');
                let y = chs.next().unwrap_or('.');
                if !path.is_empty() {
                    snap.wc_files.push(WcFile {
                        path,
                        index_status: x,
                        worktree_status: y,
                        ..Default::default()
                    });
                }
            } else if let Some(rest) = line.strip_prefix("u ") {
                // Unmerged conflict entry
                let mut iter = rest.splitn(10, ' ');
                let xy = iter.next().unwrap_or("UU");
                let path = iter.nth(8).unwrap_or("").to_string();
                let mut chs = xy.chars();
                let x = chs.next().unwrap_or('U');
                let y = chs.next().unwrap_or('U');
                if !path.is_empty() {
                    snap.wc_files.push(WcFile {
                        path,
                        index_status: x,
                        worktree_status: y,
                        is_conflict: true,
                        ..Default::default()
                    });
                }
            } else if let Some(rest) = line.strip_prefix("? ") {
                let path = rest.trim().to_string();
                if !path.is_empty() {
                    snap.wc_files.push(WcFile {
                        path,
                        index_status: '?',
                        worktree_status: '?',
                        is_untracked: true,
                        ..Default::default()
                    });
                }
            }
        }
    }

    // 2. Merge diff --numstat (unstaged + staged) into wc_files
    if !snap.wc_files.is_empty() {
        let mut stats = HashMap::<String, (usize, usize, bool)>::new();
        for cmd in &[
            &["-c", "core.quotepath=false", "diff", "--numstat"][..],
            &[
                "-c",
                "core.quotepath=false",
                "diff",
                "--cached",
                "--numstat",
            ][..],
        ] {
            if let Some(raw) = run_git_output(dir, cmd) {
                for (p, (a, d, b)) in parse_numstat(&raw) {
                    let e = stats.entry(p).or_insert((0, 0, false));
                    e.0 += a;
                    e.1 += d;
                    e.2 |= b;
                }
            }
        }
        for f in &mut snap.wc_files {
            if let Some(&(a, d, b)) = stats.get(&f.path) {
                f.added = a;
                f.removed = d;
                f.is_binary = b;
            } else if f.is_untracked {
                let full = Path::new(dir).join(&f.path);
                if let Ok(meta) = std::fs::metadata(&full) {
                    if meta.is_file() && meta.len() <= 512 * 1024 {
                        if let Ok(bytes) = std::fs::read(&full) {
                            if bytes.contains(&0) {
                                f.is_binary = true;
                            } else {
                                f.added = if bytes.is_empty() {
                                    0
                                } else {
                                    bytes.iter().filter(|&&b| b == b'\n').count().max(1)
                                };
                            }
                        }
                    }
                }
            }
        }
    }

    // 3. Stash count
    if let Some(raw) = run_git_output(dir, &["stash", "list"]) {
        snap.stash_count = raw.lines().filter(|l| !l.trim().is_empty()).count();
    }

    // 4. Git graph log
    snap.log_entries = fetch_log_entries(dir, limit, view_key, &snap.head_oid);
    snap
}

pub fn fetch_log_entries(dir: &str, limit: usize, view_key: &str, head_oid: &str) -> Vec<LogEntry> {
    if view_key == "stashes" {
        let Some(raw) = run_git_output(
            dir,
            &["stash", "list", "--format=%gd\x1f%h\x1f%an\x1f%cr\x1f%gs"],
        ) else {
            return Vec::new();
        };
        return raw
            .lines()
            .take(limit)
            .filter_map(|line| {
                let parts: Vec<&str> = line.split('\x1f').collect();
                if parts.len() < 5 {
                    return None;
                }
                Some(LogEntry {
                    graph: "\x1b[33m*\x1b[0m ".to_string(),
                    hash: parts[0].to_string(),
                    short_hash: parts[0].to_string(),
                    refs: vec![parts[1].to_string()],
                    author: parts[2].to_string(),
                    rel_date: parts[3].to_string(),
                    subject: parts[4].to_string(),
                    parent_count: 1,
                    parents: vec![],
                    lane: 0,
                    run: 0,
                    span_end: 0,
                    span_count: 0,
                    is_head: false,
                    is_stash: true,
                    is_connector_only: false,
                })
            })
            .collect();
    }

    let limit_str = limit.to_string();
    let fmt = "--pretty=format:\x1f%H\x1f%h\x1f%D\x1f%an\x1f%cr\x1f%s\x1f%P";
    let mut args: Vec<String> = vec![
        "log".to_string(),
        // Lanes are drawn by `lanes::layout` from %P (rewritten parents under simplified views);
        // it needs children before parents.
        "--topo-order".to_string(),
        "--parents".to_string(),
        "--decorate=full".to_string(),
        "-n".to_string(),
        limit_str,
        fmt.to_string(),
    ];

    match view_key {
        "mine" => {
            if let Some(me) = run_git_output(dir, &["config", "user.email"])
                .or_else(|| run_git_output(dir, &["config", "user.name"]))
            {
                let trimmed = me.trim();
                if !trimmed.is_empty() {
                    args.push(format!("--author={}", trimmed));
                }
            }
            args.push("--all".to_string());
        }
        "branches" => {
            args.push("--branches".to_string());
            args.push("--simplify-by-decoration".to_string());
        }
        "all" => {
            args.push("--all".to_string());
        }
        // HEAD's history plus local branches, so forks off it are visible.
        "default" => {
            args.push("HEAD".to_string());
            args.push("--branches".to_string());
        }
        "conflicts" => {
            args.push("--merge".to_string());
        }
        _ => {}
    }

    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let Some(raw) = run_git_output(dir, &arg_refs) else {
        return Vec::new();
    };

    let mut entries = Vec::new();
    for line in raw.lines() {
        if let Some(sep_pos) = line.find('\x1f') {
            let graph = line[..sep_pos].to_string();
            let rest = &line[sep_pos + 1..];
            let parts: Vec<&str> = rest.split('\x1f').collect();
            if parts.len() >= 7 {
                let hash = parts[0].to_string();
                let short_hash = parts[1].to_string();
                let refs: Vec<String> = parts[2]
                    .split(',')
                    .map(|r| r.trim().to_string())
                    .filter(|r| !r.is_empty())
                    .collect();
                let is_head = (!head_oid.is_empty() && hash == head_oid)
                    || refs.iter().any(|r| r.starts_with("HEAD ->") || r == "HEAD");
                let parents: Vec<String> =
                    parts[6].split_whitespace().map(str::to_string).collect();
                let parent_count = parents.len();
                entries.push(LogEntry {
                    graph,
                    hash,
                    short_hash,
                    refs,
                    author: parts[3].to_string(),
                    rel_date: parts[4].to_string(),
                    subject: parts[5].to_string(),
                    parent_count,
                    parents,
                    lane: 0,
                    run: 0,
                    span_end: 0,
                    span_count: 0,
                    is_head,
                    is_stash: false,
                    is_connector_only: false,
                });
            }
        } else if !line.trim().is_empty() {
            entries.push(LogEntry {
                graph: line.to_string(),
                is_connector_only: true,
                ..Default::default()
            });
        }
    }
    crate::lanes::layout(entries)
}

pub fn fetch_wc_file_diff(
    dir: &str,
    path: &str,
    staged: bool,
    unstaged: bool,
    untracked: bool,
) -> Vec<String> {
    if untracked {
        let full = Path::new(dir).join(path);
        if let Ok(bytes) = std::fs::read(&full) {
            if bytes.contains(&0) {
                return vec!["\x1b[2m(binary untracked file)\x1b[0m".to_string()];
            }
            let text = String::from_utf8_lossy(&bytes);
            let mut out: Vec<String> = text
                .lines()
                .take(200)
                .map(|l| format!("\x1b[32m+{}\x1b[0m", l))
                .collect();
            if text.lines().count() > 200 {
                out.push("\x1b[2m… (truncated at 200 lines)\x1b[0m".to_string());
            }
            return out;
        }
        return Vec::new();
    }

    let raw = if staged && unstaged {
        run_git_output(dir, &["diff", "HEAD", "--color=always", "--", path])
    } else if staged {
        run_git_output(dir, &["diff", "--cached", "--color=always", "--", path])
    } else {
        run_git_output(dir, &["diff", "--color=always", "--", path])
    };

    filter_diff_hunk_lines(raw.unwrap_or_default())
}

pub fn fetch_commit_expansion(dir: &str, hash: &str) -> CommitExpansion {
    let mut exp = CommitExpansion {
        hash: hash.to_string(),
        short_hash: hash.chars().take(7).collect(),
        ..Default::default()
    };

    if let Some(meta) = run_git_output(
        dir,
        &[
            "show",
            "--no-patch",
            "--date=short",
            "--format=%H\x1f%h\x1f%an <%ae>\x1f%ad\x1f%D\x1f%B",
            hash,
        ],
    ) {
        let parts: Vec<&str> = meta.splitn(6, '\x1f').collect();
        if parts.len() >= 6 {
            exp.hash = parts[0].trim().to_string();
            exp.short_hash = parts[1].trim().to_string();
            exp.author = parts[2].trim().to_string();
            exp.date = parts[3].trim().to_string();
            exp.refs = parts[4].trim().to_string();
            exp.message_lines = parts[5].trim_end().lines().map(|l| l.to_string()).collect();
        }
    }

    if let Some(stat_raw) = run_git_output(
        dir,
        &[
            "-c",
            "core.quotepath=false",
            "show",
            "--numstat",
            "--format=",
            hash,
        ],
    ) {
        for line in stat_raw.lines() {
            let parts: Vec<&str> = line.splitn(3, '\t').collect();
            if parts.len() != 3 {
                continue;
            }
            let is_binary = parts[0] == "-" || parts[1] == "-";
            exp.files.push(CommitFile {
                path: parts[2].trim().to_string(),
                added: parts[0].parse().unwrap_or(0),
                removed: parts[1].parse().unwrap_or(0),
                is_binary,
                diff_lines: Vec::new(),
            });
        }
    }

    exp
}

pub fn fetch_commit_file_diff(dir: &str, hash: &str, path: &str) -> Vec<String> {
    let raw = run_git_output(
        dir,
        &["show", "--color=always", "--format=", hash, "--", path],
    )
    .unwrap_or_default();
    filter_diff_hunk_lines(raw)
}

fn filter_diff_hunk_lines(raw: String) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_hunk = false;
    for line in raw.lines() {
        let plain = crate::ansi::strip_ansi(line);
        if plain.starts_with("@@") {
            in_hunk = true;
            out.push(line.to_string());
        } else if in_hunk {
            out.push(line.to_string());
            if out.len() >= 250 {
                out.push("\x1b[2m… (diff truncated at 250 lines)\x1b[0m".to_string());
                break;
            }
        } else if plain.starts_with("Binary files") {
            out.push(format!("\x1b[2m{}\x1b[0m", plain));
        }
    }
    out
}

pub fn fetch_reflog(dir: &str, limit: usize) -> Vec<ReflogEntry> {
    let limit_s = limit.to_string();
    let Some(raw) = run_git_output(
        dir,
        &["reflog", "-n", &limit_s, "--format=%gd\x1f%h\x1f%gs\x1f%cr"],
    ) else {
        return Vec::new();
    };
    raw.lines()
        .filter_map(|l| {
            let p: Vec<&str> = l.split('\x1f').collect();
            if p.len() < 4 {
                return None;
            }
            Some(ReflogEntry {
                selector: p[0].to_string(),
                short_hash: p[1].to_string(),
                action: p[2].to_string(),
                rel_date: p[3].to_string(),
            })
        })
        .collect()
}

pub fn fetch_branches(dir: &str) -> Vec<BranchEntry> {
    let Some(raw) = run_git_output(
        dir,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(HEAD)\x1f%(refname)\x1f%(refname:short)\x1f%(objectname:short)\x1f%(upstream:track,nobracket)\x1f%(committerdate:relative)\x1f%(subject)",
            "refs/heads",
            "refs/remotes",
        ],
    ) else {
        return Vec::new();
    };

    let mut local = Vec::new();
    let mut remote = Vec::new();
    for line in raw.lines() {
        let p: Vec<&str> = line.split('\x1f').collect();
        if p.len() < 7 {
            continue;
        }
        let full_ref = p[1];
        let name = p[2].to_string();
        if full_ref.ends_with("/HEAD") || name.ends_with("/HEAD") {
            continue;
        }
        let is_remote = full_ref.starts_with("refs/remotes/");
        let entry = BranchEntry {
            is_current: p[0].trim() == "*",
            is_remote,
            name,
            short_hash: p[3].to_string(),
            track: p[4].trim().to_string(),
            rel_date: p[5].to_string(),
            subject: p[6].to_string(),
        };
        if is_remote {
            remote.push(entry);
        } else {
            local.push(entry);
        }
    }
    // Current branch first, then other local branches, then remotes
    local.sort_by_key(|b| !b.is_current);
    local.extend(remote);
    local
}

/// Async GitHub PR / CI badge fetch via `gh` CLI (zero external JSON crate).
pub fn fetch_github_prs(dir: &str) -> HashMap<String, GhPrInfo> {
    let Ok(out) = Command::new("gh")
        .args([
            "pr",
            "list",
            "--state",
            "open",
            "--limit",
            "30",
            "--json",
            "number,headRefName,reviewDecision,url,comments,statusCheckRollup",
        ])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return HashMap::new();
    };
    if !out.status.success() {
        return HashMap::new();
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    parse_github_prs_json(&raw)
}

pub(crate) fn parse_github_prs_json(raw: &str) -> HashMap<String, GhPrInfo> {
    let mut map = HashMap::new();
    for obj in split_top_level_json_objects(raw) {
        let number = json_u64(obj, "number").unwrap_or(0);
        let branch = json_str(obj, "headRefName").unwrap_or_default();
        if number == 0 || branch.is_empty() {
            continue;
        }
        let review_decision = json_str(obj, "reviewDecision").unwrap_or_default();
        let url = json_str(obj, "url").unwrap_or_default();
        let comments = count_json_array_items(obj, "comments");

        let mut checks_pass = 0;
        let mut checks_fail = 0;
        let mut checks_pending = 0;
        if let Some(arr) = extract_json_array(obj, "statusCheckRollup") {
            for chk in split_top_level_json_objects(arr) {
                let concl = json_str(chk, "conclusion").unwrap_or_default();
                let status = json_str(chk, "status").unwrap_or_default();
                match concl.as_str() {
                    "SUCCESS" | "NEUTRAL" | "SKIPPED" => checks_pass += 1,
                    "FAILURE" | "TIMED_OUT" | "CANCELLED" | "ACTION_REQUIRED" => checks_fail += 1,
                    _ => {
                        if status == "IN_PROGRESS" || status == "QUEUED" || status == "PENDING" {
                            checks_pending += 1;
                        }
                    }
                }
            }
        }

        map.insert(
            branch,
            GhPrInfo {
                number,
                review_decision,
                checks_pass,
                checks_fail,
                checks_pending,
                comments,
                url,
            },
        );
    }
    map
}

fn split_top_level_json_objects(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut in_str = false;
    let mut esc = false;
    let mut start = None;

    for (i, &b) in bytes.iter().enumerate() {
        if in_str {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => {
                if depth == 0 {
                    start = Some(i);
                }
                depth += 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    if let Some(st) = start.take() {
                        out.push(&s[st..=i]);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Finds `"key":` at top level (`depth == 1`) of a JSON object and returns the trimmed value slice.
fn find_top_level_key<'a>(obj: &'a str, key: &str) -> Option<&'a str> {
    let bytes = obj.as_bytes();
    let mut depth = 0usize;
    let mut i = 0usize;

    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let str_start = i + 1;
                i += 1;
                let mut esc = false;
                while i < bytes.len() {
                    if esc {
                        esc = false;
                    } else if bytes[i] == b'\\' {
                        esc = true;
                    } else if bytes[i] == b'"' {
                        break;
                    }
                    i += 1;
                }
                if i >= bytes.len() {
                    return None;
                }
                let raw_key = &obj[str_start..i];
                i += 1; // consume closing '"'
                if depth == 1 && raw_key == key {
                    let mut j = i;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b':' {
                        return Some(obj[j + 1..].trim_start());
                    }
                }
            }
            b'{' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
    None
}

fn parse_json_str(rest: &str) -> Option<String> {
    if !rest.starts_with('"') {
        return None;
    }
    let mut out = String::new();
    let mut chars = rest[1..].chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => {
                let esc = chars.next()?;
                match esc {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '/' => out.push('/'),
                    'b' => out.push('\x08'),
                    'f' => out.push('\x0c'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    'u' => {
                        let hex: String = chars.by_ref().take(4).collect();
                        if hex.len() == 4 {
                            if let Some(ch) =
                                u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
                            {
                                out.push(ch);
                            }
                        }
                    }
                    other => out.push(other),
                }
            }
            other => out.push(other),
        }
    }
    None
}

fn json_str(obj: &str, key: &str) -> Option<String> {
    let rest = find_top_level_key(obj, key)?;
    parse_json_str(rest)
}

fn json_u64(obj: &str, key: &str) -> Option<u64> {
    let rest = find_top_level_key(obj, key)?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn extract_json_array<'a>(obj: &'a str, key: &str) -> Option<&'a str> {
    let rest = find_top_level_key(obj, key)?;
    if !rest.starts_with('[') {
        return None;
    }
    let mut depth = 0usize;
    let mut in_str = false;
    let mut esc = false;
    for (i, b) in rest.as_bytes().iter().enumerate() {
        if in_str {
            if esc {
                esc = false;
            } else if *b == b'\\' {
                esc = true;
            } else if *b == b'"' {
                in_str = false;
            }
            continue;
        }
        match *b {
            b'"' => in_str = true,
            b'[' => depth += 1,
            b']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(&rest[..=i]);
                }
            }
            _ => {}
        }
    }
    None
}

fn count_json_array_items(obj: &str, key: &str) -> usize {
    extract_json_array(obj, key)
        .map(|a| split_top_level_json_objects(a).len())
        .unwrap_or(0)
}
