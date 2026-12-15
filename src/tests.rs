use std::path::PathBuf;

use crate::ansi::{
    apply_selection_bg_themed, highlight_search_matches, strip_ansi, truncate_ansi,
    truncate_ansi_ellipsis, v_len, wrap_ansi, OSC8_CLOSE,
};
use crate::config::{Config, EnterAction};
use crate::dag::{compute_display_names, format_pr_badges, scale_stat_meter};
use crate::git::{
    CommitExpansion, CommitFile, GhPrInfo, LogEntry, RepoSnapshot, RepoState, WcFile,
};
use crate::theme::{Theme, ALL_THEMES};
use crate::tui::{Overlay, PromptMode, TuiApp};

fn make_test_app() -> TuiApp {
    let mut repo = RepoState::new("/tmp/demo-repo", PathBuf::from("/tmp/demo-repo/.git"), 25);
    repo.workspace_name = "demo-repo".to_string();
    repo.github_badges_enabled = false;
    repo.is_github_repo = false;
    repo.apply_snapshot(RepoSnapshot {
        branch: "feat/watchgit".to_string(),
        upstream: "origin/feat/watchgit".to_string(),
        head_oid: "abc1234567890".to_string(),
        ahead: 2,
        behind: 0,
        in_progress_op: None,
        stash_count: 1,
        wc_files: vec![
            WcFile {
                path: "src/tui/render.rs".to_string(),
                index_status: 'M',
                worktree_status: '.',
                added: 12,
                removed: 4,
                ..Default::default()
            },
            WcFile {
                path: "client/src/render.rs".to_string(),
                index_status: '.',
                worktree_status: 'M',
                added: 3,
                removed: 1,
                ..Default::default()
            },
        ],
        log_entries: vec![
            LogEntry {
                graph: "\x1b[32m*\x1b[0m ".to_string(),
                hash: "abc1234567890".to_string(),
                short_hash: "abc1234".to_string(),
                refs: vec!["HEAD -> refs/heads/feat/watchgit".to_string()],
                author: "Alice".to_string(),
                rel_date: "2 minutes ago".to_string(),
                subject: "Upgrade watchgit TUI".to_string(),
                parent_count: 1,
                parents: vec!["def5678901234".to_string()],
                is_head: true,
                ..Default::default()
            },
            LogEntry {
                graph: "\x1b[32m*\x1b[0m ".to_string(),
                hash: "def5678901234".to_string(),
                short_hash: "def5678".to_string(),
                refs: vec![],
                author: "Alice".to_string(),
                rel_date: "1 hour ago".to_string(),
                subject: "Linear commit 1".to_string(),
                parent_count: 1,
                parents: vec!["fed9876543210".to_string()],
                ..Default::default()
            },
            LogEntry {
                graph: "\x1b[32m*\x1b[0m ".to_string(),
                hash: "fed9876543210".to_string(),
                short_hash: "fed9876".to_string(),
                refs: vec![],
                author: "Alice".to_string(),
                rel_date: "2 hours ago".to_string(),
                subject: "Linear commit 2".to_string(),
                parent_count: 1,
                ..Default::default()
            },
        ],
    });
    repo.pr_by_branch.insert(
        "feat/watchgit".to_string(),
        GhPrInfo {
            number: 42,
            review_decision: "APPROVED".to_string(),
            checks_pass: 5,
            checks_fail: 0,
            checks_pending: 0,
            comments: 2,
            url: "https://github.com/example/demo-repo/pull/42".to_string(),
        },
    );

    TuiApp::new(
        repo,
        Config::default(),
        None,
        Some(100),
        Some(30),
        "/tmp/watchgit-test.log".into(),
    )
}

#[test]
fn ansi_width_and_osc8_truncation() {
    let linked = "\x1b]8;;https://example.com\x1b\\hello world\x1b]8;;\x1b\\";
    assert_eq!(strip_ansi(linked), "hello world");
    assert_eq!(v_len(linked), 11);

    let cut = truncate_ansi(linked, 5);
    assert_eq!(strip_ansi(&cut), "hello");
    assert!(cut.ends_with(OSC8_CLOSE));

    let ell = truncate_ansi_ellipsis("abcdefghij", 6);
    assert_eq!(strip_ansi(&ell), "abcde…");
}

#[test]
fn ansi_wrap_preserves_style() {
    let colored = "\x1b[32mabcdefghij\x1b[0m";
    let lines = wrap_ansi(colored, 8);
    assert_eq!(lines.len(), 2);
    assert_eq!(strip_ansi(&lines[0]), "abcdefgh");
    assert_eq!(strip_ansi(&lines[1]), "ij");
    assert!(lines[1].starts_with("\x1b[32m"));
}

#[test]
fn ansi_search_highlight_and_selection() {
    let hl = highlight_search_matches("Upgrade watchgit TUI", "watchgit");
    assert!(hl.contains("\x1b[48;5;220;38;5;16;1m"));
    assert_eq!(strip_ansi(&hl), "Upgrade watchgit TUI");

    let dark_sel = apply_selection_bg_themed("\x1b[33mabc1234\x1b[0m msg", 40, &Theme::emerald());
    assert!(dark_sel.contains(Theme::emerald().sel_bg_param));

    let light_sel = apply_selection_bg_themed("\x1b[2mdim\x1b[0m", 40, &Theme::from_name("light"));
    assert!(light_sel.contains("48;5;153"));
}

#[test]
fn themes_cycle_all_ten() {
    assert_eq!(ALL_THEMES.len(), 10);
    assert_eq!(Theme::default().name, "emerald");
    let mut cur = "emerald";
    for _ in 0..ALL_THEMES.len() {
        cur = Theme::next_name(cur);
    }
    assert_eq!(cur, "emerald");
    assert_eq!(Theme::prev_name("emerald"), "solarized-dark");
}

