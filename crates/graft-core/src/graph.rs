// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Lane layout for the commit graph (ADR-31, Commit Graph note).
//!
//! A port of the Kotlin app's incremental algorithm, so the Kotlin golden files under
//! `tests/fixtures/layout/` still hold. `waiting[i]` is the commit lane `i` is waiting for, or `None` when
//! the lane is free. Lanes never shift sideways: a freed lane is reused by the next line that needs one, which
//! keeps every pass-through line vertical and makes a row depend only on the rows above it (so the layout runs
//! while `git log` streams). A lane whose line ends at a node is not free until the next row: handed to a merged
//! parent on the same row, the line going out would paint over the one coming in.
//!
//! Colors follow branches, not lane indexes: a commit's first parent inherits its color, and each new line (a
//! branch tip, or a merged parent nobody was waiting for yet) takes the next color number.
//!
//! Rows keep only the lines that touch their node ([`Edge`]). Lines passing by are kept once per stretch, as
//! runs of rows ([`Run`]): a large history keeps hundreds of lanes open at once, and an edge per lane per row
//! was 3.5 GB on the Linux kernel in the Kotlin app. A canvas draws a run as one vertical line.

/// Most lanes a graph may have; `Edge` packs a lane in 15 bits.
pub const MAX_LANES: usize = 0x7FFF;

/// Which half of the row an edge is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// From the top of the row, in lane `from`, into the node (in lane `to`).
    Top,
    /// From the node (lane `from`) to the bottom of the row, in lane `to`.
    Bottom,
}

/// One line touching a row's node. Packed in 8 bytes: color 32 | from 15 | to 16 | kind 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edge(u64);

impl Edge {
    fn new(kind: Kind, from: usize, to: usize, color: u32) -> Self {
        let kind = u64::from(kind == Kind::Bottom);
        Edge(u64::from(color) << 32 | (from as u64) << 17 | (to as u64) << 1 | kind)
    }

    pub fn kind(self) -> Kind {
        if self.0 & 1 == 1 {
            Kind::Bottom
        } else {
            Kind::Top
        }
    }

    pub fn from(self) -> usize {
        (self.0 >> 17 & 0x7FFF) as usize
    }

    pub fn to(self) -> usize {
        (self.0 >> 1 & 0xFFFF) as usize
    }

    pub fn color(self) -> u32 {
        (self.0 >> 32) as u32
    }
}

/// A line that passes straight through lane `lane` on rows `first..=last`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub lane: usize,
    pub first: usize,
    pub last: usize,
    pub color: u32,
}

#[derive(Clone, Copy, Debug)]
struct RowMeta {
    lane: u16,
    width: u16,
    color: u32,
    edges_start: u32,
}

/// What the layout knows about one row.
#[derive(Clone, Copy, Debug)]
pub struct RowView<'a> {
    pub index: usize,
    pub lane: usize,
    pub color: u32,
    /// Lanes the row spans, node and passing lines included.
    pub width: usize,
    pub edges: &'a [Edge],
}

/// One row of a [`Window`], owning its edges.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowRow {
    pub index: usize,
    pub lane: usize,
    pub color: u32,
    pub width: usize,
    pub edges: Vec<Edge>,
}

/// What a canvas needs to draw rows `first..=last`: those rows, and every pass-through run that touches them
/// (a run may start above the window and end below it; the canvas clips it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    pub rows: Vec<WindowRow>,
    pub runs: Vec<Run>,
}

impl Window {
    /// The color of the line passing straight through `lane` on `row`, from the runs.
    pub fn through(&self, row: usize, lane: usize) -> Option<u32> {
        self.runs
            .iter()
            .find(|r| r.lane == lane && r.first <= row && row <= r.last)
            .map(|r| r.color)
    }
}

#[derive(Clone, Copy, Debug)]
struct ClosedRun {
    first: u32,
    last: u32,
    color: u32,
}

/// The incremental layout. `K` identifies a commit (its hash, or an index). Not thread-safe: lay out and query
/// on one thread, or behind a lock.
pub struct LaneLayout<K> {
    waiting: Vec<Option<K>>,
    colors: Vec<u32>,
    /// The row whose bottom edge opened each lane's current line.
    opened: Vec<u32>,
    next_color: u32,
    /// Closed pass-through runs per lane, in row order.
    runs: Vec<Vec<ClosedRun>>,
    rows: Vec<RowMeta>,
    edges: Vec<Edge>,
    widest: usize,
}

