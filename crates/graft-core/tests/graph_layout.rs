// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The lane layout against the Kotlin app's golden files (`tests/fixtures/layout/`, imported in S0-5).
//! The histories are the ones from the Kotlin `LaneLayoutTest`, so a byte-identical render means the Rust
//! layout makes the same lanes, colors and lines.

use std::collections::HashMap;
use std::fmt::Write;
use std::path::PathBuf;

use graft_core::graph::{Kind, LaneLayout, RowView};

/// `"name: parent1 parent2"` entries in topological order, as the Kotlin test writes them.
struct History {
    names: Vec<String>,
    parents: Vec<Vec<u32>>,
}

fn history(entries: &[&str]) -> History {
    let parsed: Vec<(&str, &str)> = entries
        .iter()
        .map(|e| {
            let (name, parents) = e.split_once(':').unwrap();
            (name.trim(), parents.trim())
        })
        .collect();
    let ids: HashMap<&str, u32> = parsed
        .iter()
        .enumerate()
        .map(|(i, (name, _))| (*name, i as u32 + 1))
        .collect();
    History {
        names: parsed.iter().map(|(n, _)| (*n).to_owned()).collect(),
        parents: parsed
            .iter()
            .map(|(_, p)| p.split_whitespace().map(|n| ids[n]).collect())
            .collect(),
    }
}

fn lay_out(h: &History) -> LaneLayout<u32> {
    let mut layout = LaneLayout::new();
    for (i, parents) in h.parents.iter().enumerate() {
        assert_eq!(layout.next(i as u32 + 1, parents), i);
    }
    layout
}

/// A row's segments in drawing order: per lane its TOP edge or pass-through, then the BOTTOM edges.
fn segments(row: &RowView<'_>, layout: &LaneLayout<u32>) -> Vec<(&'static str, usize, usize, u32)> {
    let mut out = Vec::new();
    for lane in 0..row.width {
        let top = row
            .edges
            .iter()
            .find(|e| e.kind() == Kind::Top && e.from() == lane);
        let through = layout.through(row.index, lane);
        match (top, through) {
            (Some(top), None) => out.push(("TOP", top.from(), top.to(), top.color())),
            (Some(_), Some(_)) => panic!(
                "row {}: lane {lane} ends at the node and passes through",
                row.index
            ),
            (None, Some(color)) => out.push(("THROUGH", lane, lane, color)),
            (None, None) => {}
        }
    }
    for e in row.edges.iter().filter(|e| e.kind() == Kind::Bottom) {
        out.push(("BOTTOM", e.from(), e.to(), e.color()));
    }
    out
}

/// The Kotlin test's invariants, checked on every row.
fn check_invariants(h: &History, layout: &LaneLayout<u32>) {
    let mut above: HashMap<usize, u32> = HashMap::new();
    for i in 0..layout.row_count() {
        let row = layout.row(i);
        let name = &h.names[i];
        let segs = segments(&row, layout);
        let top: HashMap<usize, u32> = segs
            .iter()
            .filter(|s| s.0 != "BOTTOM")
            .map(|s| (s.1, s.3))
            .collect();
        let bottom: HashMap<usize, u32> = segs
            .iter()
            .filter(|s| s.0 != "TOP")
            .map(|s| (s.2, s.3))
            .collect();
        assert_eq!(
            above, top,
            "lanes entering {name} are the lanes leaving the row above"
        );
        assert!(
            segs.iter()
                .filter(|s| s.0 == "TOP")
                .all(|s| s.2 == row.lane),
            "{name}: TOP ends at the node"
        );
        assert!(
            segs.iter()
                .filter(|s| s.0 == "BOTTOM")
                .all(|s| s.1 == row.lane),
            "{name}: BOTTOM starts at the node"
        );
        assert!(
            segs.iter()
                .filter(|s| s.0 == "THROUGH")
                .all(|s| s.1 != row.lane),
            "{name}: no line through the node"
        );
        assert!(
            segs.iter().all(|s| s.1 < row.width && s.2 < row.width),
            "{name} fits its width"
        );
        assert_eq!(
            h.parents[i].len(),
            segs.iter().filter(|s| s.0 == "BOTTOM").count(),
            "{name}: one line per parent"
        );
        if !h.parents[i].is_empty() {
            let first = segs.iter().find(|s| s.0 == "BOTTOM").unwrap();
            assert_eq!(row.lane, first.2, "{name}: the first parent keeps the lane");
            assert_eq!(
                row.color, first.3,
                "{name}: the first parent keeps the color"
            );
        }
        above = bottom;
    }
    assert!(above.is_empty(), "every line ends at a commit");
}