#[test]
fn footer_close_brackets_keep_footer_colors() {
    let mut app = make_test_app();
    let row = app.build_bottom_strip_lines(120, 30, 20).remove(0);
    let t = Theme::emerald();
    assert!(row.contains(&format!("{}]{}", t.footer_bracket_fg, crate::ansi::RESET)));
    assert!(row.contains(&format!(
        "{}]{}",
        t.footer_inactive_bracket_fg,
        crate::ansi::RESET
    )));
}

#[test]
fn config_toml_roundtrip() {
    let cfg = Config {
        theme: "catppuccin".into(),
        collapse_status: true,
        collapse_stacks: true,
        collapse_all: true,
        show_full_paths: true,
        enter_action: "stage".into(),
        default_view: "branches".into(),
        log_limit: 75,
        github_badges: "false".into(),
        ..Default::default()
    };

    let raw = cfg.to_toml_string();
    let parsed = Config::parse_toml(&raw);
    assert_eq!(parsed, cfg);
}

#[test]
fn path_disambiguation_handles_collisions() {
    let paths = vec![
        "src/tui/render.rs".to_string(),
        "client/src/render.rs".to_string(),
        "Cargo.toml".to_string(),
        "src/tui/".to_string(),
    ];
    let short = compute_display_names(&paths, false);
    assert_eq!(short["src/tui/render.rs"], "tui/render.rs");
    assert_eq!(short["client/src/render.rs"], "src/render.rs");
    assert_eq!(short["Cargo.toml"], "Cargo.toml");
    assert_eq!(short["src/tui/"], "tui/");

    let full = compute_display_names(&paths, true);
    assert_eq!(full["src/tui/render.rs"], "src/tui/render.rs");
}

#[test]
fn stat_meter_and_pr_badges() {
    let m = scale_stat_meter(10, 5, false, 9);
    let plain = strip_ansi(&m);
    assert!(plain.contains("15"));
    assert!(plain.contains('+'));
    assert!(plain.contains('-'));
    assert_eq!(strip_ansi(&scale_stat_meter(0, 0, true, 9)), "bin");

    let pr = GhPrInfo {
        number: 99,
        review_decision: "APPROVED".into(),
        checks_pass: 3,
        checks_fail: 0,
        checks_pending: 0,
        comments: 4,
        url: String::new(),
    };
    let badge = strip_ansi(&format_pr_badges(&pr));
    assert!(badge.contains("PR #99"));
    assert!(badge.contains("LGTM"));
    assert!(badge.contains("[✓ 3]"));
    assert!(badge.contains("[💬 4]"));
}

#[test]
fn tui_frame_diff_and_interactions() {
    let mut app = make_test_app();
    let frame1 = app.render_frame_diff(100, 30);
    assert!(frame1.starts_with("\x1b[?2026h\x1b[H"));
    assert!(frame1.ends_with("\x1b[?2026l"));

    // No state change => empty diff!
    let frame2 = app.render_frame_diff(100, 30);
    assert!(frame2.is_empty());

    // Move selection down => partial row diff (no \x1b[H full repaint)
    app.handle_key_sequence("j");
    let frame3 = app.render_frame_diff(100, 30);
    assert!(frame3.starts_with("\x1b[?2026h"));
    assert!(!frame3.starts_with("\x1b[?2026h\x1b[H"));

    // Cycle Enter action
    assert_eq!(app.enter_action, EnterAction::Copy);
    app.handle_key_sequence("m");
    assert_eq!(app.enter_action, EnterAction::Diff);

    // Cycle theme
    assert_eq!(app.theme.name, "emerald");
    app.handle_key_sequence("t");
    assert_eq!(app.theme.name, "dark");

    // Open & close overlays
    app.handle_key_sequence("a");
    assert_eq!(app.overlay, Overlay::Palette);
    app.handle_key_sequence("\x1b");
    assert_eq!(app.overlay, Overlay::None);

    app.handle_key_sequence(",");
    assert_eq!(app.overlay, Overlay::Settings);
    app.handle_key_sequence(",");
    assert_eq!(app.overlay, Overlay::None);

    app.handle_key_sequence("?");
    assert_eq!(app.overlay, Overlay::Help);
    app.handle_key_sequence("q");
    assert_eq!(app.overlay, Overlay::None);

    // Ctrl-X chord bar & Esc cancel
    app.handle_key_sequence("\x18");
    assert_eq!(app.prompt, PromptMode::CtrlX);
    app.handle_key_sequence("\x1b");
    assert_eq!(app.prompt, PromptMode::None);

    // Stack folding (Z)
    app.handle_key_sequence("Z");
    assert!(app.repo.collapse_stacks);
    let plain = strip_ansi(&app.render_once_plain());
    assert!(plain.contains("2 stacked"));
}

#[test]
fn commit_drawer_renders_files() {
    let mut app = make_test_app();
    app.repo.expanded_commits.insert(
        "abc1234567890".into(),
        CommitExpansion {
            hash: "abc1234567890".into(),
            short_hash: "abc1234".into(),
            author: "Alice <alice@example.com>".into(),
            date: "2026-11-27".into(),
            refs: "HEAD -> feat/watchgit".into(),
            message_lines: vec!["Upgrade watchgit TUI".into()],
            files: vec![CommitFile {
                path: "src/main.rs".into(),
                added: 40,
                removed: 10,
                is_binary: false,
                diff_lines: vec![],
            }],
        },
    );
    let plain = strip_ansi(&app.render_once_plain());
    assert!(plain.contains("Details abc1234"));
    assert!(plain.contains("Files (1)"));
    assert!(plain.contains("main.rs"));
}

