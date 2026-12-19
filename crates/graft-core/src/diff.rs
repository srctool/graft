// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Diffs: the changed-file list (`--raw --numstat -z`), the unified patch split into hunks and numbered lines,
//! ids for hunks and lines that survive re-running the diff, and word-level changes inside a hunk.
//!
//! The file list and the patch are separate commands, and each `diff --git` section of the patch belongs to
//! the file at the same position in the list (git writes both in one order), so paths are never read back
//! from patch headers, which git may quote. Line text stays raw bytes, `\r` included, so a patch rebuilt for
//! staging (S1-3) reproduces the file's own line endings.
//!
//! **Ids.** A hunk's id hashes its file and its added and removed lines, not its numbers or its context: the
//! line numbers shift when an earlier hunk changes, and the context depends on `--unified`. A line's id hashes
//! its hunk id, its position among the hunk's changed lines, its kind and its text. Two identical hunks in one
//! file are told apart by their order. So a selection made on one read still names the same hunk and lines on
//! the next, as long as the change itself is unchanged.

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;

use crate::git::{CancelToken, GitCommand, GitError, GitRunner, ParseError};
use crate::text::{decode, GitPath};

// ------------------------------------------------------------------ targets

/// What a diff compares.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffTarget {
    /// A commit against its first parent; a root commit against nothing.
    Commit(String),
    /// The trees as they are: `git diff A B`.
    Between { from: String, to: String },
    /// What is staged: HEAD against the index. Before the first commit, against nothing.
    Staged,
    /// What is not staged yet: the index against the files. Untracked files are not in it.
    Unstaged,
}

/// How a diff is computed. The defaults match the Settings Reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiffOptions {
    pub context_lines: u32,
    pub detect_renames: bool,
    pub ignore_whitespace: bool,
}

impl Default for DiffOptions {
    fn default() -> Self {
        Self {
            context_lines: 3,
            detect_renames: true,
            ignore_whitespace: false,
        }
    }
}

impl DiffOptions {
    fn flags(&self) -> Vec<String> {
        let mut flags = vec![(if self.detect_renames {
            "-M"
        } else {
            "--no-renames"
        })
        .to_owned()];
        if self.ignore_whitespace {
            flags.push("-w".to_owned());
        }
        flags
    }
}

/// `diff-tree` for commits and trees, `diff` for the index and working tree. Never `diff` on revisions:
/// outside a repository `git diff A B` silently turns into `--no-index` and compares two file system paths.
fn diff_args(
    target: &DiffTarget,
    options: Vec<String>,
    paths: &[GitPath],
) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = Vec::new();
    let mut revisions: Vec<String> = Vec::new();
    match target {
        DiffTarget::Staged | DiffTarget::Unstaged => {
            args.push("diff".into());
            if *target == DiffTarget::Staged {
                args.push("--cached".into());
            }
        }
        DiffTarget::Commit(id) => {
            args.extend(["diff-tree", "-r", "--no-commit-id"].map(Into::into));
            revisions.extend(["--root", "--diff-merges=first-parent"].map(String::from));
            revisions.push(id.clone());
        }
        DiffTarget::Between { from, to } => {
            args.extend(["diff-tree", "-r", "--no-commit-id"].map(Into::into));
            revisions.push(from.clone());
            revisions.push(to.clone());
        }
    }
    args.extend(options.into_iter().map(Into::into));
    args.extend(revisions.into_iter().map(Into::into));
    args.push("--".into());
    args.extend(paths.iter().map(path_arg));
    args
}

fn path_arg(path: &GitPath) -> std::ffi::OsString {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec(path.as_bytes().to_vec())
    }
    #[cfg(not(unix))]
    {
        path.display().into_owned().into()
    }
}

/// The changed files of `target`: `--raw --numstat -z`, a read.
pub fn changed_files_command(
    target: &DiffTarget,
    options: DiffOptions,
    paths: &[GitPath],
) -> GitCommand {
    let mut flags: Vec<String> = ["-z", "--no-abbrev", "--raw", "--numstat"]
        .map(String::from)
        .to_vec();
    flags.extend(options.flags());
    GitCommand::read(diff_args(target, flags, paths))
}

