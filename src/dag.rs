//! Visual grammar helpers: smart path disambiguation, scaled diff stat meters,
//! section headers, framed working-copy box, commit rows with PR/CI badges,
//! and gutter-aligned commit expansion drawers.

use std::collections::{HashMap, HashSet};

use crate::ansi::{strip_ansi, truncate_ansi_ellipsis, v_len, wrap_ansi, RESET};
use crate::git::{CommitExpansion, GhPrInfo, LogEntry, RepoState, WcFile};
use crate::theme::Theme;
use crate::tui::ScreenLine;

/// Compute smart short display names: basename by default, expanding only enough
/// parent segments to disambiguate collisions. When `show_full` is true, returns
/// full repo-relative paths unchanged.
pub fn compute_display_names(paths: &[String], show_full: bool) -> HashMap<String, String> {
    let mut result = HashMap::with_capacity(paths.len());
    if show_full {
        for p in paths {
            result.insert(p.clone(), p.clone());
        }
        return result;
    }

    let split_parts: Vec<(&String, bool, Vec<&str>)> = paths
        .iter()
        .map(|p| {
            let is_dir = p.ends_with('/');
            let trimmed = p.trim_end_matches('/');
            (p, is_dir, trimmed.split('/').collect())
        })
        .collect();

    let mut depth: HashMap<&String, usize> = paths.iter().map(|p| (p, 1usize)).collect();

    loop {
        let mut buckets: HashMap<String, Vec<&String>> = HashMap::new();
        for (p, is_dir, parts) in &split_parts {
            let d = *depth.get(p).unwrap_or(&1);
            let start = parts.len().saturating_sub(d);
            let mut label = parts[start..].join("/");
            if *is_dir {
                label.push('/');
            }
            buckets.entry(label).or_default().push(p);
        }

        let mut progressed = false;
        for (_, group) in buckets {
            if group.len() > 1 {
                for p in group {
                    let max_d = p.trim_end_matches('/').split('/').count();
                    let cur = depth.entry(p).or_insert(1);
                    if *cur < max_d {
                        *cur += 1;
                        progressed = true;
                    }
                }
            }
        }
        if !progressed {
            break;
        }
    }

    for (p, is_dir, parts) in split_parts {
        let d = *depth.get(p).unwrap_or(&1);
        let start = parts.len().saturating_sub(d);
        let mut label = parts[start..].join("/");
        if is_dir {
            label.push('/');
        }
        result.insert(p.clone(), label);
    }
    result
}

/// Format right-aligned change count + scaled colored `+`/`-` bar.
pub fn scale_stat_meter(added: usize, removed: usize, is_binary: bool, max_bar: usize) -> String {
    if is_binary {
        return "\x1b[2mbin\x1b[0m".to_string();
    }
    let total = added + removed;
    if total == 0 {
        return "\x1b[2m  0\x1b[0m".to_string();
    }
    let bar_w = total.min(max_bar.max(1));
    let plus_w = if added == 0 {
        0
    } else if removed == 0 {
        bar_w
    } else {
        ((added * bar_w) / total)
            .max(1)
            .min(bar_w.saturating_sub(1).max(1))
    };
    let minus_w = bar_w.saturating_sub(plus_w);
    format!(
        "\x1b[38;5;245m{:>4}\x1b[0m \x1b[32m{}\x1b[31m{}\x1b[0m",
        total,
        "+".repeat(plus_w),
        "-".repeat(minus_w)
    )
}

/// Format a collapsible top-level section header (`1:Status`, `2:Diff`, `3:Log`).
pub fn format_section_header(
    label: &str,
    badge: &str,
    collapsed: bool,
    cols: usize,
    theme: &Theme,
) -> String {
    let chev = if collapsed {
        format!("{}▸{}", theme.chevron_closed_fg, RESET)
    } else {
        format!("{}▾{}", theme.chevron_open_fg, RESET)
    };
    let title_part = if badge.is_empty() {
        format!(
            "{}──{} {}{}{} ",
            theme.section_line_fg, RESET, theme.section_title_fg, label, RESET
        )
    } else {
        format!(
            "{}──{} {}{}{} {} ",
            theme.section_line_fg, RESET, theme.section_title_fg, label, RESET, badge
        )
    };
    let right_part = format!(" {} {}─{}", chev, theme.section_line_fg, RESET);
    let used = v_len(&title_part) + v_len(&right_part);
    let fill = cols.saturating_sub(used).max(1);
    format!(
        "{}{}{}{}{}",
        title_part,
        theme.section_line_fg,
        "─".repeat(fill),
        RESET,
        right_part
    )
}

