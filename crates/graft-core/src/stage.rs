// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Staging and unstaging whole hunks or single lines: a selection of hunk and line ids ([`crate::diff`]) is
//! turned back into a patch that holds only the selected changes, and `git apply --cached` puts it in the
//! index.
//!
//! **Staging** takes a file's *unstaged* diff (index against files) and applies the patch to the index. A
//! change that is not selected must leave the index as it is: an unselected added line is left out, and an
//! unselected removed line becomes a context line (it stays in the index).
//!
//! **Unstaging** takes the file's *staged* diff (HEAD against index) and applies the patch in reverse
//! (`-R`), so what is selected leaves the index. Here the roles swap: an unselected removed line is left out
//! (it stays absent from the index) and an unselected added line becomes context (it stays in the index).
//!
//! Line text is raw bytes, `\r` and all, and `\ No newline at end of file` is written back after the line it
//! belonged to, so a file's own line endings survive. Only a modified file can be split: an added, deleted,
//! renamed, binary or submodule entry is staged as a whole by path, and a partial selection of one is
//! refused.

use std::collections::HashSet;
use std::path::Path;

use crate::diff::{DiffId, DiffLine, FileDiff, FileStatus, Hunk, LineKind};
use crate::git::{CancelToken, GitCommand, GitError, GitRunner};
use crate::text::GitPath;

/// Which way a selection moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// From the files into the index. The diff is the unstaged one.
    Stage,
    /// From the index back out. The diff is the staged one.
    Unstage,
}

/// The hunks and lines to move. A hunk id selects all its changes; a line id selects one change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub hunks: HashSet<DiffId>,
    pub lines: HashSet<DiffId>,
}

impl Selection {
    pub fn hunks(ids: impl IntoIterator<Item = DiffId>) -> Self {
        Self {
            hunks: ids.into_iter().collect(),
            lines: HashSet::new(),
        }
    }

