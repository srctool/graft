// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! `git status --porcelain=v2 -z --branch`: the working tree's changes and the branch header, and the same for
//! every submodule the parent lists as changed (Working Copy and Commit, Submodules).
//!
//! Records are NUL-separated and paths raw (no quoting), so a path with spaces, quotes or a non-UTF-8 name is
//! read whole. A rename's origin is the record after it. Untracked files are listed one by one, never as their
//! folder, and ignored ones only when asked for.

use std::path::Path;

use crate::git::{CancelToken, GitCommand, GitError, GitOutput, GitRunner, ParseError};
use crate::text::GitPath;

/// How one side of a change differs: the index against HEAD, or the working tree against the index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Modified,
    TypeChanged,
    Added,
    Deleted,
    Renamed,
    Copied,
}

/// How a path in conflict changed on each side of a merge (git's two-letter unmerged codes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictKind {
    BothModified,
    BothAdded,
    BothDeleted,
    AddedByUs,
    AddedByThem,
    DeletedByUs,
    DeletedByThem,
}

impl ConflictKind {
    fn from_code(code: &[u8]) -> Option<Self> {
        Some(match code {
            b"UU" => Self::BothModified,
            b"AA" => Self::BothAdded,
            b"DD" => Self::BothDeleted,
            b"AU" => Self::AddedByUs,
            b"UA" => Self::AddedByThem,
            b"DU" => Self::DeletedByUs,
            b"UD" => Self::DeletedByThem,
            _ => return None,
        })
    }
}

/// What changed inside a submodule: its checked-out commit, its tracked files, or its untracked files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubmoduleChange {
    pub commit_changed: bool,
    pub tracked_modified: bool,
    pub untracked: bool,
}

/// The file modes git reports for a path, as numbers (`0o100644`, `0o100755`, `0o120000`, `0o160000`; 0 when absent).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileModes {
    pub head: u32,
    pub index: u32,
    pub worktree: u32,
}

impl FileModes {
    /// The executable bit or type changed in the index against HEAD (not an add or a delete).
    pub fn staged_change(&self) -> bool {
        self.head != self.index && self.head != 0 && self.index != 0
    }

    /// The executable bit or type changed in the working tree against the index.
    pub fn unstaged_change(&self) -> bool {
        self.index != self.worktree && self.index != 0 && self.worktree != 0
    }
}

/// One path in `git status`. `index` is how the index differs from HEAD (`None`: not staged) and `worktree`
/// how the working tree differs from the index (`None`: no unstaged change). Untracked, ignored and conflicted
/// paths have neither: they have `untracked`, `ignored` or `conflict`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeEntry {
    pub path: GitPath,
    /// The path a rename or copy came from.
    pub original_path: Option<GitPath>,
    pub index: Option<ChangeKind>,
    pub worktree: Option<ChangeKind>,
    pub untracked: bool,
    pub ignored: bool,
    pub conflict: Option<ConflictKind>,
    /// Set for a submodule path: what changed inside it.
    pub submodule: Option<SubmoduleChange>,
    /// `None` for untracked, ignored and conflicted paths.
    pub modes: Option<FileModes>,
}

impl ChangeEntry {
    fn bare(path: GitPath) -> Self {
        Self {
            path,
            original_path: None,
            index: None,
            worktree: None,
            untracked: false,
            ignored: false,
            conflict: None,
            submodule: None,
            modes: None,
        }
    }
}

/// What HEAD is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Head {
    /// On a branch; `commit` is `None` while the branch is unborn (no commit yet).
    Branch {
        name: String,
        commit: Option<String>,
    },
    Detached {
        commit: String,
    },
}

/// The branch's upstream and how far apart they are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upstream {
    pub name: String,
    pub ahead: u32,
    pub behind: u32,
    /// The upstream branch was configured but no longer exists.
    pub gone: bool,
}

/// One working copy's status: the header and every changed path, in git's order.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Status {
    /// `None` when the output had no branch header (status read without `--branch`).
    pub head: Option<Head>,
    pub upstream: Option<Upstream>,
    /// Entries in `refs/stash`, when asked for with `--show-stash`.
    pub stash: Option<u32>,
    pub entries: Vec<ChangeEntry>,
}

