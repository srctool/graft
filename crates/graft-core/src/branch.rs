// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Branches (Branches and Tags): the list with ahead/behind against each upstream, the recently used ones,
//! create and checkout.
//!
//! The list is **one** `for-each-ref` (Git Engine): git itself counts ahead and behind (`%(upstream:track)`),
//! the same numbers as `rev-list --left-right --count`, so no process is spawned per branch. Names are
//! validated by `git check-ref-format --branch` before anything is created. Checking a branch out uses
//! `git switch`, and its refusals are told apart: changes in the way, a branch that another worktree holds,
//! a name that already exists.
//!
//! Create and checkout are mutating calls: the caller holds the repository's write queue (ADR-3).

use std::collections::HashSet;
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;

use crate::git::{CancelToken, GitCommand, GitError, GitRunner, ParseError};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BranchKind {
    Local,
    Remote,
}

/// One branch: a local one or a remote-tracking one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    /// `main`, or `origin/main` for a remote branch.
    pub name: String,
    /// `refs/heads/main` or `refs/remotes/origin/main`.
    pub full_ref: String,
    pub kind: BranchKind,
    /// The commit it points at.
    pub id: String,
    /// The branch `HEAD` is on.
    pub current: bool,
    /// Its upstream, short (`origin/main`); `None` for a remote branch or a branch with none.
    pub upstream: Option<String>,
    /// Commits it has that its upstream lacks, and the other way round. Zero without an upstream.
    pub ahead: u32,
    pub behind: u32,
    /// An upstream is configured, but its branch no longer exists on the remote.
    pub upstream_gone: bool,
    /// When its tip commit was made, in Unix seconds.
    pub tip_time: i64,
    /// The working tree that has it checked out (this one included), if any.
    pub worktree: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum BranchError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Parse(#[from] ParseError),
    /// Not a name git accepts for a branch.
    #[error("not a valid branch name: {0}")]
    InvalidName(String),
    /// A local branch of that name exists.
    #[error("a branch named {0} already exists")]
    AlreadyExists(String),
    /// Switching would overwrite local changes: offer shelve, stash, or carrying them over after a commit.
    #[error("local changes would be overwritten")]
    DirtyWorktree,
    /// The branch is checked out in another working tree; open that one instead.
    #[error("the branch is checked out in another worktree")]
    InOtherWorktree { path: Option<String> },
    #[error("a signed tag needs a message")]
    TagMessage,
}

// ---------------------------------------------------------------- listing

const FORMAT: &str = "%(refname)%00%(objectname)%00%(HEAD)%00%(upstream)%00%(upstream:short)%00%(upstream:track)%00%(committerdate:unix)%00%(worktreepath)";

pub fn list_command() -> GitCommand {
    GitCommand::read([
        "for-each-ref".to_owned(),
        format!("--format={FORMAT}"),
        "refs/heads".to_owned(),
        "refs/remotes".to_owned(),
    ])
}

/// `[ahead 2, behind 3]`, `[ahead 2]`, `[behind 3]`, `[gone]` or nothing: `(ahead, behind, gone)`.
pub fn parse_track(track: &str) -> (u32, u32, bool) {
    let inner = track.trim().trim_start_matches('[').trim_end_matches(']');
    if inner == "gone" {
        return (0, 0, true);
    }
    let (mut ahead, mut behind) = (0, 0);
    for part in inner.split(',') {
        let part = part.trim();
        if let Some(n) = part.strip_prefix("ahead ") {
            ahead = n.parse().unwrap_or(0);
        } else if let Some(n) = part.strip_prefix("behind ") {
            behind = n.parse().unwrap_or(0);
        }
    }
    (ahead, behind, false)
}

pub fn parse_branches(stdout: &[u8]) -> Result<Vec<Branch>, ParseError> {
    let text = String::from_utf8_lossy(stdout);
    let mut branches = Vec::new();
    for line in text.lines().filter(|l| !l.is_empty()) {
        let f: Vec<&str> = line.split('\0').collect();
        if f.len() != 8 {
            return Err(ParseError(
                "a ref record without its eight fields".to_owned(),
            ));
        }
        let full_ref = f[0];
        let (kind, name) = if let Some(n) = full_ref.strip_prefix("refs/heads/") {
            (BranchKind::Local, n)
        } else if let Some(n) = full_ref.strip_prefix("refs/remotes/") {
            // `origin/HEAD` is a pointer to another branch, not a branch.
            if n.ends_with("/HEAD") {
                continue;
            }
            (BranchKind::Remote, n)
        } else {
            continue;
        };
        let (ahead, behind, upstream_gone) = parse_track(f[5]);
        branches.push(Branch {
            name: name.to_owned(),
            full_ref: full_ref.to_owned(),
            kind,
            id: f[1].to_owned(),
            current: f[2] == "*",
            upstream: (!f[3].is_empty()).then(|| f[4].to_owned()),
            ahead,
            behind,
            upstream_gone,
            tip_time: f[6].parse().unwrap_or(0),
            worktree: (!f[7].is_empty()).then(|| f[7].to_owned()),
        });
    }
    Ok(branches)
}