#[test]
fn mouse_and_focus_events() {
    let mut app = make_test_app();
    app.fixed_rows = Some(10);
    let _ = app.render_frame_diff(100, 10);

    // FocusOut then FocusIn
    app.handle_key_sequence("\x1b[O");
    assert!(!app
        .terminal_focused
        .load(std::sync::atomic::Ordering::SeqCst));
    app.handle_key_sequence("\x1b[I");
    assert!(app
        .terminal_focused
        .load(std::sync::atomic::Ordering::SeqCst));

    // Wheel down scrolls
    app.handle_key_sequence("\x1b[<65;10;5M");
    assert_eq!(app.scroll_offset, 3);
    app.handle_key_sequence("\x1b[<64;10;5M");
    assert_eq!(app.scroll_offset, 0);
}

#[test]
fn jj_graph_icons_and_left_right_stack_fold() {
    use crate::dag::style_jj_graph;

    assert_eq!(
        strip_ansi(&style_jj_graph("\x1b[32m*\x1b[0m | ", true, false, false)),
        "@ │ "
    );
    assert_eq!(
        strip_ansi(&style_jj_graph("* | / \\ ", false, false, false)),
        "◯ ├─╯ ╲ "
    );
    assert_eq!(
        strip_ansi(&style_jj_graph("|\\ ", false, false, false)),
        "├╮ "
    );
    assert_eq!(
        strip_ansi(&style_jj_graph("| \\ ", false, false, false)),
        "├─╮ "
    );
    assert_eq!(strip_ansi(&style_jj_graph("* ", false, true, false)), "◆ ");

    let mut app = make_test_app();
    app.fixed_rows = Some(10);
    let _ = app.render_frame_diff(100, 10);

    // Select second commit in the linear run (fed9876543210), press Left -> folds it and below only
    app.selected_key = "commit:fed9876543210".to_string();
    app.handle_key_sequence("\x1b[D"); // Left arrow
    assert_eq!(app.selected_key, "stack:fed9876");
    let folded_plain = strip_ansi(&app.render_once_plain());
    assert!(folded_plain.contains("● ▸ fed9876 Linear commit 2"));
    assert!(
        folded_plain.contains("◯ def5678"),
        "commit above stays open"
    );
    assert!(folded_plain.contains("feat/watchgit"));
    assert!(folded_plain.contains("┌───"));
    assert!(folded_plain.contains("├───"));
    assert!(folded_plain.contains("Upgrade watchgit TUI"));

    // Press Right arrow on folded stack -> unfolds back to commit!
    app.handle_key_sequence("\x1b[C"); // Right arrow
    assert_eq!(app.selected_key, "commit:fed9876543210");
    let unfolded_plain = strip_ansi(&app.render_once_plain());
    assert!(unfolded_plain.contains("◯ fed9876"));
    assert!(unfolded_plain.contains("│ Linear commit 1"));

    // Select the commit above and fold it: now it takes the commit below with it
    app.selected_key = "commit:def5678901234".to_string();
    app.handle_key_sequence("\x1b[D");
    assert_eq!(app.selected_key, "stack:def5678");
    assert!(strip_ansi(&app.render_once_plain()).contains("● ▸ 2 stacked"));
    app.handle_key_sequence("\x1b[C");
    assert_eq!(app.selected_key, "commit:def5678901234");

    // Press Right arrow on folded stack -> unfolds back to commit!
    app.handle_key_sequence("\x1b[C"); // Right arrow
    assert_eq!(app.selected_key, "commit:def5678901234");
    let unfolded_plain = strip_ansi(&app.render_once_plain());
    assert!(unfolded_plain.contains("◯ def5678"));
    assert!(unfolded_plain.contains("│ Linear commit 1"));

    // Single commit (with ref) collapses to 1-line pill on Left and unfolds on Right
    app.repo.log_entries[1].refs = vec!["refs/remotes/origin/main".into()];
    app.doc_dirty = true;
    let _ = app.render_frame_diff(100, 30);
    app.selected_key = "commit:def5678901234".to_string();
    app.handle_key_sequence("\x1b[D"); // Left arrow
    assert_eq!(app.selected_key, "stack:def5678");
    let single_folded = strip_ansi(&app.render_once_plain());
    assert!(
        single_folded.contains("● ▸  origin/main  2 stacked · def5678 Linear commit 1"),
        "{single_folded}"
    );
    app.handle_key_sequence("\x1b[C"); // Right arrow unfolds back
    assert_eq!(app.selected_key, "commit:def5678901234");

    // HEAD (@) commit also collapses to 1-line pill on Left and unfolds back to box on Right
    app.selected_key = "commit:abc1234567890".to_string();
    app.handle_key_sequence("\x1b[D");
    assert_eq!(app.selected_key, "stack:abc1234");
    let head_folded = strip_ansi(&app.render_once_plain());
    assert!(head_folded.contains("@ ▸  feat/watchgit "));
    app.handle_key_sequence("\x1b[C");
    assert_eq!(app.selected_key, "commit:abc1234567890");
}

#[test]
fn palette_a_b_opens_branches_overlay() {
    use crate::git::BranchEntry;
    let mut app = make_test_app();
    app.repo.branches = vec![
        BranchEntry {
            is_current: true,
            is_remote: false,
            name: "feat/watchgit".into(),
            short_hash: "abc1234".into(),
            track: "ahead 2".into(),
            rel_date: "2 minutes ago".into(),
            subject: "Upgrade watchgit TUI".into(),
        },
        BranchEntry {
            is_current: false,
            is_remote: true,
            name: "origin/main".into(),
            short_hash: "8318d18".into(),
            track: String::new(),
            rel_date: "6 months ago".into(),
            subject: "Status pad".into(),
        },
    ];
    // `a` opens Palette, `b` jumps straight to Branches view
    app.handle_key_sequence("ab");
    assert_eq!(app.overlay, Overlay::Branches);
    let plain = strip_ansi(&app.render_once_plain());
    assert!(plain.contains("Branches"));
    assert!(plain.contains("feat/watchgit"));
    assert!(plain.contains("Remote Branches"));
    assert!(plain.contains("origin/main"));
}