impl Status {
    /// Paths with a staged change; one that is also changed in the working tree is in `unstaged` as well.
    pub fn staged(&self) -> impl Iterator<Item = &ChangeEntry> {
        self.entries.iter().filter(|e| e.index.is_some())
    }

    pub fn unstaged(&self) -> impl Iterator<Item = &ChangeEntry> {
        self.entries.iter().filter(|e| e.worktree.is_some())
    }

    pub fn untracked(&self) -> impl Iterator<Item = &ChangeEntry> {
        self.entries.iter().filter(|e| e.untracked)
    }

    pub fn ignored(&self) -> impl Iterator<Item = &ChangeEntry> {
        self.entries.iter().filter(|e| e.ignored)
    }

    pub fn conflicted(&self) -> impl Iterator<Item = &ChangeEntry> {
        self.entries.iter().filter(|e| e.conflict.is_some())
    }

    /// Anything to commit, discard or resolve (ignored files do not count).
    pub fn dirty(&self) -> bool {
        self.entries.iter().any(|e| !e.ignored)
    }
}

// ---------------------------------------------------------------- command

/// What to ask `status` for.
#[derive(Clone, Copy, Debug, Default)]
pub struct StatusOptions {
    /// Also list ignored files (`--ignored=traditional`, which with every untracked file listed shows an
    /// ignored folder by the files in it).
    pub include_ignored: bool,
    /// Add `--show-stash`, which needs Git 2.35 (Graft's minimum is 2.38).
    pub show_stash: bool,
}

/// `status --porcelain=v2 -z --branch --untracked-files=all`, a read.
pub fn status_command(options: StatusOptions) -> GitCommand {
    let mut args = vec![
        "status",
        "--porcelain=v2",
        "-z",
        "--branch",
        "--untracked-files=all",
    ];
    if options.include_ignored {
        args.push("--ignored=traditional");
    }
    if options.show_stash {
        args.push("--show-stash");
    }
    GitCommand::read(args)
}

// ----------------------------------------------------------------- parser

fn err(what: impl Into<String>) -> ParseError {
    ParseError(what.into())
}

/// Splits `text` at the first `count - 1` spaces; the last field is the rest (a path may hold spaces).
fn fields(text: &[u8], count: usize) -> Result<Vec<&[u8]>, ParseError> {
    let parts: Vec<&[u8]> = text.splitn(count, |b| *b == b' ').collect();
    if parts.len() == count {
        Ok(parts)
    } else {
        Err(err(format!(
            "status record has {} fields, expected {count}",
            parts.len()
        )))
    }
}

fn path_of(bytes: &[u8]) -> Result<GitPath, ParseError> {
    if bytes.is_empty() {
        Err(err("status entry without a path"))
    } else {
        Ok(GitPath::from_bytes(bytes))
    }
}

fn ascii<'a>(bytes: &'a [u8], what: &str) -> Result<&'a str, ParseError> {
    std::str::from_utf8(bytes).map_err(|_| err(format!("{what} is not text")))
}

fn side(xy: &[u8], at: usize) -> Result<Option<ChangeKind>, ParseError> {
    if xy.len() != 2 || xy.iter().any(|b| !b".MTADRC".contains(b)) {
        return Err(err(format!("status \"{}\"", String::from_utf8_lossy(xy))));
    }
    Ok(match xy[at] {
        b'.' => None,
        b'M' => Some(ChangeKind::Modified),
        b'T' => Some(ChangeKind::TypeChanged),
        b'A' => Some(ChangeKind::Added),
        b'D' => Some(ChangeKind::Deleted),
        b'R' => Some(ChangeKind::Renamed),
        _ => Some(ChangeKind::Copied),
    })
}

/// `N...` for a file; `S` then `C` (commit changed), `M` (tracked changes) and `U` (untracked), or `.`.
fn submodule(field: &[u8]) -> Result<Option<SubmoduleChange>, ParseError> {
    if field.len() != 4 || !matches!(field[0], b'N' | b'S') {
        return Err(err(format!(
            "submodule field \"{}\"",
            String::from_utf8_lossy(field)
        )));
    }
    if field[0] == b'N' {
        return Ok(None);
    }
    Ok(Some(SubmoduleChange {
        commit_changed: field[1] == b'C',
        tracked_modified: field[2] == b'M',
        untracked: field[3] == b'U',
    }))
}