impl<K: Copy + Eq> Default for LaneLayout<K> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K: Copy + Eq> LaneLayout<K> {
    pub fn new() -> Self {
        Self {
            waiting: Vec::new(),
            colors: Vec::new(),
            opened: Vec::new(),
            next_color: 0,
            runs: Vec::new(),
            rows: Vec::new(),
            edges: Vec::new(),
            widest: 0,
        }
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// The most lanes any row so far spans.
    pub fn widest(&self) -> usize {
        self.widest
    }

    /// Lays out the next commit (children come before parents) and returns its row index.
    ///
    /// # Panics
    /// If the graph needs more than [`MAX_LANES`] lanes.
    pub fn next(&mut self, id: K, parents: &[K]) -> usize {
        let row = self.rows.len();
        let edges_start = self.edges.len();

        // The node goes in the first lane waiting for this commit, or the first free lane for a new tip.
        let found = self.waiting.iter().position(|w| *w == Some(id));
        let (lane, color) = match found {
            Some(lane) => (lane, self.colors[lane]),
            None => {
                let lane = self.free_lane(None);
                let color = self.next_color;
                self.next_color += 1;
                (lane, color)
            }
        };

        // Lines arriving at the node; each ends the lane's pass-through run. Lanes other than the node's still
        // hold this commit while its parents are placed, so no new line takes one.
        for i in 0..self.waiting.len() {
            if self.waiting[i] == Some(id) {
                self.edges
                    .push(Edge::new(Kind::Top, i, lane, self.colors[i]));
                self.close_run(i, row);
            }
        }

        // The first parent continues in the node's lane with its color; the others join a lane already waiting
        // for them, or open a new line in a free lane.
        match parents.split_first() {
            None => self.set(lane, None, color),
            Some((first, rest)) => {
                self.set(lane, Some(*first), color);
                self.opened[lane] = row as u32;
                self.edges.push(Edge::new(Kind::Bottom, lane, lane, color));
                for parent in rest {
                    let existing = self
                        .waiting
                        .iter()
                        .enumerate()
                        .position(|(i, w)| i != lane && *w == Some(*parent));
                    let target = match existing {
                        Some(target) => target,
                        None => {
                            let target = self.free_lane(Some(lane));
                            let color = self.next_color;
                            self.next_color += 1;
                            self.set(target, Some(*parent), color);
                            self.opened[target] = row as u32;
                            target
                        }
                    };
                    self.edges
                        .push(Edge::new(Kind::Bottom, lane, target, self.colors[target]));
                }
            }
        }

        // A second line into this commit ends here.
        for i in 0..self.waiting.len() {
            if i != lane && self.waiting[i] == Some(id) {
                self.waiting[i] = None;
            }
        }

        let width = self.waiting.len().max(lane + 1);
        while matches!(self.waiting.last(), Some(None)) {
            self.waiting.pop();
            self.colors.pop();
            self.opened.pop();
        }
        self.rows.push(RowMeta {
            lane: lane as u16,
            width: width as u16,
            color,
            edges_start: u32::try_from(edges_start).expect("fewer than 4 billion edges"),
        });
        self.widest = self.widest.max(width);
        row
    }

    pub fn row(&self, index: usize) -> RowView<'_> {
        let meta = self.rows[index];
        let end = self
            .rows
            .get(index + 1)
            .map_or(self.edges.len(), |next| next.edges_start as usize);
        RowView {
            index,
            lane: usize::from(meta.lane),
            color: meta.color,
            width: usize::from(meta.width),
            edges: &self.edges[meta.edges_start as usize..end],
        }
    }

    /// Rows `first..=last` (clamped to the rows laid out so far) with the runs that touch them.
    pub fn window(&self, first: usize, last: usize) -> Window {
        let Some(newest) = self.rows.len().checked_sub(1) else {
            return Window {
                rows: Vec::new(),
                runs: Vec::new(),
            };
        };
        let last = last.min(newest);
        if first > last {
            return Window {
                rows: Vec::new(),
                runs: Vec::new(),
            };
        }
        let rows = (first..=last)
            .map(|i| {
                let row = self.row(i);
                WindowRow {
                    index: i,
                    lane: row.lane,
                    color: row.color,
                    width: row.width,
                    edges: row.edges.to_vec(),
                }
            })
            .collect();
        Window {
            rows,
            runs: self.runs_between(first, last),
        }
    }

    /// The color of the line passing straight through `lane` on `row`, if there is one.
    pub fn through(&self, row: usize, lane: usize) -> Option<u32> {
        if lane < self.waiting.len()
            && self.waiting[lane].is_some()
            && (self.opened[lane] as usize) < row
        {
            return Some(self.colors[lane]);
        }
        let runs = self.runs.get(lane)?;
        // The last run starting at or before `row`.
        let after = runs.partition_point(|r| r.first as usize <= row);
        let run = runs.get(after.checked_sub(1)?)?;
        (run.last as usize >= row).then_some(run.color)
    }

    /// Every pass-through run that touches rows `first..=last`, closed ones and lines still open. A line still
    /// open runs to the last row laid out so far.
    pub fn runs_between(&self, first: usize, last: usize) -> Vec<Run> {
        let mut out = Vec::new();
        for (lane, runs) in self.runs.iter().enumerate() {
            let start = runs.partition_point(|r| (r.last as usize) < first);
            for r in &runs[start..] {
                if r.first as usize > last {
                    break;
                }
                out.push(Run {
                    lane,
                    first: r.first as usize,
                    last: r.last as usize,
                    color: r.color,
                });
            }
        }
        if let Some(newest) = self.rows.len().checked_sub(1) {
            for (lane, waiting) in self.waiting.iter().enumerate() {
                let begins = self.opened[lane] as usize + 1;
                if waiting.is_some() && begins <= newest && begins <= last && newest >= first {
                    out.push(Run {
                        lane,
                        first: begins,
                        last: newest,
                        color: self.colors[lane],
                    });
                }
            }
        }
        out
    }

    /// Records the rows `lane` passed straight through, before its line ends at a node in `row`.
    fn close_run(&mut self, lane: usize, row: usize) {
        let first = self.opened[lane] as usize + 1;
        if first >= row {
            return;
        }
        while self.runs.len() <= lane {
            self.runs.push(Vec::new());
        }
        self.runs[lane].push(ClosedRun {
            first: first as u32,
            last: (row - 1) as u32,
            color: self.colors[lane],
        });
    }

    fn free_lane(&mut self, exclude: Option<usize>) -> usize {
        if let Some(i) = self
            .waiting
            .iter()
            .enumerate()
            .position(|(i, w)| Some(i) != exclude && w.is_none())
        {
            return i;
        }
        assert!(
            self.waiting.len() < MAX_LANES,
            "graph wider than {MAX_LANES} lanes"
        );
        self.waiting.push(None);
        self.colors.push(0);
        self.opened.push(0);
        self.waiting.len() - 1
    }

    fn set(&mut self, lane: usize, awaited: Option<K>, color: u32) {
        self.waiting[lane] = awaited;
        self.colors[lane] = color;
    }
}