#[test]
fn safe_checkout_blocks_when_dirty_or_rebasing() {
    let mut app = make_test_app();
    // make_test_app has 2 staged/modified tracked files
    assert_eq!(app.dirty_tracked_count(), 2);

    // Attempt checkout from Branches view -> must block with error toast, stay in Branches
    app.overlay = Overlay::Branches;
    app.safe_checkout("main", false);
    assert!(app.toast_is_err);
    assert!(app.toast_msg.contains("Checkout blocked"));
    assert!(app.toast_msg.contains("2 staged/modified files"));
    assert_eq!(app.overlay, Overlay::Branches);

    // Clear tracked changes, leave only an untracked file -> dirty_tracked_count is 0
    app.repo.wc_files = vec![WcFile {
        path: "scratch.txt".into(),
        index_status: '?',
        worktree_status: '?',
        is_untracked: true,
        ..Default::default()
    }];
    assert_eq!(app.dirty_tracked_count(), 0);

    // In-progress rebase must still block checkout
    app.repo.in_progress_op = Some("REBASING".into());
    app.safe_checkout("main", false);
    assert!(app.toast_is_err);
    assert!(app.toast_msg.contains("REBASING in progress"));
}

#[test]
fn collapse_all_expand_stack_unfolds_every_commit() {
    let mut app = make_test_app();
    app.section_collapsed.insert("status".into(), true);
    app.section_collapsed.insert("diff".into(), true);
    app.repo.collapse_all = true;
    let plain = strip_ansi(&app.render_once_plain());
    // The branch tip folds together with the ref-less commits below it.
    assert!(plain.contains("@ ▸  feat/watchgit "), "{plain}");
    assert!(plain.contains("3 stacked · abc1234"), "{plain}");
    assert!(!plain.contains("┌───"));

    // Expand the pill: every commit in the stack opens, not just HEAD.
    app.selected_key = "stack:abc1234".to_string();
    app.handle_key_sequence("\x1b[C");
    let after = strip_ansi(&app.render_once_plain());
    assert_eq!(app.selected_key, "commit:abc1234567890");
    assert!(after.contains("┌───"), "{after}");
    assert!(after.contains("Linear commit 1"), "{after}");
    assert!(after.contains("Linear commit 2"), "{after}");
    assert!(!after.contains("stacked"), "{after}");
}

#[test]
fn collapse_stacks_expand_unfolds_whole_stack() {
    let mut app = make_test_app();
    app.repo.collapse_stacks = true;
    app.doc_dirty = true;
    let before = strip_ansi(&app.render_once_plain());
    assert!(before.contains("2 stacked · def5678"), "{before}");

    app.selected_key = "stack:def5678".to_string();
    app.handle_key_sequence("\x1b[C");
    let after = strip_ansi(&app.render_once_plain());
    assert_eq!(app.selected_key, "commit:def5678901234");
    assert!(after.contains("◯ def5678"), "{after}");
    assert!(after.contains("◯ fed9876"), "{after}");
    assert!(!after.contains("stacked"), "{after}");
}

#[test]
fn left_refolds_expanded_stack_from_selected_commit() {
    let mut app = make_test_app();
    app.repo.collapse_all = true;
    for (h, s, parent) in [
        ("c3", "Linear commit 3", Some("c400000000000")),
        ("c4", "Linear commit 4", None),
    ] {
        let mut e = app.repo.log_entries[2].clone();
        e.hash = format!("{h}00000000000");
        e.short_hash = h.to_string();
        e.subject = s.to_string();
        e.parents = parent.map(|p| vec![p.to_string()]).unwrap_or_default();
        app.repo.log_entries.push(e);
    }
    app.repo.log_entries[2].parents = vec!["c300000000000".to_string()];
    app.doc_dirty = true;
    let render = |app: &mut TuiApp| strip_ansi(&app.render_once_plain());
    assert!(render(&mut app).contains("5 stacked · abc1234"));

    // Right on the pill unfolds all five commits.
    app.selected_key = "stack:abc1234".to_string();
    app.handle_key_sequence("\x1b[C");
    let all = render(&mut app);
    assert!(!all.contains("stacked"), "{all}");
    assert!(all.contains("Linear commit 1"), "{all}");
    assert!(all.contains("Linear commit 4"), "{all}");
    assert!(all.contains("┌───"), "{all}");

    // Left on the middle card folds it and everything below; the commit above stays open.
    app.selected_key = "commit:fed9876543210".to_string();
    app.handle_key_sequence("\x1b[D");
    assert_eq!(app.selected_key, "stack:fed9876");
    let plain = render(&mut app);
    assert!(plain.contains("● ▸ 3 stacked"), "{plain}");
    assert!(plain.contains("◯ def5678"), "{plain}");

    // Left on the top card then takes everything below it.
    app.selected_key = "commit:def5678901234".to_string();
    app.handle_key_sequence("\x1b[D");
    assert_eq!(app.selected_key, "stack:def5678");
    assert!(render(&mut app).contains("● ▸ 4 stacked"));

    // A stray unfold override splits the pill; Left on it re-merges the whole run.
    app.repo.unfolded_commits.insert("c4".into());
    app.doc_dirty = true;
    assert!(render(&mut app).contains("● ▸ 3 stacked"));
    app.selected_key = "stack:def5678".to_string();
    app.handle_key_sequence("\x1b[D");
    assert!(render(&mut app).contains("● ▸ 4 stacked"));
    assert!(!app.repo.unfolded_commits.contains("c4"));
}