fn render(h: &History, layout: &LaneLayout<u32>) -> String {
    let lane_width = (0..layout.row_count())
        .map(|i| layout.row(i).width)
        .max()
        .unwrap_or(0);
    let mut out = String::new();
    for i in 0..layout.row_count() {
        let row = layout.row(i);
        let segs = segments(&row, layout);
        let mut lanes = vec![' '; lane_width * 2];
        for s in &segs {
            match s.0 {
                "THROUGH" => lanes[s.1 * 2] = '|',
                "TOP" if s.1 != row.lane => lanes[s.1 * 2] = '/',
                "BOTTOM" if s.2 != row.lane => lanes[s.2 * 2] = '\\',
                _ => {}
            }
        }
        lanes[row.lane * 2] = '*';
        let text: String = lanes.into_iter().collect();
        let subject = if h.names[i].is_empty() {
            "(empty)"
        } else {
            &h.names[i]
        };
        let joined: Vec<String> = segs
            .iter()
            .map(|s| format!("{} {}>{} c{}", s.0, s.1, s.2, s.3))
            .collect();
        writeln!(
            out,
            "{text} {subject:<16} lane {} c{} | {}",
            row.lane,
            row.color,
            joined.join(", ")
        )
        .unwrap();
    }
    out
}

fn golden(case: &str, entries: &[&str]) {
    let h = history(entries);
    let layout = lay_out(&h);
    check_invariants(&h, &layout);
    let path: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "..",
        "..",
        "tests",
        "fixtures",
        "layout",
        &format!("{case}.txt"),
    ]
    .iter()
    .collect();
    let want = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .replace("\r\n", "\n");
    assert_eq!(render(&h, &layout), want, "golden file layout/{case}.txt");
}

#[test]
fn linear() {
    golden("linear", &["C: B", "B: A", "A:"]);
}

#[test]
fn branch_and_merge() {
    golden(
        "branch-and-merge",
        &["M: C F", "F: B", "C: B", "B: A", "A:"],
    );
}

#[test]
fn criss_cross() {
    golden(
        "criss-cross",
        &[
            "X1: A2 B2",
            "Y1: B2 A2",
            "A2: A1 B1",
            "B2: B1 A1",
            "A1: R",
            "B1: R",
            "R:",
        ],
    );
}

#[test]
fn octopus() {
    golden("octopus", &["O: M A B C", "A: M", "B: M", "C: M", "M:"]);
}

#[test]
fn several_roots() {
    golden("several-roots", &["M: A D", "Z: Y", "A:", "Y:", "D:"]);
}

#[test]
fn long_running_branch() {
    golden(
        "long-running-branch",
        &[
            "M3: M2 D3",
            "D3: D2 M1",
            "M2: M1",
            "D2: D1",
            "M1: M0",
            "D1: M0",
            "M0:",
        ],
    );
}

#[test]
fn merge_after_merge() {
    golden(
        "merge-after-merge",
        &["M1: M2 A", "A: M2", "M2: M3 B", "B: M3", "M3:"],
    );
}

#[test]
fn lane_reuse() {
    golden("lane-reuse", &["T: A B", "B: A", "A:", "Z: Y", "Y:"]);
}

#[test]
fn graph_repo() {
    golden(
        "graph-repo",
        &[
            "crafted: empty",
            "empty: octopus",
            "octopus: merge-docs work-a work-b work-c",
            "work-c: merge-docs",
            "work-b: merge-docs",
            "work-a: merge-docs",
            "merge-docs: merge-feature docs-root",
            "docs-root:",
            "merge-feature: main-2 feature-work",
            "feature-work: init",
            "main-2: init",
            "init:",
        ],
    );
}

#[test]
fn runs_describe_the_same_lines_as_through() {
    let h = history(&[
        "M3: M2 D3",
        "D3: D2 M1",
        "M2: M1",
        "D2: D1",
        "M1: M0",
        "D1: M0",
        "M0:",
    ]);
    let layout = lay_out(&h);
    let runs = layout.runs_between(0, layout.row_count() - 1);
    for i in 0..layout.row_count() {
        for lane in 0..layout.row(i).width {
            let from_runs = runs
                .iter()
                .find(|r| r.lane == lane && r.first <= i && i <= r.last)
                .map(|r| r.color);
            assert_eq!(from_runs, layout.through(i, lane), "row {i} lane {lane}");
        }
    }
}