/// Every local and remote-tracking branch, with ahead/behind, in one git call.
pub fn list_branches(
    runner: &GitRunner,
    cwd: &Path,
    cancel: &CancelToken,
) -> Result<Vec<Branch>, BranchError> {
    let out = runner.run(&list_command(), cwd, cancel)?;
    Ok(parse_branches(&out.stdout)?)
}

// ------------------------------------------------------------------- tags

/// A tag and the commit it names (an annotated tag is followed to its commit).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    pub commit: String,
}

/// `for-each-ref refs/tags`: for an annotated tag `%(*objectname)` is the commit, for a lightweight one it is empty
/// and `%(objectname)` is the commit.
pub fn tags_command() -> GitCommand {
    GitCommand::read([
        "for-each-ref",
        "--format=%(refname:strip=2)%00%(objectname)%00%(*objectname)",
        "refs/tags",
    ])
}

pub fn parse_tags(stdout: &[u8]) -> Result<Vec<Tag>, ParseError> {
    let text = crate::text::decode(stdout);
    let mut tags = Vec::new();
    for line in text.lines().filter(|l| !l.is_empty()) {
        let fields: Vec<&str> = line.split('\0').collect();
        let [name, direct, peeled] = fields[..] else {
            return Err(ParseError(format!(
                "a tag line has {} fields, expected 3",
                fields.len()
            )));
        };
        let commit = if peeled.is_empty() { direct } else { peeled };
        tags.push(Tag {
            name: name.to_owned(),
            commit: commit.to_owned(),
        });
    }
    Ok(tags)
}

pub fn list_tags(
    runner: &GitRunner,
    cwd: &Path,
    cancel: &CancelToken,
) -> Result<Vec<Tag>, BranchError> {
    let out = runner.run(&tags_command(), cwd, cancel)?;
    Ok(parse_tags(&out.stdout)?)
}

// ----------------------------------------------------------------- recent

/// The local branches checked out most recently, newest first, read from `HEAD`'s reflog
/// (`checkout: moving from a to b`). The current branch and branches that no longer exist are left out.
pub fn recent_branches(
    runner: &GitRunner,
    cwd: &Path,
    limit: usize,
    cancel: &CancelToken,
) -> Result<Vec<String>, BranchError> {
    let reflog = match runner.run(
        &GitCommand::read(["reflog", "show", "--format=%gs", "-n", "1000", "HEAD"]),
        cwd,
        cancel,
    ) {
        Ok(out) => out.stdout,
        // A repository with no commit has no reflog to read.
        Err(GitError::Failed { stderr, .. })
            if String::from_utf8_lossy(&stderr).contains("ambiguous argument")
                || String::from_utf8_lossy(&stderr).contains("unknown revision")
                || String::from_utf8_lossy(&stderr).contains("bad default revision") =>
        {
            return Ok(Vec::new())
        }
        Err(e) => return Err(e.into()),
    };
    let branches = list_branches(runner, cwd, cancel)?;
    let existing: HashSet<&str> = branches
        .iter()
        .filter(|b| b.kind == BranchKind::Local)
        .map(|b| b.name.as_str())
        .collect();
    let current = branches.iter().find(|b| b.current).map(|b| b.name.as_str());
    let mut seen = HashSet::new();
    let mut recent = Vec::new();
    for line in String::from_utf8_lossy(&reflog).lines() {
        let Some(moving) = line.strip_prefix("checkout: moving from ") else {
            continue;
        };
        let Some((_, to)) = moving.rsplit_once(" to ") else {
            continue;
        };
        if Some(to) != current && existing.contains(to) && seen.insert(to.to_owned()) {
            recent.push(to.to_owned());
            if recent.len() == limit {
                break;
            }
        }
    }
    Ok(recent)
}

// ----------------------------------------------------------------- create

/// Whether a new branch follows its start point.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tracking {
    /// Git's rule: track when the start point is a remote branch.
    #[default]
    Default,
    Track,
    NoTrack,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateBranch {
    pub name: String,
    /// A branch, tag or commit; `None` starts at `HEAD`.
    pub start: Option<String>,
    /// Switch to it (`git switch -c`) rather than only create it (`git branch`).
    pub checkout: bool,
    pub tracking: Tracking,
}