#[test]
fn ref_blocks_list_main_first_then_current_local_tag_remote() {
    let mut app = make_test_app();
    app.repo.log_entries[1].refs = vec![
        "refs/remotes/origin/main".into(),
        "tag: refs/tags/v1".into(),
        "refs/heads/zzz".into(),
        "refs/heads/main".into(),
    ];
    app.doc_dirty = true;
    let plain = strip_ansi(&app.render_once_plain());
    assert!(plain.contains(" main   zzz   v1   +1  def5678"), "{plain}");

    // Full-background blocks: violet for main, teal for a remote.
    let raw = app.render_once_plain();
    assert!(raw.contains("\x1b[48;2;124;58;237;38;2;255;255;255;1m main "));
    app.repo.log_entries[1].refs = vec!["refs/remotes/upstream/x".into()];
    app.doc_dirty = true;
    assert!(app
        .render_once_plain()
        .contains("\x1b[48;2;86;182;194;38;2;12;12;12;1m upstream/x "));
}

#[test]
fn clicking_plus_n_expands_and_wraps_refs_and_chevron_collapses() {
    let mut app = make_test_app();
    app.section_collapsed.insert("status".into(), true);
    app.section_collapsed.insert("diff".into(), true);
    app.repo.log_entries[1].refs = (1..=6).map(|i| format!("refs/heads/br-no-{i}")).collect();
    app.fixed_cols = Some(60);
    app.doc_dirty = true;
    let click = |app: &mut TuiApp| {
        let _ = app.render_frame_diff(60, 30);
        let row = app
            .screen_lines
            .iter()
            .position(|l| crate::dag::ref_toggle_span(&l.text).is_some())
            .unwrap();
        let (c, _) = crate::dag::ref_toggle_span(&app.screen_lines[row].text).unwrap();
        app.handle_key_sequence(&format!("\x1b[<0;{};{}M", c + 2, row + 1));
        let _ = app.render_frame_diff(60, 30);
    };
    let text = |app: &TuiApp| {
        strip_ansi(
            &app.screen_lines
                .iter()
                .map(|l| l.text.clone())
                .collect::<Vec<_>>()
                .join("\n"),
        )
    };

    let _ = app.render_frame_diff(60, 30);
    let before = text(&app);
    assert!(
        before.contains(" +3 ") && !before.contains("br-no-6"),
        "{before}"
    );

    click(&mut app); // +3 -> all six, wrapped within 60 cols, with a `‹` collapse block
    let open = text(&app);
    assert!(open.contains("br-no-6") && open.contains(" ‹ "), "{open}");
    assert!(
        app.screen_lines
            .iter()
            .all(|l| crate::ansi::v_len(&l.text) <= 60),
        "{open}"
    );
    assert!(
        open.lines().filter(|l| l.contains("br-no-")).count() >= 2,
        "wraps: {open}"
    );

    click(&mut app); // ‹ -> back to the capped list
    let closed = text(&app);
    assert!(
        closed.contains(" +3 ") && !closed.contains("br-no-6"),
        "{closed}"
    );
}

#[test]
fn enter_copies_branch_name_with_main_upstream_and_recency_rules() {
    use crate::git::pick_copy_ref;
    let refs = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let t = |pairs: &'static [(&'static str, i64)]| {
        move |r: &str| pairs.iter().find(|p| p.0 == r).map(|p| p.1).unwrap_or(0)
    };

    // No branch (tag/HEAD/remote HEAD only) -> nothing, caller falls back to the hash.
    assert_eq!(
        pick_copy_ref(
            &refs(&["tag: refs/tags/v1", "HEAD", "refs/remotes/origin/HEAD"]),
            t(&[])
        ),
        None
    );
    // Local + remote of the same branch at the commit -> the remote name.
    assert_eq!(
        pick_copy_ref(
            &refs(&["HEAD -> refs/heads/feat/x", "refs/remotes/origin/feat/x"]),
            t(&[])
        )
        .as_deref(),
        Some("origin/feat/x")
    );
    // Only the local is here (remote moved on) -> local name.
    assert_eq!(
        pick_copy_ref(&refs(&["refs/heads/feat/x"]), t(&[])).as_deref(),
        Some("feat/x")
    );
    // Several branches -> the most recently moved one.
    let r = refs(&[
        "refs/heads/old",
        "refs/heads/new",
        "refs/remotes/origin/old",
    ]);
    assert_eq!(
        pick_copy_ref(
            &r,
            t(&[
                ("refs/heads/new", 200),
                ("refs/heads/old", 100),
                ("refs/remotes/origin/old", 150)
            ])
        )
        .as_deref(),
        Some("new")
    );
    assert_eq!(
        pick_copy_ref(
            &r,
            t(&[("refs/heads/new", 100), ("refs/remotes/origin/old", 150)])
        )
        .as_deref(),
        Some("origin/old")
    );
    // main at the commit beats a newer branch; upstream remote beats origin and local.
    let r = refs(&[
        "refs/heads/fix/misc",
        "refs/heads/main",
        "refs/remotes/origin/main",
        "refs/remotes/upstream/main",
    ]);
    assert_eq!(
        pick_copy_ref(&r, t(&[("refs/heads/fix/misc", 999)])).as_deref(),
        Some("upstream/main")
    );
    // Two remotes, no `upstream`: most recently moved wins.
    let r = refs(&["refs/remotes/origin/a", "refs/remotes/fork/a"]);
    assert_eq!(
        pick_copy_ref(&r, t(&[("refs/remotes/fork/a", 5)])).as_deref(),
        Some("fork/a")
    );

    // Wired to Enter (Copy is the default action): toast shows what was copied.
    let mut app = make_test_app();
    app.repo.log_entries[1].refs = refs(&["refs/heads/feat/x", "refs/remotes/origin/feat/x"]);
    app.doc_dirty = true;
    let _ = app.render_frame_diff(100, 30);
    app.selected_key = "commit:def5678901234".to_string();
    app.handle_key_sequence("\r");
    assert_eq!(app.toast_msg, "Copied branch: origin/feat/x");
    app.selected_key = "commit:fed9876543210".to_string(); // no refs -> hash
    app.handle_key_sequence("\r");
    assert_eq!(app.toast_msg, "Copied: fed9876");
}