/// The unified patch of `target`, a read. Prefixes, colors and external tools are fixed, so user config
/// cannot change its shape.
pub fn patch_command(target: &DiffTarget, options: DiffOptions, paths: &[GitPath]) -> GitCommand {
    let mut flags: Vec<String> = [
        "-p",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--src-prefix=a/",
        "--dst-prefix=b/",
        "--submodule=short",
    ]
    .map(String::from)
    .to_vec();
    flags.push(format!("--unified={}", options.context_lines));
    flags.extend(options.flags());
    GitCommand::read(diff_args(target, flags, paths))
}

// ------------------------------------------------------------------- model

/// How a file changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileStatus {
    Added,
    Copied,
    Deleted,
    Modified,
    Renamed,
    TypeChanged,
    Unmerged,
    Unknown,
}

/// One changed file, from `--raw --numstat -z`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangedFile {
    pub status: FileStatus,
    /// The path after the change (the old path for a deletion).
    pub path: GitPath,
    /// The path before a rename or copy.
    pub old_path: Option<GitPath>,
    /// How similar a renamed or copied file is, in percent.
    pub similarity: Option<u8>,
    /// Git's modes before and after: `0o100644`, `0o100755`, `0o120000` (link), `0o160000` (submodule), 0 (none).
    pub old_mode: u32,
    pub new_mode: u32,
    /// Lines added and removed; `None` for a binary file.
    pub additions: Option<u32>,
    pub deletions: Option<u32>,
    /// The file's object before and after (`None` when it did not exist). Reading content by id works for any
    /// path, including names that are not valid UTF-8.
    pub old_object: Option<String>,
    pub new_object: Option<String>,
}

impl ChangedFile {
    pub fn is_binary(&self) -> bool {
        self.additions.is_none()
    }

    pub fn is_submodule(&self) -> bool {
        self.old_mode == 0o160000 || self.new_mode == 0o160000
    }

    /// The mode changed on a file that exists on both sides.
    pub fn mode_changed(&self) -> bool {
        self.old_mode != self.new_mode && self.old_mode != 0 && self.new_mode != 0
    }
}

/// A stable id for a hunk or a line (see the module documentation).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DiffId(pub u64);

impl DiffId {
    /// 16 lowercase hex digits, the form the protocol carries.
    pub fn to_hex(self) -> String {
        format!("{:016x}", self.0)
    }

    pub fn from_hex(hex: &str) -> Option<Self> {
        (hex.len() == 16)
            .then(|| u64::from_str_radix(hex, 16).ok().map(DiffId))
            .flatten()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Added,
    Removed,
}

/// One line of a hunk, with its number on each side it exists on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    pub old_number: Option<u32>,
    pub new_number: Option<u32>,
    /// The line without its `\n` and without the `+`, `-` or space marker; a `\r` stays.
    pub text: Vec<u8>,
    /// Git's `\ No newline at end of file` follows this line.
    pub no_newline_at_end: bool,
    /// `None` for context lines: only changes can be selected.
    pub id: Option<DiffId>,
}

impl DiffLine {
    /// The text to show.
    pub fn display(&self) -> std::borrow::Cow<'_, str> {
        decode(&self.text)
    }
}

/// One `@@ -a,b +c,d @@` block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub id: DiffId,
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
    /// The function or heading git found above it, if any.
    pub section: String,
    pub lines: Vec<DiffLine>,
}

/// One file's changes: its hunks; none for a binary file, a pure rename or a mode change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDiff {
    pub file: ChangedFile,
    pub hunks: Vec<Hunk>,
}

/// A diff, file by file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diff {
    pub files: Vec<FileDiff>,
}

// ------------------------------------------------------- changed files

fn err(what: impl Into<String>) -> ParseError {
    ParseError(what.into())
}

fn file_status(letter: u8) -> FileStatus {
    match letter {
        b'A' => FileStatus::Added,
        b'C' => FileStatus::Copied,
        b'D' => FileStatus::Deleted,
        b'M' => FileStatus::Modified,
        b'R' => FileStatus::Renamed,
        b'T' => FileStatus::TypeChanged,
        b'U' => FileStatus::Unmerged,
        _ => FileStatus::Unknown,
    }
}