/// Format GitHub PR/CI pills for a branch if present.
pub fn format_pr_badges(pr: &GhPrInfo) -> String {
    let mut pills = Vec::new();
    pills.push(format!("\x1b[1;38;2;59;120;255mPR #{}\x1b[0m", pr.number));
    match pr.review_decision.as_str() {
        "APPROVED" => pills.push("\x1b[48;2;19;161;14;38;2;12;12;12;1m LGTM \x1b[0m".to_string()),
        "CHANGES_REQUESTED" => pills.push("\x1b[48;5;160;38;5;255;1m ⚠ Chg \x1b[0m".to_string()),
        "REVIEW_REQUIRED" => pills.push("\x1b[38;5;220m[⏳ Rev]\x1b[0m".to_string()),
        _ => {}
    }
    if pr.checks_fail > 0 {
        pills.push(format!("\x1b[1;31m[✗ {}]\x1b[0m", pr.checks_fail));
    } else if pr.checks_pending > 0 {
        pills.push(format!("\x1b[33m[⏳ {}]\x1b[0m", pr.checks_pending));
    } else if pr.checks_pass > 0 {
        pills.push(format!("\x1b[32m[✓ {}]\x1b[0m", pr.checks_pass));
    }
    if pr.comments > 0 {
        pills.push(format!("\x1b[36m[💬 {}]\x1b[0m", pr.comments));
    }
    pills.join(" ")
}

/// Framed working-copy header box (`┌───╮` ... `╰───╯`) at top of Status section.
pub fn format_wc_header_box(repo: &RepoState, cols: usize, theme: &Theme) -> Vec<String> {
    let inner_w = cols.saturating_sub(4).max(16);
    let bdr = theme.head_box_border_fg;

    let branch_disp = if repo.branch.is_empty() {
        "(detached)".to_string()
    } else {
        repo.branch.clone()
    };

    let mut summary_parts = Vec::new();
    summary_parts.push(format!("\x1b[1;38;2;19;161;14m{}\x1b[0m", branch_disp));

    if !repo.upstream.is_empty() {
        let mut ab = String::new();
        if repo.ahead > 0 {
            ab.push_str(&format!("\x1b[32m↑{}\x1b[0m", repo.ahead));
        }
        if repo.behind > 0 {
            if !ab.is_empty() {
                ab.push(' ');
            }
            ab.push_str(&format!("\x1b[31m↓{}\x1b[0m", repo.behind));
        }
        if !ab.is_empty() {
            summary_parts.push(ab);
        }
    }

    if let Some(ref op) = repo.in_progress_op {
        summary_parts.push(format!("\x1b[48;5;160;38;5;255;1m {} \x1b[0m", op));
    }

    let staged = repo.wc_files.iter().filter(|f| f.is_staged()).count();
    let unstaged = repo
        .wc_files
        .iter()
        .filter(|f| f.is_unstaged() && !f.is_untracked)
        .count();
    let untracked = repo.wc_files.iter().filter(|f| f.is_untracked).count();
    let conflicts = repo.wc_files.iter().filter(|f| f.is_conflict).count();

    if conflicts > 0 {
        summary_parts.push(format!(
            "\x1b[48;5;160;38;5;255;1m ⚡ {} CONFLICT \x1b[0m",
            conflicts
        ));
    }
    if staged > 0 {
        summary_parts.push(format!("\x1b[32m+{} staged\x1b[0m", staged));
    }
    if unstaged > 0 {
        summary_parts.push(format!("\x1b[33m~{} mod\x1b[0m", unstaged));
    }
    if untracked > 0 {
        summary_parts.push(format!("\x1b[38;5;245m?{} new\x1b[0m", untracked));
    }
    if repo.wc_files.is_empty() {
        summary_parts.push("\x1b[2mworking tree clean\x1b[0m".to_string());
    }
    if repo.stash_count > 0 {
        summary_parts.push(format!("\x1b[36m⚑ {} stash\x1b[0m", repo.stash_count));
    }
    if let Some(pr) = repo.pr_by_branch.get(&repo.branch) {
        summary_parts.push(format_pr_badges(pr));
    }

    let body = truncate_ansi_ellipsis(&summary_parts.join("  "), inner_w);
    let pad = inner_w.saturating_sub(v_len(&body));

    let top = format!("{}┌{}╮{}", bdr, "─".repeat(inner_w + 2), RESET);
    let mid = format!(
        "{}│{} {}{} {}│{}",
        bdr,
        RESET,
        body,
        " ".repeat(pad),
        bdr,
        RESET
    );
    let bot = format!("{}╰{}╯{}", bdr, "─".repeat(inner_w + 2), RESET);
    vec![top, mid, bot]
}