fn commit(hash: &str, parents: &[&str]) -> LogEntry {
    LogEntry {
        hash: hash.into(),
        short_hash: hash.into(),
        parents: parents.iter().map(|p| p.to_string()).collect(),
        parent_count: parents.len(),
        ..Default::default()
    }
}

fn plain_graph(entries: Vec<LogEntry>) -> Vec<String> {
    crate::lanes::layout(entries)
        .iter()
        .map(|e| strip_ansi(&e.graph).trim_end().to_string())
        .collect()
}

#[test]
fn lanes_draw_forks_joins_and_crossings_without_dangling_lanes() {
    // Side commit X forks off B: its lane opens, then joins back into B's lane.
    let rows = plain_graph(vec![
        commit("A", &["B"]),
        commit("X", &["B"]),
        commit("B", &["C"]),
        commit("C", &[]),
    ]);
    assert_eq!(rows, ["*", "│ *", "├─╯", "*", "*"]);

    // Merge M (P1, P2) -> fork row, two lanes, join row, single lane again.
    let rows = plain_graph(vec![
        commit("M", &["P1", "P2"]),
        commit("P1", &["R"]),
        commit("P2", &["R"]),
        commit("R", &[]),
    ]);
    assert_eq!(rows, ["*", "├─╮", "* │", "│ *", "├─╯", "*"]);

    // Joining across a third lane draws a crossing, and the lane it crosses keeps going.
    let rows = plain_graph(vec![
        commit("A", &["Z"]),
        commit("B", &["Z"]),
        commit("C", &["Z"]),
        commit("Z", &[]),
    ]);
    assert_eq!(rows, ["*", "│ *", "├─╯", "│ *", "├─╯", "*"]);
    let rows = plain_graph(vec![
        commit("A", &["Y"]),
        commit("B", &["Z"]),
        commit("C", &["Y"]),
        commit("Y", &["Z"]),
        commit("Z", &[]),
    ]);
    assert!(rows.iter().any(|r| r.contains('┼')), "{rows:?}");
    assert_eq!(
        rows.last().unwrap(),
        "  *",
        "root lands in the lane that held it, nothing left open: {rows:?}"
    );

    // Every node row stays aligned: node glyph sits in the lane the layout reports.
    let out = crate::lanes::layout(vec![
        commit("A", &["B"]),
        commit("X", &["B"]),
        commit("B", &[]),
    ]);
    for e in out.iter().filter(|e| !e.is_connector_only) {
        assert_eq!(
            strip_ansi(&e.graph).chars().position(|c| c == '*'),
            Some(2 * e.lane)
        );
    }
}

#[test]
fn enter_copies_on_folded_pills_instead_of_unfolding() {
    let mut app = make_test_app();
    app.repo.collapse_all = true;
    app.doc_dirty = true;
    assert!(strip_ansi(&app.render_once_plain()).contains("3 stacked · abc1234"));

    // Branch-head stack pill: copies the branch name and stays folded.
    app.selected_key = "stack:abc1234".to_string();
    app.handle_key_sequence("\r");
    assert_eq!(app.toast_msg, "Copied branch: feat/watchgit");
    assert!(strip_ansi(&app.render_once_plain()).contains("3 stacked · abc1234"));

    // Open HEAD and all commits below it.
    app.handle_key_sequence("\x1b[C");
    assert_eq!(app.selected_key, "commit:abc1234567890");
    let _ = app.render_once_plain();
    // Fold the ref-less stack below HEAD back into a pill; Enter copies its head hash and stays folded.
    app.selected_key = "commit:def5678901234".to_string();
    app.handle_key_sequence("\x1b[D");
    assert_eq!(app.selected_key, "stack:def5678");
    let _ = app.render_once_plain();
    app.handle_key_sequence("\r");
    assert_eq!(app.toast_msg, "Copied: def5678");
    assert!(strip_ansi(&app.render_once_plain()).contains("● ▸ 2 stacked"));

    // Right still unfolds the whole pill.
    app.handle_key_sequence("\x1b[C");
    assert_eq!(app.selected_key, "commit:def5678901234");
}

/// Every `│` needs a stroke above and below in the rows that are actually shown.
fn dangling_lanes(graphs: &[String]) -> Vec<String> {
    const UP: &str = "│├┤┼*╭╮";
    const DOWN: &str = "│├┤┼*╰╯";
    let rows: Vec<Vec<char>> = graphs.iter().map(|g| g.chars().collect()).collect();
    let at = |r: usize, c: usize| rows[r].get(c).copied().unwrap_or(' ');
    let mut bad = Vec::new();
    for r in 1..rows.len().saturating_sub(1) {
        for c in (0..rows[r].len()).step_by(2) {
            if rows[r][c] == '│' && (!UP.contains(at(r - 1, c)) || !DOWN.contains(at(r + 1, c))) {
                bad.push(format!(
                    "row {r} col {c}: {:?}",
                    [
                        graphs[r - 1].as_str(),
                        graphs[r].as_str(),
                        graphs[r + 1].as_str()
                    ]
                ));
            }
        }
    }
    bad
}