fn object_of(hex: &str) -> Result<Option<String>, ParseError> {
    if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(err("bad object id"));
    }
    Ok((!hex.bytes().all(|b| b == b'0')).then(|| hex.to_owned()))
}

fn mode_of(text: &str) -> Result<u32, ParseError> {
    u32::from_str_radix(text, 8).map_err(|_| err("file mode is not octal"))
}

struct Raw {
    old_mode: u32,
    new_mode: u32,
    old_object: Option<String>,
    new_object: Option<String>,
    status: FileStatus,
    score: Option<u8>,
    path: GitPath,
    old_path: Option<GitPath>,
}

/// Reads `--raw --numstat -z`: raw records first (`:oldmode newmode oldsha newsha STATUS`, then one path, or
/// two for a rename or copy), then the numstat records, matched to the raw ones by path.
pub fn parse_changed_files(bytes: &[u8]) -> Result<Vec<ChangedFile>, ParseError> {
    let parts: Vec<&[u8]> = {
        let mut parts: Vec<&[u8]> = bytes.split(|b| *b == 0).collect();
        if parts.last().is_some_and(|p| p.is_empty()) {
            parts.pop();
        }
        parts
    };
    let mut raws = Vec::new();
    let mut i = 0;
    while i < parts.len() && parts[i].first() == Some(&b':') {
        let record =
            std::str::from_utf8(&parts[i][1..]).map_err(|_| err("raw record is not text"))?;
        let meta: Vec<&str> = record.split(' ').collect();
        if meta.len() != 5 {
            return Err(err("a raw record without five fields"));
        }
        let letter = *meta[4]
            .as_bytes()
            .first()
            .ok_or_else(|| err("raw record without a status"))?;
        let two_paths = letter == b'R' || letter == b'C';
        let score = meta[4][1..].parse::<u8>().ok();
        let first = parts
            .get(i + 1)
            .ok_or_else(|| err("raw record without a path"))?;
        let (path, old_path, used) = if two_paths {
            let second = parts
                .get(i + 2)
                .ok_or_else(|| err("rename without a new path"))?;
            (
                GitPath::from_bytes(*second),
                Some(GitPath::from_bytes(*first)),
                3,
            )
        } else {
            (GitPath::from_bytes(*first), None, 2)
        };
        raws.push(Raw {
            old_mode: mode_of(meta[0])?,
            new_mode: mode_of(meta[1])?,
            old_object: object_of(meta[2])?,
            new_object: object_of(meta[3])?,
            status: file_status(letter),
            score,
            path,
            old_path,
        });
        i += used;
    }
    // Numstat records follow in the same order, but a raw record can have none: Git 2.38 with `-w` lists a file
    // whose only changes are whitespace in `--raw` and leaves it out of `--numstat` and the patch (newer Git
    // leaves it out of all three). So records are matched by path, and a file with no numstat record has no
    // changes under these options and is dropped, which makes every Git version agree with the patch.
    type Counts<'a> = (&'a [u8], &'a [u8]);
    let mut stats: HashMap<&[u8], std::collections::VecDeque<Counts<'_>>> = HashMap::new();
    while i < parts.len() {
        let fields: Vec<&[u8]> = parts[i].splitn(3, |b| *b == b'\t').collect();
        if fields.len() < 3 {
            return Err(err("a numstat record without three fields"));
        }
        // A rename's numstat is "added\tdeleted\t" followed by two path records: the old path, then the new.
        let path = if fields[2].is_empty() {
            let new_path = parts
                .get(i + 2)
                .ok_or_else(|| err("a rename numstat without its paths"))?;
            i += 3;
            *new_path
        } else {
            i += 1;
            fields[2]
        };
        stats
            .entry(path)
            .or_default()
            .push_back((fields[0], fields[1]));
    }
    let count = |f: &[u8]| {
        std::str::from_utf8(f)
            .ok()
            .and_then(|t| t.parse::<u32>().ok())
    };
    let mut files = Vec::with_capacity(raws.len());
    for raw in raws {
        let Some((added, deleted)) = stats
            .get_mut(raw.path.as_bytes())
            .and_then(|q| q.pop_front())
        else {
            continue;
        };
        files.push(ChangedFile {
            status: raw.status,
            path: raw.path,
            similarity: raw.score.filter(|_| raw.old_path.is_some()),
            old_path: raw.old_path,
            old_mode: raw.old_mode,
            new_mode: raw.new_mode,
            additions: count(added),
            deletions: count(deleted),
            old_object: raw.old_object,
            new_object: raw.new_object,
        });
    }
    Ok(files)
}