impl CreateBranch {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            start: None,
            checkout: false,
            tracking: Tracking::Default,
        }
    }
}

/// Asks git whether `name` can be a branch (`check-ref-format --branch`).
pub fn validate_branch_name(
    runner: &GitRunner,
    cwd: &Path,
    name: &str,
    cancel: &CancelToken,
) -> Result<(), BranchError> {
    let invalid = || BranchError::InvalidName(name.to_owned());
    // `-x` would be read as an option, and `@{-1}` is a shorthand that git would resolve to another name.
    if name.is_empty()
        || name.starts_with('-')
        || name == "@"
        || name == "HEAD"
        || name.contains(['\0', '\n'])
    {
        return Err(invalid());
    }
    match runner.run(
        &GitCommand::read(["check-ref-format", "--branch", name]),
        cwd,
        cancel,
    ) {
        Ok(out) if String::from_utf8_lossy(&out.stdout).trim_end() == name => Ok(()),
        Ok(_) | Err(GitError::Failed { .. }) => Err(invalid()),
        Err(e) => Err(e.into()),
    }
}

/// The git command for `request`, after its name has been validated.
pub fn create_command(request: &CreateBranch) -> GitCommand {
    let mut args: Vec<&str> = if request.checkout {
        vec!["switch"]
    } else {
        vec!["branch"]
    };
    match request.tracking {
        Tracking::Default => {}
        Tracking::Track => args.push("--track"),
        Tracking::NoTrack => args.push("--no-track"),
    }
    if request.checkout {
        args.push("-c");
    }
    args.push(&request.name);
    if let Some(start) = &request.start {
        args.push(start);
    }
    GitCommand::write(args)
}

pub fn create_branch(
    runner: &GitRunner,
    cwd: &Path,
    request: &CreateBranch,
    cancel: &CancelToken,
) -> Result<(), BranchError> {
    validate_branch_name(runner, cwd, &request.name, cancel)?;
    if let Some(start) = &request.start {
        if start.is_empty() || start.starts_with('-') {
            return Err(BranchError::InvalidName(start.clone()));
        }
    }
    runner
        .run(&create_command(request), cwd, cancel)
        .map(|_| ())
        .map_err(|e| classify(e, &request.name))
}

// --------------------------------------------------------------- checkout

/// What to switch to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckoutTarget {
    /// A local branch.
    Local(String),
    /// A remote branch such as `origin/x`: creates the local branch `x` that tracks it.
    Remote(String),
}

pub fn checkout_command(target: &CheckoutTarget) -> Result<GitCommand, BranchError> {
    let (name, track) = match target {
        CheckoutTarget::Local(name) => (name, false),
        CheckoutTarget::Remote(name) => (name, true),
    };
    if name.is_empty() || name.starts_with('-') || name.contains(['\0', '\n']) {
        return Err(BranchError::InvalidName(name.clone()));
    }
    let mut args = vec!["switch"];
    if track {
        args.push("--track");
    }
    args.push(name);
    Ok(GitCommand::write(args))
}

/// Switches branches. Changes that do not conflict come along; changes that would be overwritten stop it with
/// [`BranchError::DirtyWorktree`] and nothing changes.
pub fn checkout(
    runner: &GitRunner,
    cwd: &Path,
    target: &CheckoutTarget,
    cancel: &CancelToken,
) -> Result<(), BranchError> {
    let name = match target {
        CheckoutTarget::Local(n) | CheckoutTarget::Remote(n) => n.clone(),
    };
    runner
        .run(&checkout_command(target)?, cwd, cancel)
        .map(|_| ())
        .map_err(|e| classify(e, &name))
}

fn worktree_path() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?:checked out|used by worktree) at '([^']*)'").unwrap())
}

pub(crate) fn classify(error: GitError, name: &str) -> BranchError {
    if let GitError::Failed { stderr, .. } = &error {
        let text = String::from_utf8_lossy(stderr);
        if text.contains("already exists") {
            return BranchError::AlreadyExists(name.to_owned());
        }
        if let Some(caps) = worktree_path().captures(&text) {
            return BranchError::InOtherWorktree {
                path: Some(caps[1].to_owned()),
            };
        }
        if text.contains("already checked out") || text.contains("already used by worktree") {
            return BranchError::InOtherWorktree { path: None };
        }
        if text.contains("would be overwritten")
            || text.contains("Please commit your changes or stash them")
        {
            return BranchError::DirtyWorktree;
        }
    }
    BranchError::Git(error)
}