/// Format a working-copy file row with aligned stat meter.
pub fn format_wc_file_row(
    f: &WcFile,
    display_name: &str,
    expanded: bool,
    cols: usize,
    theme: &Theme,
) -> String {
    let (badge, bcol) = f.status_badge();
    let chev = if expanded {
        format!("{}▾{}", theme.chevron_open_fg, RESET)
    } else {
        format!("{}▸{}", theme.chevron_closed_fg, RESET)
    };
    let bar_w = if cols >= 90 {
        12
    } else if cols >= 60 {
        8
    } else {
        5
    };
    let meter = scale_stat_meter(f.added, f.removed, f.is_binary, bar_w);
    let meter_w = v_len(&meter);

    let left_prefix = format!("  {} {}{}{} ", chev, bcol, badge, RESET);
    let left_prefix_w = v_len(&left_prefix);
    let max_name = cols.saturating_sub(left_prefix_w + meter_w + 3).max(8);
    let name_disp = truncate_ansi_ellipsis(display_name, max_name);
    let name_w = v_len(&name_disp);
    let gap = cols
        .saturating_sub(left_prefix_w + name_w + meter_w + 1)
        .max(1);

    format!(
        "{}{}{}{}{}",
        left_prefix,
        name_disp,
        " ".repeat(gap),
        meter,
        RESET
    )
}

/// Convert git's ANSI-colored ASCII graph prefix (`*`, `|`, `/`, `\`, `_`, `-`)
/// into crisp jj-style rounded Unicode DAG glyphs (`@`, `◯`, `◆`, `●`, `│`, `├`, `╮`, `╯`, `╭`, `╰`, `─`, `╱`, `╲`)
/// while preserving all ANSI color escapes and column alignment.
pub fn style_jj_graph(graph: &str, is_head: bool, is_merge: bool, is_stash: bool) -> String {
    // First tokenize into (pre_ansi, char) pairs so we can inspect adjacent visible chars
    // for branch/merge junctions (`|\`, `|/`, `| \`, `| /`, `/|`, `\|`) without losing ANSI codes.
    let bytes = graph.as_bytes();
    let mut cells: Vec<(String, char)> = Vec::with_capacity(graph.len());
    let mut pending_ansi = String::new();
    let mut i = 0;
    while i < bytes.len() {
        if let Some(next) = crate::ansi::skip_ansi_escape(bytes, i) {
            pending_ansi.push_str(&graph[i..next]);
            i = next;
            continue;
        }
        let ch = graph[i..].chars().next().unwrap();
        i += ch.len_utf8();
        cells.push((std::mem::take(&mut pending_ansi), ch));
    }

    let mut out = String::with_capacity(graph.len() + 24);
    let n = cells.len();
    let mut k = 0;
    while k < n {
        let (ref pre, ch) = cells[k];
        out.push_str(pre);

        // 3-char junctions: `| \` -> `├─╮`, `| /` -> `├─╯`
        if ch == '|' && k + 2 < n && cells[k + 1].1 == ' ' && cells[k + 2].1 == '\\' {
            out.push('├');
            out.push_str(&cells[k + 1].0);
            out.push('─');
            out.push_str(&cells[k + 2].0);
            out.push('╮');
            k += 3;
            continue;
        }
        if ch == '|' && k + 2 < n && cells[k + 1].1 == ' ' && cells[k + 2].1 == '/' {
            out.push('├');
            out.push_str(&cells[k + 1].0);
            out.push('─');
            out.push_str(&cells[k + 2].0);
            out.push('╯');
            k += 3;
            continue;
        }
        // 2-char junctions: `|\` -> `├╮`, `|/` -> `├╯`, `/|` -> `╭┤`, `\|` -> `╰┤`
        if ch == '|' && k + 1 < n && cells[k + 1].1 == '\\' {
            out.push('├');
            out.push_str(&cells[k + 1].0);
            out.push('╮');
            k += 2;
            continue;
        }
        if ch == '|' && k + 1 < n && cells[k + 1].1 == '/' {
            out.push('├');
            out.push_str(&cells[k + 1].0);
            out.push('╯');
            k += 2;
            continue;
        }
        if ch == '/' && k + 1 < n && cells[k + 1].1 == '|' {
            out.push('╭');
            out.push_str(&cells[k + 1].0);
            out.push('┤');
            k += 2;
            continue;
        }
        if ch == '\\' && k + 1 < n && cells[k + 1].1 == '|' {
            out.push('╰');
            out.push_str(&cells[k + 1].0);
            out.push('┤');
            k += 2;
            continue;
        }

        match ch {
            '*' => {
                if is_head {
                    out.push_str("\x1b[1;38;2;19;161;14m@\x1b[0m");
                } else if is_stash {
                    out.push_str("\x1b[1;36m●\x1b[0m");
                } else if is_merge {
                    out.push_str("\x1b[1;38;2;139;92;246m◆\x1b[0m");
                } else {
                    out.push('◯');
                }
            }
            '|' => out.push('│'),
            '/' => out.push('╱'),
            '\\' => out.push('╲'),
            '_' | '-' => out.push('─'),
            other => out.push(other),
        }
        k += 1;
    }
    out.push_str(&pending_ansi);
    out
}