// ---------------------------------------------------------------- patch

/// Lines without their `\n`; an empty line is an empty slice. A last line without `\n` still counts.
fn split_lines(bytes: &[u8]) -> Vec<&[u8]> {
    let mut lines: Vec<&[u8]> = bytes.split(|b| *b == b'\n').collect();
    if lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines
}

struct HunkHeader {
    old_start: u32,
    old_count: u32,
    new_start: u32,
    new_count: u32,
    section: String,
}

/// `@@ -a[,b] +c[,d] @@ section`; a missing count is 1.
fn hunk_header(line: &[u8]) -> Option<HunkHeader> {
    let rest = line.strip_prefix(b"@@ -")?;
    let text = std::str::from_utf8(rest)
        .ok()
        .map(str::to_owned)
        .or_else(|| Some(decode(rest).into_owned()))?;
    let (ranges, section) = text.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let pair = |r: &str| -> Option<(u32, u32)> {
        match r.split_once(',') {
            Some((a, b)) => Some((a.parse().ok()?, b.parse().ok()?)),
            None => Some((r.parse().ok()?, 1)),
        }
    };
    let ((old_start, old_count), (new_start, new_count)) = (pair(old)?, pair(new)?);
    Some(HunkHeader {
        old_start,
        old_count,
        new_start,
        new_count,
        section: section.strip_prefix(' ').unwrap_or(section).to_owned(),
    })
}

/// Splits a unified patch into hunks and numbered lines. Each `diff --git` section belongs to the file at the
/// same position in `files`. Hunk lines are counted against the `@@` header, so a line that happens to look
/// like a header is never mistaken for one.
pub fn parse_patch(patch: &[u8], files: &[ChangedFile]) -> Result<Vec<FileDiff>, ParseError> {
    struct Section {
        hunks: Vec<Hunk>,
    }
    let lines = split_lines(patch);
    let mut sections: Vec<Section> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if line.starts_with(b"diff --git ") {
            sections.push(Section { hunks: Vec::new() });
            i += 1;
            continue;
        }
        let header = if line.starts_with(b"@@ ") {
            hunk_header(line)
        } else {
            None
        };
        let (Some(header), false) = (header, sections.is_empty()) else {
            i += 1; // index, mode, rename, "Binary files … differ", ---/+++ lines
            continue;
        };
        let mut hunk_lines: Vec<DiffLine> = Vec::new();
        let (mut old_left, mut new_left) = (header.old_count, header.new_count);
        let (mut old_number, mut new_number) = (header.old_start, header.new_start);
        i += 1;
        while i < lines.len() && (old_left > 0 || new_left > 0 || lines[i].starts_with(b"\\")) {
            let line = lines[i];
            let (marker, text) = match line.split_first() {
                Some((m, rest)) => (*m, rest),
                None => (b' ', line), // an empty line is a context line whose space was stripped
            };
            match marker {
                b' ' => {
                    hunk_lines.push(DiffLine {
                        kind: LineKind::Context,
                        old_number: Some(old_number),
                        new_number: Some(new_number),
                        text: text.to_vec(),
                        no_newline_at_end: false,
                        id: None,
                    });
                    old_number += 1;
                    new_number += 1;
                    old_left = old_left.saturating_sub(1);
                    new_left = new_left.saturating_sub(1);
                }
                b'-' => {
                    hunk_lines.push(DiffLine {
                        kind: LineKind::Removed,
                        old_number: Some(old_number),
                        new_number: None,
                        text: text.to_vec(),
                        no_newline_at_end: false,
                        id: None,
                    });
                    old_number += 1;
                    old_left = old_left.saturating_sub(1);
                }
                b'+' => {
                    hunk_lines.push(DiffLine {
                        kind: LineKind::Added,
                        old_number: None,
                        new_number: Some(new_number),
                        text: text.to_vec(),
                        no_newline_at_end: false,
                        id: None,
                    });
                    new_number += 1;
                    new_left = new_left.saturating_sub(1);
                }
                b'\\' => {
                    if let Some(last) = hunk_lines.last_mut() {
                        last.no_newline_at_end = true;
                    }
                }
                _ => return Err(err("an unexpected line in a hunk")),
            }
            i += 1;
        }
        if old_left > 0 || new_left > 0 {
            return Err(err("a hunk ends early"));
        }
        sections
            .last_mut()
            .expect("checked above")
            .hunks
            .push(Hunk {
                id: DiffId(0),
                old_start: header.old_start,
                old_count: header.old_count,
                new_start: header.new_start,
                new_count: header.new_count,
                section: header.section,
                lines: hunk_lines,
            });
    }
    if sections.len() != files.len() {
        return Err(err(format!(
            "the patch has {} files, the file list {}",
            sections.len(),
            files.len()
        )));
    }
    Ok(files
        .iter()
        .zip(sections)
        .map(|(file, mut section)| {
            assign_ids(file, &mut section.hunks);
            FileDiff {
                file: file.clone(),
                hunks: section.hunks,
            }
        })
        .collect())
}

