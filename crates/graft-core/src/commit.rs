// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Commit and amend through [`GitRunner`] (Working Copy and Commit).
//!
//! The message goes in on stdin (`-F -`), so no editor ever opens and no message is parsed from argv. Sign-off
//! is git's own `-s`, and signing follows the user's git config, as the note says. Hooks run, unless the
//! caller asks for `--no-verify`, which is explicit. A hook that fails makes the commit fail with git's stderr.
//!
//! A commit is a mutating call: the caller holds the repository's write queue (ADR-3).

use std::path::Path;

use crate::git::{CancelToken, GitCommand, GitError, GitRunner};

/// What to commit: the index as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommitRequest {
    /// The whole message, subject first. `None` only with `amend`, which keeps the old one.
    pub message: Option<String>,
    /// Replace the last commit instead of adding one.
    pub amend: bool,
    /// Add a `Signed-off-by` trailer (`git commit -s`).
    pub sign_off: bool,
    /// Skip the pre-commit and commit-msg hooks (`--no-verify`).
    pub no_verify: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum CommitError {
    #[error(transparent)]
    Git(#[from] GitError),
    /// The message is empty (only an amend may leave it out).
    #[error("the commit message is empty")]
    EmptyMessage,
    /// Nothing is staged, and no merge is waiting to be concluded.
    #[error("nothing is staged")]
    NothingStaged,
}

/// The arguments of `git commit` for `request`.
pub fn commit_command(request: &CommitRequest) -> Result<GitCommand, CommitError> {
    let mut args = vec!["commit".to_owned(), "--quiet".to_owned()];
    if request.amend {
        args.push("--amend".to_owned());
    }
    if request.sign_off {
        args.push("-s".to_owned());
    }
    if request.no_verify {
        args.push("--no-verify".to_owned());
    }
    let message = request
        .message
        .as_deref()
        .map(str::trim_end)
        .filter(|m| !m.trim().is_empty());
    let command = match message {
        Some(message) => {
            // `--cleanup=whitespace` keeps `#` lines: a message is not an editor buffer.
            args.extend([
                "--cleanup=whitespace".to_owned(),
                "-F".to_owned(),
                "-".to_owned(),
            ]);
            let mut text = message.to_owned();
            text.push('\n');
            GitCommand::write(args).with_input(text)
        }
        None if request.amend && request.message.is_none() => {
            args.push("--no-edit".to_owned());
            GitCommand::write(args)
        }
        None => return Err(CommitError::EmptyMessage),
    };
    Ok(command)
}

/// Commits the index (or amends the last commit) and returns the new `HEAD`'s object id.
pub fn commit(
    runner: &GitRunner,
    cwd: &Path,
    request: &CommitRequest,
    cancel: &CancelToken,
) -> Result<String, CommitError> {
    let command = commit_command(request)?;
    if !request.amend
        && !has_staged_changes(runner, cwd, cancel)?
        && !merge_in_progress(runner, cwd, cancel)?
    {
        return Err(CommitError::NothingStaged);
    }
    runner.run(&command, cwd, cancel)?;
    let head = runner.run(
        &GitCommand::read(["rev-parse", "--verify", "HEAD"]),
        cwd,
        cancel,
    )?;
    Ok(String::from_utf8_lossy(&head.stdout).trim().to_owned())
}

fn has_staged_changes(
    runner: &GitRunner,
    cwd: &Path,
    cancel: &CancelToken,
) -> Result<bool, GitError> {
    let out = runner.run(
        &GitCommand::read(["diff", "--cached", "--name-only", "-z", "--no-renames"]),
        cwd,
        cancel,
    )?;
    Ok(!out.stdout.is_empty())
}

/// A merge with nothing left to stage is concluded by a commit, so an empty index is not an error then.
fn merge_in_progress(
    runner: &GitRunner,
    cwd: &Path,
    cancel: &CancelToken,
) -> Result<bool, GitError> {
    let out = runner.run(
        &GitCommand::read(["rev-parse", "--git-path", "MERGE_HEAD"]),
        cwd,
        cancel,
    )?;
    let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    Ok(cwd.join(path).exists())
}