/// Build continuation graph prefix for wrapped/subject lines by turning node glyphs
/// (`@`, `◯`, `◆`, `●`) and branch junctions into vertical lane connectors `│`.
pub fn graph_continuation_prefix(styled_graph: &str) -> String {
    let bytes = styled_graph.as_bytes();
    let mut out = String::with_capacity(styled_graph.len() + 8);
    let mut i = 0;
    while i < bytes.len() {
        if let Some(next) = crate::ansi::skip_ansi_escape(bytes, i) {
            out.push_str(&styled_graph[i..next]);
            i = next;
            continue;
        }
        let ch = styled_graph[i..].chars().next().unwrap();
        i += ch.len_utf8();
        match ch {
            '@' | '◯' | '◆' | '●' | '├' | '┤' => out.push('│'),
            '╱' | '╲' | '╭' | '╰' | '╮' | '╯' | '─' => out.push(' '),
            other => out.push(other),
        }
    }
    out
}

const MAX_REF_PILLS: usize = 3;

/// Filled ref blocks, ordered default branch (main/master) > current branch > local > tag > remote,
/// capped at `MAX_REF_PILLS` (rest become a dim `+N`; the commit drawer lists all).
/// Expects `--decorate=full` names so local and remote branches can be told apart.
/// Returns (blocks, `+N` / `‹` click target when more than the cap exist, PR badges).
fn format_ref_and_pr_pills(
    refs: &[String],
    pr_by_branch: &HashMap<String, GhPrInfo>,
    expanded: bool,
) -> (Vec<String>, Option<String>, Vec<String>) {
    let block =
        |bg: &str, fg: &str, label: &str| format!("\x1b[48;2;{bg};38;2;{fg};1m {label} \x1b[0m");
    const DARK: &str = "12;12;12";
    const WHITE: &str = "255;255;255";
    // (rank, local branch name for PR lookup, styled block)
    let mut items: Vec<(u8, Option<&str>, String)> = Vec::new();
    for r in refs {
        let clean = r.trim();
        let (is_head, name) = match clean.strip_prefix("HEAD -> ") {
            Some(b) => (true, b),
            None => (false, clean),
        };
        let item = if let Some(br) = name.strip_prefix("refs/heads/") {
            let (rank, bg, fg) = if is_head {
                (1, "19;161;14", DARK) // current branch: green
            } else if matches!(br, "main" | "master") {
                (1, "124;58;237", WHITE) // default branch: violet
            } else {
                (2, "59;120;255", WHITE) // local branch: blue
            };
            let rank = if matches!(br, "main" | "master") {
                0
            } else {
                rank
            };
            (rank, Some(br), block(bg, fg, br))
        } else if let Some(tag) = clean.strip_prefix("tag: ") {
            (
                3,
                None,
                block(
                    "215;135;0",
                    DARK,
                    tag.strip_prefix("refs/tags/").unwrap_or(tag),
                ),
            )
        } else if let Some(rem) = clean.strip_prefix("refs/remotes/") {
            (4, None, block("86;182;194", DARK, rem)) // upstream/remote: teal
        } else if clean == "HEAD" {
            (1, None, block("19;161;14", DARK, "HEAD"))
        } else {
            (2, None, block("59;120;255", WHITE, clean))
        };
        items.push(item);
    }
    items.sort_by_key(|i| i.0);

    let mut pr_pills = Vec::new();
    let mut seen_prs = HashSet::new();
    for (_, br, _) in &items {
        if let Some(pr) = br.and_then(|b| pr_by_branch.get(b)) {
            if seen_prs.insert(pr.number) {
                pr_pills.push(format_pr_badges(pr));
            }
        }
    }
    let extra = items.len().saturating_sub(MAX_REF_PILLS);
    let shown = if expanded { items.len() } else { MAX_REF_PILLS };
    let ref_pills: Vec<String> = items.into_iter().take(shown).map(|i| i.2).collect();
    let toggle = (extra > 0).then(|| {
        let label = if expanded {
            " ‹ ".to_string()
        } else {
            format!(" +{} ", extra)
        };
        format!("{}{}{}", REF_TOGGLE_SGR, label, RESET)
    });
    (ref_pills, toggle, pr_pills)
}

