// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The reflog as one timeline, and the commits nothing points to any more (Reflog and Recovery).

use std::collections::HashMap;
use std::path::Path;

use crate::branch::{list_branches, BranchError, BranchKind};
use crate::git::{CancelToken, GitCommand, GitError, GitRunner};
use crate::text::decode;

/// One move of `HEAD` or of a branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// `HEAD` or `refs/heads/…`.
    pub reference: String,
    /// Where it moved to.
    pub new: String,
    /// Where it was before; `None` for the ref's oldest entry, which the reflog doesn't say.
    pub old: Option<String>,
    /// When it moved, in Unix seconds.
    pub time: i64,
    /// What git wrote: `reset: moving to HEAD~3`, `rebase (finish): …`.
    pub message: String,
}

/// A commit no ref and no reflog points to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lost {
    pub id: String,
    pub time: i64,
    pub author: String,
    pub subject: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ReflogError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Branch(#[from] BranchError),
    #[error("git's output is not what was asked for: {0}")]
    Output(&'static str),
    #[error("there is no local branch named {0}")]
    NoBranch(String),
    #[error("{0} is checked out in another worktree")]
    CheckedOutElsewhere(String),
    #[error("{0} is not a commit of this repository")]
    NoCommit(String),
}

/// The reflogs of `HEAD` and of every local branch, newest first; only `reference`'s when given.
pub fn read_reflog(
    runner: &GitRunner,
    cwd: &Path,
    reference: Option<&str>,
    cancel: &CancelToken,
) -> Result<Vec<Entry>, ReflogError> {
    let refs: Vec<String> = match reference {
        Some(one) => vec![one.to_owned()],
        None => {
            let mut all = vec!["HEAD".to_owned()];
            all.extend(
                list_branches(runner, cwd, cancel)?
                    .into_iter()
                    .filter(|b| b.kind == BranchKind::Local)
                    .map(|b| b.full_ref),
            );
            all
        }
    };
    let mut entries = Vec::new();
    for name in refs {
        // One log each: walking several reflogs at once mixes their entries, and `old` needs a ref's own order.
        let command = GitCommand::read([
            "log",
            "-g",
            "--no-show-signature",
            "--date=unix",
            "-z",
            "--format=%H%x00%gd%x00%gs",
            "--end-of-options",
            name.as_str(),
            "--",
        ]);
        let out = match runner.run(&command, cwd, cancel) {
            Ok(out) => out.stdout,
            // Before the first commit `HEAD` names nothing, and a ref may have gone since it was listed.
            Err(GitError::Failed { .. }) => continue,
            Err(e) => return Err(e.into()),
        };
        let start = entries.len();
        entries.extend(parse(&out, &name)?);
        for at in start..entries.len() {
            entries[at].old = entries.get(at + 1).map(|older| older.new.clone());
        }
    }
    // Stable, so two moves of one ref in one second keep their order.
    entries.sort_by_key(|e| std::cmp::Reverse(e.time));
    Ok(entries)
}

/// `%H`, `%gd` (`main@{1700000000}`) and `%gs`, each ended by a NUL.
fn parse(out: &[u8], reference: &str) -> Result<Vec<Entry>, ReflogError> {
    let mut fields: Vec<&[u8]> = out.split(|b| *b == 0).collect();
    if fields.last() == Some(&&b""[..]) {
        fields.pop();
    }
    if fields.len() % 3 != 0 {
        return Err(ReflogError::Output("a reflog entry is cut short"));
    }
    fields
        .chunks(3)
        .map(|f| {
            let selector = decode(f[1]);
            let time = selector
                .rsplit_once("@{")
                .and_then(|(_, t)| t.strip_suffix('}'))
                .and_then(|t| t.parse().ok())
                .ok_or(ReflogError::Output("a reflog entry has no time"))?;
            Ok(Entry {
                reference: reference.to_owned(),
                new: decode(f[0]).into_owned(),
                old: None,
                time,
                message: decode(f[2]).into_owned(),
            })
        })
        .collect()
}

/// The commits `git fsck` finds unreachable once the reflogs don't count, newest first, at most `limit`.
pub fn lost_commits(
    runner: &GitRunner,
    cwd: &Path,
    limit: usize,
    cancel: &CancelToken,
) -> Result<Vec<Lost>, ReflogError> {
    let fsck = runner.run(
        &GitCommand::read(["fsck", "--unreachable", "--no-reflogs", "--no-progress"]),
        cwd,
        cancel,
    )?;
    let ids: String = decode(&fsck.stdout)
        .lines()
        .filter_map(|l| l.strip_prefix("unreachable commit "))
        .flat_map(|id| [id, "\n"])
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let command = GitCommand::read([
        "log".to_owned(),
        "--no-walk=sorted".to_owned(),
        "--no-show-signature".to_owned(),
        "--stdin".to_owned(),
        "-z".to_owned(),
        // Local history's thinned snapshots end up unreachable too; the trailer tells them apart.
        "--format=%H%x00%ct%x00%an%x00%s%x00%(trailers:key=Graft-History-Version,valueonly)"
            .to_owned(),
    ])
    .with_input(ids.into_bytes());
    let out = runner.run(&command, cwd, cancel)?.stdout;
    let fields: Vec<&[u8]> = out.split(|b| *b == 0).collect();
    let mut seen = HashMap::new();
    let mut lost = Vec::new();
    for f in fields.chunks_exact(5) {
        if !f[4].is_empty() {
            continue;
        }
        let id = decode(f[0]).into_owned();
        let subject = decode(f[3]).into_owned();
        if seen.insert(id.clone(), ()).is_some() {
            continue;
        }
        if lost.len() == limit {
            break;
        }
        lost.push(Lost {
            id,
            time: decode(f[1])
                .parse()
                .map_err(|_| ReflogError::Output("a commit has no time"))?,
            author: decode(f[2]).into_owned(),
            subject,
        });
    }
    Ok(lost)
}

/// The full id of `commit`, which may be any name git resolves to one.
fn resolve(
    runner: &GitRunner,
    cwd: &Path,
    commit: &str,
    cancel: &CancelToken,
) -> Result<String, ReflogError> {
    let spec = format!("{commit}^{{commit}}");
    let command = GitCommand::read(["rev-parse", "--verify", "-q", "--end-of-options", &spec]);
    match runner.run(&command, cwd, cancel) {
        Ok(out) => Ok(decode(&out.stdout).trim_end().to_owned()),
        Err(GitError::Failed { .. }) => Err(ReflogError::NoCommit(commit.to_owned())),
        Err(e) => Err(e.into()),
    }
}

/// `HEAD` on the commit itself, no branch moved.
pub fn checkout_detached(
    runner: &GitRunner,
    cwd: &Path,
    commit: &str,
    cancel: &CancelToken,
) -> Result<(), ReflogError> {
    let id = resolve(runner, cwd, commit, cancel)?;
    runner.run(&GitCommand::write(["switch", "--detach", &id]), cwd, cancel)?;
    Ok(())
}

/// Puts the local branch `name` back on `commit`. The branch that is checked out moves with `reset --keep`, which
/// keeps uncommitted changes and refuses where it would overwrite one; any other with `update-ref`, which fails when
/// the branch has moved in the meantime. Either way the reflog holds the way back.
pub fn restore_branch(
    runner: &GitRunner,
    cwd: &Path,
    name: &str,
    commit: &str,
    cancel: &CancelToken,
) -> Result<(), ReflogError> {
    let branch = list_branches(runner, cwd, cancel)?
        .into_iter()
        .find(|b| b.kind == BranchKind::Local && b.name == name)
        .ok_or_else(|| ReflogError::NoBranch(name.to_owned()))?;
    let id = resolve(runner, cwd, commit, cancel)?;
    let command = if branch.current {
        GitCommand::write(["reset", "--keep", &id])
    } else if branch.worktree.is_some() {
        // Moving the ref under a checkout would leave its files looking changed.
        return Err(ReflogError::CheckedOutElsewhere(name.to_owned()));
    } else {
        GitCommand::write([
            "update-ref",
            "-m",
            "graft: restore from the reflog",
            &branch.full_ref,
            &id,
            &branch.id,
        ])
    };
    runner.run(&command, cwd, cancel)?;
    Ok(())
}