// -------------------------------------------------------------------- ids

/// FNV-1a, 64 bits: small, deterministic on every platform and release, and good enough to tell the hunks of
/// one file apart. Not a security hash.
struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Fnv(0xcbf2_9ce4_8422_2325)
    }

    fn bytes(&mut self, bytes: &[u8]) -> &mut Self {
        for b in bytes {
            self.0 ^= u64::from(*b);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
        // A separator, so ("ab","c") and ("a","bc") differ.
        self.0 ^= 0xff;
        self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        self
    }

    fn number(&mut self, n: u64) -> &mut Self {
        self.bytes(&n.to_le_bytes())
    }
}

fn kind_byte(kind: LineKind) -> u8 {
    match kind {
        LineKind::Context => b' ',
        LineKind::Added => b'+',
        LineKind::Removed => b'-',
    }
}

fn assign_ids(file: &ChangedFile, hunks: &mut [Hunk]) {
    let mut seen: HashMap<u64, u64> = HashMap::new();
    for hunk in hunks {
        let mut h = Fnv::new();
        h.bytes(file.path.as_bytes());
        h.bytes(file.old_path.as_ref().map_or(&[][..], GitPath::as_bytes));
        for line in hunk.lines.iter().filter(|l| l.kind != LineKind::Context) {
            h.bytes(&[kind_byte(line.kind)]).bytes(&line.text);
        }
        // Identical hunks in one file are told apart by their order.
        let occurrence = seen.entry(h.0).or_insert(0);
        h.number(*occurrence);
        *occurrence += 1;
        hunk.id = DiffId(h.0);
        for (ordinal, line) in hunk
            .lines
            .iter_mut()
            .filter(|l| l.kind != LineKind::Context)
            .enumerate()
        {
            let mut l = Fnv::new();
            l.number(hunk.id.0)
                .number(ordinal as u64)
                .bytes(&[kind_byte(line.kind)])
                .bytes(&line.text);
            line.id = Some(DiffId(l.0));
        }
    }
}

// ---------------------------------------------------------------- reading

#[derive(Debug, thiserror::Error)]
pub enum DiffError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Parse(#[from] ParseError),
}

/// Runs the file list and the patch for `target` and joins them. The two commands read the repository one
/// after the other, so a file edited in between can make them disagree: that is a parse error, and the caller
/// reads again.
pub fn read_diff(
    runner: &GitRunner,
    cwd: &Path,
    target: &DiffTarget,
    options: DiffOptions,
    paths: &[GitPath],
    cancel: &CancelToken,
) -> Result<Diff, DiffError> {
    let listed = runner.run(&changed_files_command(target, options, paths), cwd, cancel)?;
    let files = parse_changed_files(&listed.stdout)?;
    let patch = runner.run(&patch_command(target, options, paths), cwd, cancel)?;
    Ok(Diff {
        files: parse_patch(&patch.stdout, &files)?,
    })
}

// -------------------------------------------------------------- word diff