/// Marks the clickable `+N` / `‹` token; `ref_toggle_span` finds it again in rendered text.
const REF_TOGGLE_SGR: &str = "\x1b[48;2;70;70;80;38;2;230;230;230m";

/// Visible `[start, end)` columns of the `+N` / `‹` token in a rendered log row, if present.
pub fn ref_toggle_span(text: &str) -> Option<(usize, usize)> {
    let pos = text.find(REF_TOGGLE_SGR)?;
    let rest = &text[pos + REF_TOGGLE_SGR.len()..];
    let start = v_len(&text[..pos]);
    Some((start, start + v_len(&rest[..rest.find(RESET)?])))
}

/// Header rows for a commit. Collapsed: one truncated row that never clips the `+N` token at `toggle`.
/// Expanded: tokens wrap, continuation rows start with `cont`.
fn header_rows(
    first: &str,
    cont: &str,
    tokens: &[String],
    toggle: Option<usize>,
    expanded: bool,
    max: usize,
) -> Vec<String> {
    if !expanded {
        if let Some(t) = toggle {
            if v_len(&format!("{}{}", first, tokens[..=t].join(" "))) > max {
                let blocks = truncate_ansi_ellipsis(
                    &format!("{}{}", first, tokens[..t].join(" ")),
                    max.saturating_sub(v_len(&tokens[t]) + 1),
                );
                let tail: String = tokens[t + 1..].iter().map(|x| format!(" {}", x)).collect();
                return vec![truncate_ansi_ellipsis(
                    &format!("{} {}{}", blocks, tokens[t], tail),
                    max,
                )];
            }
        }
        return vec![truncate_ansi_ellipsis(
            &format!("{}{}", first, tokens.join(" ")),
            max,
        )];
    }
    let mut rows = Vec::new();
    let (mut cur, mut w, mut fresh) = (first.to_string(), v_len(first), true);
    for t in tokens {
        let tw = v_len(t);
        if !fresh && w + 1 + tw > max {
            rows.push(truncate_ansi_ellipsis(&cur, max));
            (cur, w, fresh) = (cont.to_string(), v_len(cont), true);
        }
        if !fresh {
            cur.push(' ');
            w += 1;
        }
        cur.push_str(t);
        w += tw;
        fresh = false;
    }
    rows.push(truncate_ansi_ellipsis(&cur, max));
    rows
}

#[derive(Copy, Clone, Debug)]
pub struct LogEntryRenderOpts {
    pub is_expanded: bool,
    pub refs_expanded: bool,
    pub folded_count: Option<usize>,
    pub has_graph_above: bool,
    pub has_graph_below: bool,
    pub cols: usize,
}

