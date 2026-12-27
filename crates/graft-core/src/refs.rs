// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Branch and tag actions (Branches and Tags): rename, delete, upstream, tags, and their remote counterparts.
//!
//! Every name from a request is refused when git could read it as an option. A branch that holds commits found
//! nowhere else is not deleted until the caller has seen them. A deletion on a remote carries a lease on the
//! commit the caller saw, so it removes nothing that arrived since.
//!
//! All of these are mutating calls: the caller holds the repository's write queue (ADR-3).

use std::path::Path;

use crate::branch::{validate_branch_name, BranchError};
use crate::git::{CancelToken, GitCommand, GitError, GitRunner};

/// The most commits listed for a branch that would lose them.
const LISTED: usize = 20;

/// A commit only the branch being deleted holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lost {
    pub id: String,
    pub subject: String,
}

/// What a deletion did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Deleted {
    Done,
    /// Nothing was deleted: these commits would be on no other branch, newest first (the first [`LISTED`]).
    Unmerged(Vec<Lost>),
}

fn plain(name: &str) -> Result<&str, BranchError> {
    if name.is_empty() || name.starts_with('-') || name.contains(['\0', '\n', ' ', ':']) {
        return Err(BranchError::InvalidName(name.to_owned()));
    }
    Ok(name)
}

fn run(
    runner: &GitRunner,
    cwd: &Path,
    args: &[&str],
    cancel: &CancelToken,
    name: &str,
) -> Result<(), BranchError> {
    runner
        .run(&GitCommand::write(args.iter().copied()), cwd, cancel)
        .map(|_| ())
        .map_err(|error| {
            if let GitError::Failed { stderr, .. } = &error {
                if String::from_utf8_lossy(stderr).contains("already exists") {
                    return BranchError::AlreadyExists(name.to_owned());
                }
            }
            BranchError::Git(error)
        })
}

pub fn rename_branch(
    runner: &GitRunner,
    cwd: &Path,
    name: &str,
    to: &str,
    cancel: &CancelToken,
) -> Result<(), BranchError> {
    plain(name)?;
    validate_branch_name(runner, cwd, to, cancel)?;
    run(runner, cwd, &["branch", "-m", name, to], cancel, to)
}

/// Deletes a local branch. Without `force`, one with commits that are not in `HEAD` or its upstream stays and
/// the commits are answered. The current branch is refused by git.
pub fn delete_branch(
    runner: &GitRunner,
    cwd: &Path,
    name: &str,
    force: bool,
    cancel: &CancelToken,
) -> Result<Deleted, BranchError> {
    plain(name)?;
    let flag = if force { "-D" } else { "-d" };
    match run(runner, cwd, &["branch", flag, name], cancel, name) {
        Ok(()) => Ok(Deleted::Done),
        Err(BranchError::Git(GitError::Failed { stderr, .. }))
            if !force && String::from_utf8_lossy(&stderr).contains("not fully merged") =>
        {
            Ok(Deleted::Unmerged(lost(runner, cwd, name, cancel)?))
        }
        Err(error) => Err(error),
    }
}

fn lost(
    runner: &GitRunner,
    cwd: &Path,
    name: &str,
    cancel: &CancelToken,
) -> Result<Vec<Lost>, BranchError> {
    let branch = format!("refs/heads/{name}");
    let out = runner.run(
        &GitCommand::read([
            "log",
            &format!("--max-count={LISTED}"),
            "--format=%h%x00%s",
            &branch,
            "--not",
            "HEAD",
            "--",
        ]),
        cwd,
        cancel,
    )?;
    Ok(crate::text::decode(&out.stdout)
        .lines()
        .filter_map(|line| line.split_once('\0'))
        .map(|(id, subject)| Lost {
            id: id.to_owned(),
            subject: subject.to_owned(),
        })
        .collect())
}

/// Makes `name` follow `upstream` (such as `origin/main`), or follow nothing.
pub fn set_upstream(
    runner: &GitRunner,
    cwd: &Path,
    name: &str,
    upstream: Option<&str>,
    cancel: &CancelToken,
) -> Result<(), BranchError> {
    plain(name)?;
    match upstream {
        Some(upstream) => {
            let to = format!("--set-upstream-to={}", plain(upstream)?);
            run(runner, cwd, &["branch", &to, name], cancel, name)
        }
        None => run(
            runner,
            cwd,
            &["branch", "--unset-upstream", name],
            cancel,
            name,
        ),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CreateTag {
    pub name: String,
    /// A branch, tag or commit; `None` is `HEAD`.
    pub target: Option<String>,
    /// An annotated tag carries this; without it the tag is lightweight.
    pub message: Option<String>,
    /// Signed with the key git is configured with (`-s`); needs a message.
    pub sign: bool,
}

pub fn create_tag(
    runner: &GitRunner,
    cwd: &Path,
    tag: &CreateTag,
    cancel: &CancelToken,
) -> Result<(), BranchError> {
    let full = format!("refs/tags/{}", plain(&tag.name)?);
    runner
        .run(&GitCommand::read(["check-ref-format", &full]), cwd, cancel)
        .map_err(|error| match error {
            GitError::Failed { .. } => BranchError::InvalidName(tag.name.clone()),
            other => other.into(),
        })?;
    let mut args = vec!["tag"];
    let message = tag.message.as_deref().filter(|m| !m.trim().is_empty());
    let message_arg;
    if let Some(message) = message {
        args.push(if tag.sign { "-s" } else { "-a" });
        message_arg = format!("--message={message}");
        args.push(&message_arg);
    } else if tag.sign {
        return Err(BranchError::TagMessage);
    } else {
        // `tag.gpgSign` or `tag.forceSignAnnotated` must not turn a lightweight tag into one that asks for text.
        args.push("--no-sign");
    }
    args.push(&tag.name);
    if let Some(target) = &tag.target {
        args.push(plain(target)?);
    }
    run(runner, cwd, &args, cancel, &tag.name)
}

pub fn delete_tag(
    runner: &GitRunner,
    cwd: &Path,
    name: &str,
    cancel: &CancelToken,
) -> Result<(), BranchError> {
    plain(name)?;
    run(runner, cwd, &["tag", "-d", name], cancel, name)
}

/// Checks a tag out: `HEAD` is detached at its commit.
pub fn checkout_tag(
    runner: &GitRunner,
    cwd: &Path,
    name: &str,
    cancel: &CancelToken,
) -> Result<(), BranchError> {
    let full = format!("refs/tags/{}", plain(name)?);
    runner
        .run(
            &GitCommand::write(["switch", "--detach", &full]),
            cwd,
            cancel,
        )
        .map(|_| ())
        .map_err(|error| crate::branch::classify(error, name))
}