fn mode(field: &[u8]) -> Result<u32, ParseError> {
    u32::from_str_radix(ascii(field, "file mode")?, 8).map_err(|_| err("file mode is not octal"))
}

/// `1 XY sub mH mI mW hH hI path`, or for a rename or copy `2 XY sub mH mI mW hH hI Xscore path`.
fn tracked(text: &[u8], rename: bool) -> Result<ChangeEntry, ParseError> {
    let parts = fields(text, if rename { 10 } else { 9 })?;
    let xy = parts[1];
    let mut entry = ChangeEntry::bare(path_of(parts[parts.len() - 1])?);
    entry.index = side(xy, 0)?;
    entry.worktree = side(xy, 1)?;
    entry.submodule = submodule(parts[2])?;
    entry.modes = Some(FileModes {
        head: mode(parts[3])?,
        index: mode(parts[4])?,
        worktree: mode(parts[5])?,
    });
    let moved = |k: Option<ChangeKind>| matches!(k, Some(ChangeKind::Renamed | ChangeKind::Copied));
    if rename && !moved(entry.index) && !moved(entry.worktree) {
        return Err(err(format!(
            "a rename record whose status is {}",
            String::from_utf8_lossy(xy)
        )));
    }
    Ok(entry)
}

/// `u XY sub m1 m2 m3 mW h1 h2 h3 path`.
fn unmerged(text: &[u8]) -> Result<ChangeEntry, ParseError> {
    let parts = fields(text, 11)?;
    let kind = ConflictKind::from_code(parts[1]).ok_or_else(|| {
        err(format!(
            "unmerged status \"{}\"",
            String::from_utf8_lossy(parts[1])
        ))
    })?;
    let mut entry = ChangeEntry::bare(path_of(parts[10])?);
    entry.conflict = Some(kind);
    entry.submodule = submodule(parts[2])?;
    Ok(entry)
}

#[derive(Default)]
struct Header {
    oid: Option<String>,
    head: Option<String>,
    upstream: Option<String>,
    ab: Option<(u32, u32)>,
    stash: Option<u32>,
}

impl Header {
    fn line(&mut self, text: &[u8]) -> Result<(), ParseError> {
        // A branch name is a ref name: bytes, usually UTF-8.
        let text = crate::text::decode(text);
        let body = text.trim_start_matches("# ");
        let (key, value) = body.split_once(' ').unwrap_or((body, ""));
        match key {
            "branch.oid" => self.oid = Some(value.to_owned()),
            "branch.head" => self.head = Some(value.to_owned()),
            "branch.upstream" => self.upstream = Some(value.to_owned()),
            "branch.ab" => {
                let (a, b) = value
                    .split_once(' ')
                    .ok_or_else(|| err("branch.ab without two counts"))?;
                let count = |s: &str, sign: char| {
                    s.strip_prefix(sign)
                        .and_then(|n| n.parse::<u32>().ok())
                        .ok_or_else(|| err("branch.ab count"))
                };
                self.ab = Some((count(a, '+')?, count(b, '-')?));
            }
            "stash" => self.stash = Some(value.parse().map_err(|_| err("stash count"))?),
            _ => {} // a header newer than this parser: ignored
        }
        Ok(())
    }

    fn finish(self) -> Result<(Option<Head>, Option<Upstream>), ParseError> {
        let head = match (self.oid, self.head) {
            (None, None) => None,
            (Some(oid), Some(name)) => {
                let commit = (oid != "(initial)").then_some(oid);
                if name == "(detached)" {
                    Some(Head::Detached {
                        commit: commit.ok_or_else(|| err("a detached HEAD without a commit"))?,
                    })
                } else {
                    Some(Head::Branch { name, commit })
                }
            }
            _ => {
                return Err(err(
                    "a branch header with only one of branch.oid and branch.head",
                ))
            }
        };
        let upstream = self.upstream.map(|name| match self.ab {
            Some((ahead, behind)) => Upstream {
                name,
                ahead,
                behind,
                gone: false,
            },
            // git leaves out the counts when the upstream ref no longer exists.
            None => Upstream {
                name,
                ahead: 0,
                behind: 0,
                gone: true,
            },
        });
        Ok((head, upstream))
    }
}