/// Pieces of text a word diff compares: a run of letters and digits, a run of spaces, or one other character.
fn tokens(text: &str) -> Vec<Range<usize>> {
    #[derive(PartialEq, Clone, Copy)]
    enum Class {
        Word,
        Space,
        Other,
    }
    let class = |c: char| {
        if c.is_alphanumeric() || c == '_' {
            Class::Word
        } else if c.is_whitespace() {
            Class::Space
        } else {
            Class::Other
        }
    };
    let mut out = Vec::new();
    let mut start = 0;
    let mut current: Option<Class> = None;
    for (i, c) in text.char_indices() {
        let k = class(c);
        if current != Some(k) || k == Class::Other {
            if current.is_some() {
                out.push(start..i);
            }
            start = i;
            current = Some(k);
        }
    }
    if current.is_some() {
        out.push(start..text.len());
    }
    out
}

/// The byte ranges that differ between `old` and `new`: first the ranges of `old` that are not in `new`, then
/// the ranges of `new` that are not in `old`. Adjacent changed tokens are one range. A pair of lines too long
/// to compare token by token (a minified file) is reported as changed throughout.
pub fn word_diff(old: &str, new: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    const MAX_CELLS: usize = 2_000_000;
    let a = tokens(old);
    let b = tokens(new);
    if a.len().saturating_mul(b.len()) > MAX_CELLS {
        return (whole(old), whole(new));
    }
    let same = |i: usize, j: usize| old[a[i].clone()] == new[b[j].clone()];
    // Longest common subsequence of tokens, on a table of suffix lengths.
    let width = b.len() + 1;
    let mut table = vec![0u32; (a.len() + 1) * width];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            table[i * width + j] = if same(i, j) {
                table[(i + 1) * width + j + 1] + 1
            } else {
                table[(i + 1) * width + j].max(table[i * width + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    let (mut removed, mut added) = (Vec::new(), Vec::new());
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && same(i, j) {
            i += 1;
            j += 1;
        } else if j >= b.len()
            || (i < a.len() && table[(i + 1) * width + j] >= table[i * width + j + 1])
        {
            push_range(&mut removed, a[i].clone());
            i += 1;
        } else {
            push_range(&mut added, b[j].clone());
            j += 1;
        }
    }
    (removed, added)
}

fn whole(text: &str) -> Vec<Range<usize>> {
    if text.is_empty() {
        Vec::new()
    } else {
        std::iter::once(0..text.len()).collect()
    }
}

fn push_range(ranges: &mut Vec<Range<usize>>, next: Range<usize>) {
    match ranges.last_mut() {
        Some(last) if last.end == next.start => last.end = next.end,
        _ => ranges.push(next),
    }
}

/// Changed ranges within one line of a hunk, as byte offsets into the line's `text`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WordChanges {
    /// Index of the line in `Hunk::lines`.
    pub line: usize,
    pub ranges: Vec<Range<usize>>,
}

/// Word-level changes for a hunk: in each run of removed lines followed directly by added lines, the first
/// removed line is paired with the first added one, the second with the second, and so on, and each pair is
/// compared with [`word_diff`]. Lines left unpaired, and lines that are not valid UTF-8, get no ranges (the
/// whole line is the change).
pub fn word_changes(hunk: &Hunk) -> Vec<WordChanges> {
    let lines = &hunk.lines;
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].kind != LineKind::Removed {
            i += 1;
            continue;
        }
        let removed_start = i;
        while i < lines.len() && lines[i].kind == LineKind::Removed {
            i += 1;
        }
        let added_start = i;
        while i < lines.len() && lines[i].kind == LineKind::Added {
            i += 1;
        }
        let pairs = (added_start - removed_start).min(i - added_start);
        for n in 0..pairs {
            let (r, a) = (removed_start + n, added_start + n);
            let (Ok(old), Ok(new)) = (
                std::str::from_utf8(&lines[r].text),
                std::str::from_utf8(&lines[a].text),
            ) else {
                continue;
            };
            let (removed, added) = word_diff(old, new);
            out.push(WordChanges {
                line: r,
                ranges: removed,
            });
            out.push(WordChanges {
                line: a,
                ranges: added,
            });
        }
    }
    out
}