/// Format a log entry into jj-log-pretty styled rows:
/// - `@` (HEAD) commit: framed `┌───╮` / `├───╮` ... `│` right wall ... `├───╯` / `╰───╯` box
///   with wrapped header + wrapped subject line.
/// - Normal commit: 2-line card (header row + `│`-prefixed wrapped full subject).
/// - Folded single commit / stack: compact 1-line pill with filled `●` (or `@` for folded HEAD).
pub fn format_log_entry_lines(
    entry: &LogEntry,
    pr_by_branch: &HashMap<String, GhPrInfo>,
    opts: LogEntryRenderOpts,
    theme: &Theme,
) -> Vec<ScreenLine> {
    let LogEntryRenderOpts {
        is_expanded,
        refs_expanded,
        folded_count,
        has_graph_above,
        has_graph_below,
        cols,
    } = opts;
    let graph = style_jj_graph(
        &entry.graph,
        entry.is_head,
        entry.parent_count > 1,
        entry.is_stash,
    );

    if entry.is_connector_only {
        return vec![ScreenLine {
            text: graph,
            selectable_key: String::new(),
            action: String::new(),
            target: String::new(),
            secondary: String::new(),
        }];
    }

    let (mut meta, toggle, pr_pills) =
        format_ref_and_pr_pills(&entry.refs, pr_by_branch, refs_expanded);
    let toggle_idx = toggle.as_ref().map(|_| meta.len());
    meta.extend(toggle);
    meta.extend(pr_pills);

    if let Some(cnt) = folded_count {
        let folded_graph = graph.replace(['◯', '◆'], "●");
        let hash_col = if entry.is_head {
            format!("\x1b[1;38;2;19;161;14m{}\x1b[0m", entry.short_hash)
        } else {
            format!("\x1b[33m{}\x1b[0m", entry.short_hash)
        };
        let first = format!("{}{}▸{} ", folded_graph, theme.accent_fg, RESET);
        let cont = format!("{}  ", graph_continuation_prefix(&folded_graph));
        let mut tokens = meta;
        tokens.push(if cnt == 1 {
            format!("{} {}", hash_col, entry.subject)
        } else {
            format!(
                "{}{} stacked{} · {} {}",
                theme.accent_fg, cnt, RESET, hash_col, entry.subject
            )
        });
        return header_rows(&first, &cont, &tokens, toggle_idx, refs_expanded, cols)
            .into_iter()
            .enumerate()
            .map(|(i, text)| ScreenLine {
                text,
                selectable_key: if i == 0 {
                    format!("stack:{}", entry.short_hash)
                } else {
                    String::new()
                },
                action: if i == 0 { "toggle_stack" } else { "refs_cont" }.to_string(),
                target: entry.short_hash.clone(),
                secondary: entry.hash.clone(),
            })
            .collect();
    }

    let chev = if is_expanded {
        format!("{}▾{} ", theme.chevron_open_fg, RESET)
    } else {
        String::new()
    };

    let hash_str = if entry.is_head {
        format!("\x1b[1;38;2;19;161;14m{}\x1b[0m", entry.short_hash)
    } else if entry.is_stash {
        format!("\x1b[1;36m{}\x1b[0m", entry.short_hash)
    } else {
        format!("\x1b[33m{}\x1b[0m", entry.short_hash)
    };

    let mut tokens = meta;
    tokens.push(hash_str);
    if entry.parent_count > 1 {
        tokens.push("\x1b[38;2;139;92;246m[merge]\x1b[0m".to_string());
    }
    if !entry.rel_date.is_empty() {
        tokens.push(format!("\x1b[2m{}\x1b[0m", entry.rel_date));
    }
    let first = format!("{}{}", graph, chev);
    let hcont = graph_continuation_prefix(&graph);

    let mut out = Vec::new();
    let sel_key = format!("commit:{}", entry.hash);

    // ── Framed `@` (HEAD) box (jj-log-pretty style) ──────────────────────────
    if entry.is_head {
        let bdr = theme.head_box_border_fg;
        let inner_w = cols.saturating_sub(2).max(16);
        let top_left = if has_graph_above { "├" } else { "┌" };
        let bot_left = if has_graph_below { "├" } else { "╰" };

        out.push(ScreenLine {
            text: format!(
                "{}{}{}{}╮{}",
                bdr,
                top_left,
                "─".repeat(inner_w),
                bdr,
                RESET
            ),
            selectable_key: String::new(),
            action: String::new(),
            target: String::new(),
            secondary: String::new(),
        });

        let max_hdr = cols.saturating_sub(1).max(12);
        for (i, row) in header_rows(&first, &hcont, &tokens, toggle_idx, refs_expanded, max_hdr)
            .into_iter()
            .enumerate()
        {
            let pad = max_hdr.saturating_sub(v_len(&row));
            out.push(ScreenLine {
                text: format!("{}{}{}│{}", row, " ".repeat(pad), bdr, RESET),
                selectable_key: if i == 0 {
                    sel_key.clone()
                } else {
                    String::new()
                },
                action: if i == 0 {
                    "toggle_commit"
                } else {
                    "commit_body"
                }
                .to_string(),
                target: entry.hash.clone(),
                secondary: entry.short_hash.clone(),
            });
        }

        let cont = format!("{}│{}  ", bdr, RESET);
        let subj_w = cols.saturating_sub(v_len(&cont) + 1).max(10);
        for wline in wrap_ansi(&entry.subject, subj_w) {
            let full = format!("{}\x1b[1m{}\x1b[0m", cont, wline);
            let pad = cols.saturating_sub(1 + v_len(&full));
            out.push(ScreenLine {
                text: format!("{}{}{}│{}", full, " ".repeat(pad), bdr, RESET),
                selectable_key: String::new(),
                action: "commit_body".to_string(),
                target: entry.hash.clone(),
                secondary: entry.short_hash.clone(),
            });
        }

        out.push(ScreenLine {
            text: format!(
                "{}{}{}{}╯{}",
                bdr,
                bot_left,
                "─".repeat(inner_w),
                bdr,
                RESET
            ),
            selectable_key: String::new(),
            action: String::new(),
            target: String::new(),
            secondary: String::new(),
        });

        return out;
    }

    // ── Non-`@` commit: 2-line jj-log-pretty card with `│` lane continuation ─
    for (i, row) in header_rows(&first, &hcont, &tokens, toggle_idx, refs_expanded, cols)
        .into_iter()
        .enumerate()
    {
        out.push(ScreenLine {
            text: row,
            selectable_key: if i == 0 {
                sel_key.clone()
            } else {
                String::new()
            },
            action: if i == 0 {
                "toggle_commit"
            } else {
                "commit_body"
            }
            .to_string(),
            target: entry.hash.clone(),
            secondary: entry.short_hash.clone(),
        });
    }

    let cont_prefix = graph_continuation_prefix(&graph);
    let cont_w = v_len(&cont_prefix);
    let subj_w = cols.saturating_sub(cont_w).max(10);
    for wline in wrap_ansi(&entry.subject, subj_w) {
        out.push(ScreenLine {
            text: format!("{}{}", cont_prefix, wline),
            selectable_key: String::new(),
            action: "commit_body".to_string(),
            target: entry.hash.clone(),
            secondary: entry.short_hash.clone(),
        });
    }

    out
}

