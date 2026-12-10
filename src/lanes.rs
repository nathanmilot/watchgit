//! Lane layout for the log graph. Draws the DAG from parent hashes instead of translating git's
//! ASCII graph, so forks, joins and crossings always line up. Output rows use `*` for the node
//! (`style_jj_graph` turns it into `@`/`◯`/`◆`) and unicode box glyphs for everything else.

use crate::git::LogEntry;

const COLORS: [&str; 8] = [
    "\x1b[38;2;97;175;239m",
    "\x1b[38;2;224;108;117m",
    "\x1b[38;2;152;195;121m",
    "\x1b[38;2;229;192;123m",
    "\x1b[38;2;198;120;221m",
    "\x1b[38;2;86;182;194m",
    "\x1b[38;2;209;154;102m",
    "\x1b[38;2;232;130;190m",
];

struct Lane {
    hash: String,
    color: usize,
    run: usize,
}

/// One lane's life: the row that opens it to the last row that draws it, and the commits on it.
struct Run {
    born: usize,
    died: usize,
    nodes: Vec<usize>,
}

type Cells = Vec<(char, Option<usize>)>;

#[derive(Clone, Copy)]
enum Edge {
    /// New lane for a merge's extra parent; the node's lane continues.
    Fork,
    /// Extra parent already has a lane; both lanes continue.
    Merge,
    /// The node's lane ends by joining the lane that holds its parent.
    Join,
}

fn render(cells: &Cells) -> String {
    let mut out = String::new();
    for &(ch, color) in cells {
        match color {
            Some(c) => {
                out.push_str(COLORS[c % COLORS.len()]);
                out.push(ch);
                out.push_str("\x1b[0m");
            }
            None => out.push(ch),
        }
    }
    out
}

fn blank(lanes: &[Option<Lane>], min_width: usize) -> Cells {
    let mut cells = vec![(' ', None); 2 * lanes.len().max(min_width)];
    for (i, l) in lanes.iter().enumerate() {
        if let Some(l) = l {
            cells[2 * i] = ('│', Some(l.color));
        }
    }
    cells
}

fn row(graph: String, connector: bool) -> LogEntry {
    LogEntry {
        graph,
        is_connector_only: connector,
        ..Default::default()
    }
}

fn connector(lanes: &[Option<Lane>], col: usize, other: usize, kind: Edge) -> LogEntry {
    let mut cells = blank(lanes, col.max(other) + 1);
    let col_c = lanes[col].as_ref().map_or(0, |l| l.color);
    let oth_c = lanes[other].as_ref().map_or(0, |l| l.color);
    let edge_c = if matches!(kind, Edge::Join) {
        col_c
    } else {
        oth_c
    };
    let (lo, hi) = (col.min(other), col.max(other));
    for (x, cell) in cells.iter_mut().enumerate().take(2 * hi).skip(2 * lo + 1) {
        let crossing = x % 2 == 0 && cell.0 == '│';
        *cell = (if crossing { '┼' } else { '─' }, Some(edge_c));
    }
    let col_left = col < other;
    let (at_col, at_other) = match kind {
        Edge::Fork => (
            if col_left { '├' } else { '┤' },
            if col_left { '╮' } else { '╭' },
        ),
        Edge::Merge => (
            if col_left { '├' } else { '┤' },
            if col_left { '┤' } else { '├' },
        ),
        Edge::Join => (
            if col_left { '╰' } else { '╯' },
            if col_left { '┤' } else { '├' },
        ),
    };
    cells[2 * col] = (
        at_col,
        Some(if matches!(kind, Edge::Join) {
            edge_c
        } else {
            col_c
        }),
    );
    cells[2 * other] = (at_other, Some(oth_c));
    row(render(&cells), true)
}

fn find(lanes: &[Option<Lane>], hash: &str) -> Option<usize> {
    lanes
        .iter()
        .position(|l| l.as_ref().is_some_and(|l| l.hash == hash))
}

/// First free slot after `after` (reusing gaps keeps the graph narrow), else a new rightmost lane.
fn free_slot(lanes: &mut Vec<Option<Lane>>, after: Option<usize>) -> usize {
    let start = after.map_or(0, |a| a + 1);
    if let Some(i) = (start..lanes.len()).find(|&i| lanes[i].is_none()) {
        return i;
    }
    lanes.push(None);
    lanes.len() - 1
}