    pub fn lines(ids: impl IntoIterator<Item = DiffId>) -> Self {
        Self {
            hunks: HashSet::new(),
            lines: ids.into_iter().collect(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StageError {
    #[error(transparent)]
    Git(#[from] GitError),
    /// An id is not in this diff: the file changed since the selection was made. Read the diff again.
    #[error("the selection names a change that is no longer in the diff")]
    UnknownId(DiffId),
    /// The file cannot be split into hunks and lines.
    #[error("only a modified text file can be staged in parts")]
    Unsupported,
    /// The selection would leave a line without its newline in the middle of the file.
    #[error("that selection would leave a line without its newline before more lines")]
    MissingNewline,
}

/// What a line becomes in the patch.
enum Fate {
    Keep,
    Context,
    Drop,
}

fn fate(line: &DiffLine, selected: bool, direction: Direction) -> Fate {
    match (line.kind, selected, direction) {
        (LineKind::Context, _, _) => Fate::Keep,
        (_, true, _) => Fate::Keep,
        (LineKind::Added, false, Direction::Stage) => Fate::Drop,
        (LineKind::Removed, false, Direction::Stage) => Fate::Context,
        (LineKind::Added, false, Direction::Unstage) => Fate::Context,
        (LineKind::Removed, false, Direction::Unstage) => Fate::Drop,
    }
}

/// A path as it is written after `a/` or `b/` in a patch header: quoted with C escapes when it holds a
/// control character, a quote, a backslash or a byte outside ASCII (git quotes them the same way).
fn header_path(prefix: &str, path: &GitPath) -> Vec<u8> {
    let bytes = path.as_bytes();
    let plain = bytes
        .iter()
        .all(|b| (0x20..0x7f).contains(b) && *b != b'"' && *b != b'\\');
    let mut out = Vec::new();
    if plain {
        out.extend_from_slice(prefix.as_bytes());
        out.extend_from_slice(bytes);
        return out;
    }
    out.push(b'"');
    out.extend_from_slice(prefix.as_bytes());
    for &b in bytes {
        match b {
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\t' => out.extend_from_slice(b"\\t"),
            0x20..=0x7e => out.push(b),
            _ => out.extend_from_slice(format!("\\{b:03o}").as_bytes()),
        }
    }
    out.push(b'"');
    out
}

/// The start written in a hunk header: the first line of the range, or the line before it when the range is
/// empty.
fn header_start(first: i64, count: u32) -> i64 {
    if count == 0 {
        first - 1
    } else {
        first
    }
}

/// One hunk rebuilt for a selection: its header numbers and its lines. `None` when it has nothing selected.
struct Rebuilt {
    /// First line on each side as a plain line number (not the "line before" form of an empty range).
    old_first: i64,
    new_first: i64,
    old_count: u32,
    new_count: u32,
    body: Vec<u8>,
    has_context: bool,
}

fn rebuild(
    hunk: &Hunk,
    selection: &Selection,
    direction: Direction,
) -> Result<Option<Rebuilt>, StageError> {
    let hunk_selected = selection.hunks.contains(&hunk.id);
    let mut body = Vec::new();
    let (mut old_count, mut new_count) = (0u32, 0u32);
    let mut any = false;
    let mut has_context = false;
    // A line turned into context that lacks its newline: nothing may follow it in the patch.
    let mut open_end = false;
    for line in &hunk.lines {
        let selected = hunk_selected || line.id.is_some_and(|id| selection.lines.contains(&id));
        let (marker, counts_old, counts_new) = match fate(line, selected, direction) {
            Fate::Drop => continue,
            Fate::Keep => match line.kind {
                LineKind::Context => (b' ', true, true),
                LineKind::Added => (b'+', false, true),
                LineKind::Removed => (b'-', true, false),
            },
            Fate::Context => (b' ', true, true),
        };
        if open_end {
            return Err(StageError::MissingNewline);
        }
        if line.kind != LineKind::Context && marker != b' ' {
            any = true;
        }
        if marker == b' ' {
            has_context = true;
        }
        body.push(marker);
        body.extend_from_slice(&line.text);
        body.push(b'\n');
        if line.no_newline_at_end {
            body.extend_from_slice(b"\\ No newline at end of file\n");
            // A context line without its newline ends both sides of the patch, so nothing may follow it.
            open_end = marker == b' ';
        }
        old_count += u32::from(counts_old);
        new_count += u32::from(counts_new);
    }
    if !any {
        return Ok(None);
    }
    let first = |start: u32, count: u32| i64::from(if count == 0 { start + 1 } else { start });
    Ok(Some(Rebuilt {
        old_first: first(hunk.old_start, hunk.old_count),
        new_first: first(hunk.new_start, hunk.new_count),
        old_count,
        new_count,
        body,
        has_context,
    }))
}

/// A patch for the selected changes of `file`, or `None` when nothing in it is selected. The second value says
/// whether `git apply` needs `--unidiff-zero` (a hunk with no context line at all).
pub fn build_patch(
    file: &FileDiff,
    selection: &Selection,
    direction: Direction,
) -> Result<Option<(Vec<u8>, bool)>, StageError> {
    let known: HashSet<DiffId> = file
        .hunks
        .iter()
        .flat_map(|h| std::iter::once(h.id).chain(h.lines.iter().filter_map(|l| l.id)))
        .collect();
    if let Some(id) = selection
        .hunks
        .iter()
        .chain(&selection.lines)
        .find(|id| !known.contains(id))
    {
        return Err(StageError::UnknownId(*id));
    }
    if selection.hunks.is_empty() && selection.lines.is_empty() {
        return Ok(None);
    }
    let f = &file.file;
    if f.status != FileStatus::Modified || f.is_binary() || f.is_submodule() || f.mode_changed() {
        return Err(StageError::Unsupported);
    }

    let mut rebuilt = Vec::new();
    for hunk in &file.hunks {
        if let Some(r) = rebuild(hunk, selection, direction)? {
            rebuilt.push(r);
        }
    }
    if rebuilt.is_empty() {
        return Ok(None);
    }

    let mut patch = Vec::new();
    patch.extend_from_slice(b"diff --git ");
    patch.extend(header_path("a/", &f.path));
    patch.push(b' ');
    patch.extend(header_path("b/", &f.path));
    patch.extend_from_slice(b"\n--- ");
    patch.extend(header_path("a/", &f.path));
    patch.extend_from_slice(b"\n+++ ");
    patch.extend(header_path("b/", &f.path));
    patch.push(b'\n');

    // The side git applies the patch to keeps its numbers; the other side moves by what the earlier hunks of
    // this patch added or removed.
    let mut shift: i64 = 0;
    let unidiff_zero = rebuilt.iter().any(|r| !r.has_context);
    for r in &rebuilt {
        let (old_first, new_first) = match direction {
            Direction::Stage => (r.old_first, r.old_first + shift),
            Direction::Unstage => (r.new_first - shift, r.new_first),
        };
        patch.extend_from_slice(
            format!(
                "@@ -{},{} +{},{} @@\n",
                header_start(old_first, r.old_count),
                r.old_count,
                header_start(new_first, r.new_count),
                r.new_count
            )
            .as_bytes(),
        );
        patch.extend_from_slice(&r.body);
        shift += i64::from(r.new_count) - i64::from(r.old_count);
    }
    Ok(Some((patch, unidiff_zero)))
}

/// Takes the selected changes of `file` out of the files themselves. `file` is a diff whose new side the working
/// tree still holds; git refuses, and nothing changes, when it no longer does. A mutating call.
pub fn revert_selection(
    runner: &GitRunner,
    cwd: &Path,
    file: &FileDiff,
    selection: &Selection,
    cancel: &CancelToken,
) -> Result<bool, StageError> {
    let Some((patch, unidiff_zero)) = build_patch(file, selection, Direction::Unstage)? else {
        return Ok(false);
    };
    let mut args = vec!["apply", "-R", "--whitespace=nowarn"];
    if unidiff_zero {
        args.push("--unidiff-zero");
    }
    args.push("-");
    runner.run(&GitCommand::write(args).with_input(patch), cwd, cancel)?;
    Ok(true)
}

/// Moves the selected changes of `file` into or out of the index. `file` must come from the unstaged diff for
/// [`Direction::Stage`] and from the staged diff for [`Direction::Unstage`], read just before. Returns whether
/// anything was applied. A mutating call: the caller holds the repository's write queue (ADR-3).
pub fn apply_selection(
    runner: &GitRunner,
    cwd: &Path,
    file: &FileDiff,
    selection: &Selection,
    direction: Direction,
    cancel: &CancelToken,
) -> Result<bool, StageError> {
    let Some((patch, unidiff_zero)) = build_patch(file, selection, direction)? else {
        return Ok(false);
    };
    let mut args = vec!["apply", "--cached", "--whitespace=nowarn"];
    if unidiff_zero {
        args.push("--unidiff-zero");
    }
    if direction == Direction::Unstage {
        args.push("-R");
    }
    args.push("-");
    runner.run(&GitCommand::write(args).with_input(patch), cwd, cancel)?;
    Ok(true)
}