#[test]
fn deep_fold_spans_never_leave_dangling_lanes() {
    let mut seed = 0x2545F491u64;
    let mut rnd = |n: u64| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) % n
    };
    let (mut folded, mut multi) = (0, 0);
    for _ in 0..300 {
        let n = 8 + rnd(40) as usize;
        let entries: Vec<LogEntry> = (0..n)
            .map(|i| {
                let mut ps = Vec::new();
                let p0 = i + 1 + if rnd(3) == 0 { rnd(4) as usize } else { 0 };
                if p0 < n {
                    ps.push(format!("c{p0}"));
                    let p1 = i + 1 + rnd(8) as usize;
                    if rnd(6) == 0 && p1 < n && p1 != p0 {
                        ps.push(format!("c{p1}"));
                    }
                }
                let ps: Vec<&str> = ps.iter().map(String::as_str).collect();
                commit(&format!("c{i}"), &ps)
            })
            .collect();
        let rows = crate::lanes::layout(entries);
        let graph = |e: &LogEntry| strip_ansi(&e.graph).trim_end().to_string();
        let all: Vec<String> = rows.iter().map(graph).collect();
        assert!(
            dangling_lanes(&all).is_empty(),
            "layout itself: {:?}",
            dangling_lanes(&all)
        );

        for (i, e) in rows
            .iter()
            .enumerate()
            .filter(|(_, e)| !e.is_connector_only)
        {
            assert!(e.span_end > i && e.span_count >= 1);
            if e.span_end == i + 1 {
                continue;
            }
            folded += 1;
            multi += (e.span_count > 1) as usize;
            let shown: Vec<String> = rows[..=i]
                .iter()
                .chain(&rows[e.span_end..])
                .map(graph)
                .collect();
            let bad = dangling_lanes(&shown);
            assert!(
                bad.is_empty(),
                "folding row {i} (span to {}): {bad:?}\nfull:\n{}",
                e.span_end,
                all.join("\n")
            );
        }
    }
    assert!(
        folded > 1000 && multi > 200,
        "folded {folded}, multi-commit {multi}"
    );
}

#[test]
fn deep_fold_hides_side_branches_that_start_and_end_inside() {
    // HEAD chain A-B-C-D with a side branch X off C: folding A hides everything, folding B keeps A.
    let rows = crate::lanes::layout(vec![
        commit("A", &["B"]),
        commit("B", &["C"]),
        commit("X", &["C"]),
        commit("C", &["D"]),
        commit("D", &[]),
    ]);
    let a = &rows[0];
    assert_eq!(
        (a.span_end, a.span_count),
        (rows.len(), 5),
        "A hides B, X, C, D and the join row"
    );
    // A side branch's own span stops at its join: it never reaches into the main lane.
    let x = rows.iter().find(|e| e.hash == "X").unwrap();
    assert_eq!(x.span_count, 1);
}

#[test]
fn left_folds_branch_head_with_everything_below_and_right_steps_back() {
    let mut app = make_test_app();
    app.section_collapsed.insert("status".into(), true);
    app.section_collapsed.insert("diff".into(), true);
    let mk = |h: &str, ps: &[&str], refs: &[&str]| LogEntry {
        refs: refs.iter().map(|r| r.to_string()).collect(),
        subject: format!("subject {h}"),
        is_head: h == "A",
        ..commit(h, ps)
    };
    // main lane A-B-C-D-E; side branch `feat/side` S1-S2 forks off C and holds a ref-less commit.
    app.repo.log_entries = crate::lanes::layout(vec![
        mk("A", &["B"], &["HEAD -> refs/heads/feat/head"]),
        mk("B", &["C"], &[]),
        mk("S1", &["S2"], &["refs/heads/feat/side"]),
        mk("S2", &["C"], &[]),
        mk("C", &["D"], &[]),
        mk("D", &["E"], &[]),
        mk("E", &[], &[]),
    ]);
    app.doc_dirty = true;
    let text = |app: &mut TuiApp| strip_ansi(&app.render_once_plain());
    let log = |t: &str| t[t.find("Log (").unwrap()..].to_string();
    let _ = text(&mut app);

    // Side branch folds with its own stack: 2 commits, and the fold stops at its join.
    app.selected_key = "commit:S1".to_string();
    app.handle_key_sequence("\x1b[D");
    assert_eq!(app.selected_key, "stack:S1");
    let t = log(&text(&mut app));
    assert!(
        t.contains("feat/side") && t.contains("2 stacked · S1"),
        "{t}"
    );
    assert!(t.contains("├─╯"), "join row stays: {t}");

    // Right restores the side branch; Left on B folds B, C, D, E and the side branch that ends inside.
    app.handle_key_sequence("\x1b[C");
    let _ = text(&mut app);
    app.selected_key = "commit:B".to_string();
    app.handle_key_sequence("\x1b[D"); // card -> pill
    assert_eq!(app.selected_key, "stack:B");
    let _ = text(&mut app);
    app.handle_key_sequence("\x1b[D"); // pill -> deep fold
    let deep = log(&text(&mut app));
    assert!(deep.contains("6 stacked · B"), "B, S1, S2, C, D, E: {deep}");
    assert!(
        !deep.contains("feat/side") && !deep.contains("├─╯"),
        "side branch hidden with it: {deep}"
    );

    // Right steps back one level, again restores the cards.
    app.handle_key_sequence("\x1b[C");
    assert!(log(&text(&mut app)).contains("feat/side"));
    assert_eq!(app.selected_key, "stack:B");
    let _ = text(&mut app);

    // Folding the branch head itself hides the whole chain.
    app.selected_key = "commit:A".to_string();
    app.repo.folded_spans.clear();
    app.handle_key_sequence("\x1b[D");
    let _ = text(&mut app);
    app.handle_key_sequence("\x1b[D");
    let all = log(&text(&mut app));
    let rows = all.lines().count();
    assert!(all.contains("feat/head") && rows <= 3, "{all}");
}

#[test]
fn theme_legacy_alias_proxxied_maps_to_emerald() {
    assert_eq!(Theme::from_name("proxxied"), Theme::emerald());
    assert_eq!(Theme::canonical_name("proxxied"), "emerald");
}

#[test]
fn default_config_file_matches_default_serialization() {
    assert_eq!(
        include_str!("../default_config.toml"),
        Config::default().to_toml_string()
    );
}