/// Reads `status --porcelain=v2 -z` output, with or without `--branch`.
pub fn parse_status(stdout: &[u8]) -> Result<Status, ParseError> {
    let mut header = Header::default();
    let mut entries: Vec<ChangeEntry> = Vec::new();
    let mut original_for: Option<usize> = None;
    for record in stdout.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        if let Some(index) = original_for.take() {
            entries[index].original_path = Some(path_of(record)?);
            continue;
        }
        match record[0] {
            b'#' => header.line(record)?,
            b'1' => entries.push(tracked(record, false)?),
            b'2' => {
                entries.push(tracked(record, true)?);
                original_for = Some(entries.len() - 1);
            }
            b'u' => entries.push(unmerged(record)?),
            b'?' | b'!' => {
                let mut entry = ChangeEntry::bare(path_of(record.get(2..).unwrap_or(&[]))?);
                if record[0] == b'?' {
                    entry.untracked = true;
                } else {
                    entry.ignored = true;
                }
                entries.push(entry);
            }
            _ => {
                return Err(err(format!(
                    "status record \"{}\"",
                    String::from_utf8_lossy(&record[..record.len().min(20)])
                )))
            }
        }
    }
    if original_for.is_some() {
        return Err(err("a rename without its original path"));
    }
    let stash = header.stash;
    let (head, upstream) = header.finish()?;
    Ok(Status {
        head,
        upstream,
        stash,
        entries,
    })
}

// ------------------------------------------------------- reading a status

#[derive(Debug, thiserror::Error)]
pub enum StatusError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Parse(#[from] ParseError),
}

/// One working copy in a [`StatusTree`]: the repository itself or a submodule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkingCopy {
    /// Relative to the top repository's root; empty for the repository itself.
    pub root: GitPath,
    pub status: Status,
}

/// The top repository's status, then a working copy for each submodule it lists as changed, depth first.
/// A submodule that is not initialized (no `.git` inside) has only its row in the parent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusTree {
    pub copies: Vec<WorkingCopy>,
}

/// How deep submodules inside submodules are followed.
const MAX_DEPTH: usize = 8;

/// Runs `status` in `root` and, when `include_submodules` is set, in every initialized submodule the status
/// lists, however deeply nested. Each working copy is read on its own, as the repository it is.
pub fn read_status(
    runner: &GitRunner,
    root: &Path,
    options: StatusOptions,
    include_submodules: bool,
    cancel: &CancelToken,
) -> Result<StatusTree, StatusError> {
    let mut copies = Vec::new();
    read_copy(
        runner,
        root,
        &GitPath::from(""),
        options,
        include_submodules,
        cancel,
        0,
        &mut copies,
    )?;
    Ok(StatusTree { copies })
}

#[allow(clippy::too_many_arguments)] // one recursive helper, called from one place
fn read_copy(
    runner: &GitRunner,
    top: &Path,
    relative: &GitPath,
    options: StatusOptions,
    recurse: bool,
    cancel: &CancelToken,
    depth: usize,
    out: &mut Vec<WorkingCopy>,
) -> Result<(), StatusError> {
    let dir = relative.under(top);
    let GitOutput { stdout, .. } = runner.run(&status_command(options), &dir, cancel)?;
    let status = parse_status(&stdout)?;
    let submodules: Vec<GitPath> = status
        .entries
        .iter()
        .filter(|e| e.submodule.is_some())
        .map(|e| relative.join(&e.path))
        .collect();
    out.push(WorkingCopy {
        root: relative.clone(),
        status,
    });
    if recurse && depth < MAX_DEPTH {
        for sub in submodules {
            // `.git` is a directory, or a file pointing into the parent's `.git/modules` .
            if sub.under(top).join(".git").exists() {
                read_copy(runner, top, &sub, options, true, cancel, depth + 1, out)?;
            }
        }
    }
    Ok(())
}