/// Build gutter-aligned commit expansion drawer lines (`╭─ ▾ Details ───╮` ... `╰───╯`).
pub fn build_commit_drawer(
    exp: &CommitExpansion,
    expanded_files: &HashSet<String>,
    show_full_paths: bool,
    cols: usize,
    theme: &Theme,
) -> Vec<ScreenLine> {
    let mut out = Vec::new();
    let indent = "  ";
    let bdr = theme.drawer_border_fg;
    let inner_w = cols.saturating_sub(indent.len() + 4).max(16);

    // Top border
    let title = format!(" ▾ Details {} ", exp.short_hash);
    let fill = inner_w.saturating_sub(v_len(&title)).max(1);
    out.push(ScreenLine {
        text: format!(
            "{}{}╭─{}{}{}{}{}╮{}",
            indent,
            bdr,
            theme.drawer_title_fg,
            title,
            RESET,
            bdr,
            "─".repeat(fill),
            RESET
        ),
        selectable_key: String::new(),
        action: String::new(),
        target: String::new(),
        secondary: String::new(),
    });

    // Metadata rows
    let push_box_line = |out: &mut Vec<ScreenLine>, content: String| {
        let trimmed = truncate_ansi_ellipsis(&content, inner_w);
        let pad = inner_w.saturating_sub(v_len(&trimmed));
        out.push(ScreenLine {
            text: format!(
                "{}{}│{} {}{} {}│{}",
                indent,
                bdr,
                RESET,
                trimmed,
                " ".repeat(pad),
                bdr,
                RESET
            ),
            selectable_key: String::new(),
            action: String::new(),
            target: String::new(),
            secondary: String::new(),
        });
    };

    push_box_line(
        &mut out,
        format!(
            "\x1b[2mCommit:\x1b[0m \x1b[33m{}\x1b[0m  \x1b[2mDate:\x1b[0m {}",
            exp.hash, exp.date
        ),
    );
    push_box_line(&mut out, format!("\x1b[2mAuthor:\x1b[0m {}", exp.author));
    if !exp.refs.is_empty() {
        push_box_line(
            &mut out,
            format!(
                "\x1b[2mRefs:  \x1b[0m \x1b[1;38;2;59;120;255m{}\x1b[0m",
                exp.refs
            ),
        );
    }
    for ml in &exp.message_lines {
        for wrapped in wrap_ansi(ml, inner_w) {
            push_box_line(&mut out, wrapped);
        }
    }

    // Files divider
    let path_btn = if show_full_paths {
        "[p:Short]"
    } else {
        "[p:Full]"
    };
    let fhdr = format!(
        " Files ({}) · click for diff · {} ",
        exp.files.len(),
        path_btn
    );
    let ffill = inner_w.saturating_sub(v_len(&fhdr)).max(1);
    out.push(ScreenLine {
        text: format!(
            "{}{}├─{}{}{}{}{}┤{}",
            indent,
            bdr,
            theme.drawer_title_fg,
            fhdr,
            RESET,
            bdr,
            "─".repeat(ffill),
            RESET
        ),
        selectable_key: String::new(),
        action: "toggle_paths".to_string(),
        target: String::new(),
        secondary: String::new(),
    });

    // File rows
    let all_paths: Vec<String> = exp.files.iter().map(|f| f.path.clone()).collect();
    let display_map = compute_display_names(&all_paths, show_full_paths);
    let bar_w = if inner_w >= 65 { 10 } else { 5 };

    for f in &exp.files {
        let is_exp = expanded_files.contains(&f.path);
        let chev = if is_exp {
            format!("{}▾{}", theme.chevron_open_fg, RESET)
        } else {
            format!("{}▸{}", theme.chevron_closed_fg, RESET)
        };
        let disp = display_map
            .get(&f.path)
            .map(|s| s.as_str())
            .unwrap_or(&f.path);
        let meter = scale_stat_meter(f.added, f.removed, f.is_binary, bar_w);
        let meter_w = v_len(&meter);
        let max_name = inner_w.saturating_sub(meter_w + 4).max(8);
        let name_t = truncate_ansi_ellipsis(disp, max_name);
        let gap = inner_w.saturating_sub(2 + v_len(&name_t) + meter_w).max(1);
        let row_body = format!("{} {}{}{}", chev, name_t, " ".repeat(gap), meter);
        let row_pad = inner_w.saturating_sub(v_len(&row_body));

        out.push(ScreenLine {
            text: format!(
                "{}{}│{} {}{} {}│{}",
                indent,
                bdr,
                RESET,
                row_body,
                " ".repeat(row_pad),
                bdr,
                RESET
            ),
            selectable_key: format!("cfile:{}:{}", exp.hash, f.path),
            action: "toggle_commit_file".to_string(),
            target: exp.hash.clone(),
            secondary: f.path.clone(),
        });

        if is_exp {
            let diff_w = inner_w.saturating_sub(3).max(10);
            for dline in &f.diff_lines {
                for wline in wrap_ansi(dline, diff_w) {
                    let body = format!("{}┆{} {}", theme.diff_guide_fg, RESET, wline);
                    let pad = inner_w.saturating_sub(v_len(&body));
                    out.push(ScreenLine {
                        text: format!(
                            "{}{}│{} {}{} {}│{}",
                            indent,
                            bdr,
                            RESET,
                            body,
                            " ".repeat(pad),
                            bdr,
                            RESET
                        ),
                        selectable_key: String::new(),
                        action: "diff_hunk".to_string(),
                        target: f.path.clone(),
                        secondary: strip_ansi(&wline),
                    });
                }
            }
        }
    }

    // Bottom border
    out.push(ScreenLine {
        text: format!("{}{}╰{}╯{}", indent, bdr, "─".repeat(inner_w + 2), RESET),
        selectable_key: String::new(),
        action: String::new(),
        target: String::new(),
        secondary: String::new(),
    });

    out
}