#[test]
fn logger_rotates_and_reopens_fresh_file() {
    let dir = std::env::temp_dir().join(format!("watchgit-log-test-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let log_path = dir.join("test.log");
    let log_str = log_path.to_string_lossy().into_owned();
    std::fs::write(&log_path, vec![b'x'; 128]).unwrap();

    assert!(crate::logger::rotate_if_needed(&log_str, 64));
    assert!(!log_path.exists());
    assert!(dir.join("test.log.1").exists());
    assert!(!crate::logger::rotate_if_needed(&log_str, 64));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn safe_checkout_handles_multibyte_utf8_branch_name() {
    let mut app = make_test_app();
    let long_utf8_branch = "feat/日本語ブランチ名-テスト-長い名前-12345";
    app.safe_checkout(long_utf8_branch, false);
    assert!(app.toast_is_err);
    assert!(app.toast_msg.contains("Checkout blocked"));
}

#[test]
fn json_parser_handles_nested_objects_escapes_and_utf8() {
    let raw = r#"[
        {
            "number": 101,
            "headRefName": "feat/\"quoted\"-日本語",
            "reviewDecision": "APPROVED",
            "url": "https://github.com/example/repo/pull/101",
            "comments": [{"id": 1}, {"id": 2}],
            "statusCheckRollup": [
                {"url": "https://ci.example/1", "conclusion": "SUCCESS", "status": "COMPLETED"},
                {"url": "https://ci.example/2", "conclusion": "", "status": "IN_PROGRESS"}
            ]
        }
    ]"#;
    let map = crate::git::parse_github_prs_json(raw);
    let pr = map.get("feat/\"quoted\"-日本語").expect("PR should parse");
    assert_eq!(pr.number, 101);
    assert_eq!(pr.url, "https://github.com/example/repo/pull/101");
    assert_eq!(pr.comments, 2);
    assert_eq!(pr.checks_pass, 1);
    assert_eq!(pr.checks_pending, 1);
}

#[test]
fn unrecognized_csi_sequences_do_not_trigger_normal_keys() {
    let mut app = make_test_app();
    app.overlay = Overlay::Help;
    // Ctrl+Right (\x1b[1;5C), Delete (\x1b[3~), F1 (\x1bOP)
    app.handle_key_sequence("\x1b[1;5C\x1b[3~\x1bOP");
    assert_eq!(app.overlay, Overlay::Help);
    assert_eq!(app.prompt, PromptMode::None);
}

#[test]
fn cli_arg_parsing() {
    use crate::{parse_cli_args, CliOutcome};

    assert_eq!(parse_cli_args(["--help"]).unwrap(), CliOutcome::Help);
    assert_eq!(parse_cli_args(["-V"]).unwrap(), CliOutcome::Version);

    let CliOutcome::Run(parsed) = parse_cli_args([
        "--once",
        "--theme=nord",
        "--limit=40",
        "--cols",
        "120",
        "--rows",
        "40",
        "/tmp/repo",
    ])
    .unwrap() else {
        panic!("expected Run");
    };
    assert!(parsed.once);
    assert_eq!(parsed.theme.as_deref(), Some("nord"));
    assert_eq!(parsed.limit, Some(40));
    assert_eq!(parsed.fixed_cols, Some(120));
    assert_eq!(parsed.fixed_rows, Some(40));
    assert_eq!(parsed.watch_dir, "/tmp/repo");

    assert!(parse_cli_args(["--theme"]).is_err());
    assert!(parse_cli_args(["--limit=abc"]).is_err());
    assert!(parse_cli_args(["--unknown-flag"]).is_err());
}

#[test]
fn parse_numstat_handles_text_and_binary() {
    let raw = "10\t2\tsrc/main.rs\n-\t-\tassets/logo.png\n";
    let parsed = crate::git::parse_numstat(raw);
    assert_eq!(parsed.get("src/main.rs"), Some(&(10, 2, false)));
    assert_eq!(parsed.get("assets/logo.png"), Some(&(0, 0, true)));
}

#[test]
fn real_git_repo_snapshot_and_once_render() {
    use std::process::Command;

    let tmp = std::env::temp_dir().join(format!("watchgit-repo-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    let run_git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&tmp)
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "tester@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "tester@example.com")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };

    run_git(&["init", "-b", "main"]);
    std::fs::write(tmp.join("README.md"), "hello\n").unwrap();
    run_git(&["add", "README.md"]);
    run_git(&["commit", "-m", "initial commit"]);

    run_git(&["checkout", "-b", "feat/side"]);
    std::fs::write(tmp.join("side.txt"), "side\n").unwrap();
    run_git(&["add", "side.txt"]);
    run_git(&["commit", "-m", "side commit"]);

    run_git(&["checkout", "main"]);
    run_git(&["merge", "--no-ff", "feat/side", "-m", "merge side"]);

    std::fs::write(tmp.join("README.md"), "hello\nworld\n").unwrap();
    std::fs::write(tmp.join("empty.txt"), "").unwrap();

    let dir_str = tmp.to_string_lossy().into_owned();
    let git_dir = crate::watcher::resolve_git_dir(&dir_str);
    let mut repo = RepoState::new(&dir_str, git_dir, 25);
    repo.refresh_sync();

    assert_eq!(repo.branch, "main");
    let empty_entry = repo
        .wc_files
        .iter()
        .find(|f| f.path == "empty.txt")
        .unwrap();
    assert_eq!(empty_entry.added, 0);

    let mut app = TuiApp::new(
        repo,
        Config::default(),
        None,
        Some(100),
        Some(30),
        "/tmp/watchgit-test.log".into(),
    );
    let rendered = strip_ansi(&app.render_once_plain());
    assert!(rendered.contains("merge side"), "{rendered}");
    assert!(rendered.contains("empty.txt"), "{rendered}");

    let _ = std::fs::remove_dir_all(&tmp);
}