/// Turn commits in topological order (children first, `parents` set) into graph rows:
/// sets `graph`, `lane` and the fold span on each commit and inserts connector-only rows after forks
/// and joins. Each lane keeps the color it was opened with, so one branch reads as one run.
pub fn layout(entries: Vec<LogEntry>) -> Vec<LogEntry> {
    let mut out: Vec<LogEntry> = Vec::with_capacity(entries.len() + entries.len() / 4);
    let mut lanes: Vec<Option<Lane>> = Vec::new();
    let mut runs: Vec<Run> = Vec::new();
    let mut next_color = 0;

    fn open(
        lanes: &mut [Option<Lane>],
        runs: &mut Vec<Run>,
        slot: usize,
        hash: &str,
        color: usize,
        row: usize,
    ) {
        runs.push(Run {
            born: row,
            died: row,
            nodes: Vec::new(),
        });
        lanes[slot] = Some(Lane {
            hash: hash.to_string(),
            color,
            run: runs.len() - 1,
        });
    }
    // A run lives until the last row that still draws it.
    fn touch(lanes: &[Option<Lane>], runs: &mut [Run], row: usize) {
        for l in lanes.iter().flatten() {
            runs[l.run].died = row;
        }
    }

    for mut e in entries {
        let col = match find(&lanes, &e.hash) {
            Some(c) => c,
            None => {
                let c = free_slot(&mut lanes, None);
                open(&mut lanes, &mut runs, c, &e.hash, next_color, out.len());
                next_color += 1;
                c
            }
        };

        let mut cells = blank(&lanes, col + 1);
        let lane = lanes[col].as_ref().unwrap();
        cells[2 * col] = ('*', Some(lane.color));
        e.graph = render(&cells);
        e.lane = col;
        e.run = lane.run;
        runs[lane.run].nodes.push(out.len());
        touch(&lanes, &mut runs, out.len());
        let parents = e.parents.clone();
        out.push(e);

        for pk in parents.iter().skip(1) {
            if let Some(j) = find(&lanes, pk) {
                out.push(connector(&lanes, col, j, Edge::Merge));
            } else {
                let n = free_slot(&mut lanes, Some(col));
                open(&mut lanes, &mut runs, n, pk, next_color, out.len());
                next_color += 1;
                out.push(connector(&lanes, col, n, Edge::Fork));
            }
            touch(&lanes, &mut runs, out.len() - 1);
        }
        match parents.first() {
            None => lanes[col] = None,
            Some(p0) => match find(&lanes, p0) {
                Some(j) => {
                    out.push(connector(&lanes, col, j, Edge::Join));
                    touch(&lanes, &mut runs, out.len() - 1);
                    lanes[col] = None;
                }
                None => lanes[col].as_mut().unwrap().hash = p0.clone(),
            },
        }
        while matches!(lanes.last(), Some(None)) {
            lanes.pop();
        }
    }

    for i in 0..out.len() {
        if !out[i].is_connector_only {
            let (end, count) = fold_span(&out, &runs, i);
            out[i].span_end = end;
            out[i].span_count = count;
        }
    }
    out
}

/// Rows `[i, end)` that fold into commit `i`: the rest of its lane plus every branch that opens and closes
/// inside. The span stops short of any other lane that crosses its edge (opens inside and lives on, or
/// comes from above and ends inside), since hiding part of it would leave a dangling lane.
/// Returns `(end, commits hidden including i)`.
fn fold_span(rows: &[LogEntry], runs: &[Run], i: usize) -> (usize, usize) {
    let r = rows[i].run;
    let mut end = *runs[r].nodes.last().unwrap();
    loop {
        let mut cut = usize::MAX;
        for (q, run) in runs.iter().enumerate() {
            if q == r || run.died < i || run.born > end {
                continue;
            }
            let inside = run.born > i && run.died <= end;
            let from_above_and_ends_inside = run.born <= i && run.died <= end;
            let conflict = if inside {
                None
            } else if run.born > i {
                Some(run.born)
            } else if from_above_and_ends_inside {
                Some(
                    run.nodes
                        .iter()
                        .copied()
                        .find(|&n| n > i)
                        .unwrap_or(run.died)
                        .min(run.died),
                )
            } else {
                None // passes through the whole span
            };
            if let Some(c) = conflict {
                cut = cut.min(c);
            }
        }
        if cut == usize::MAX {
            break;
        }
        end = runs[r]
            .nodes
            .iter()
            .copied()
            .filter(|&n| n < cut)
            .max()
            .unwrap_or(i);
        if end == i {
            break;
        }
    }
    let count = rows[i..=end]
        .iter()
        .filter(|e| !e.is_connector_only)
        .count();
    (end + 1, count)
}
