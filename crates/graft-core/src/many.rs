// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Many repositories at once (**Graft: Repositories**): what each one looks like, a fetch and a careful pull.
//! Each function works on one repository; the caller runs them side by side and through each one's write queue.

use std::path::Path;

use crate::git::{CancelToken, GitRunner};
use crate::session::{detect_operation, Operation};
use crate::status::{read_status, Head, StatusError, StatusOptions};
use crate::sync::{fetch, pull, FetchRequest, PullMode, PullRequest, SyncError};

/// One repository at a glance.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoState {
    /// `None` when `HEAD` is detached.
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub upstream_gone: bool,
    /// Changed paths, untracked files included.
    pub changes: usize,
    /// Changed paths git tracks: a pull is left to the user while there are any.
    pub tracked_changes: usize,
    pub operation: Option<Operation>,
}

pub fn repo_state(
    runner: &GitRunner,
    cwd: &Path,
    git_dir: &Path,
    cancel: &CancelToken,
) -> Result<RepoState, StatusError> {
    let tree = read_status(runner, cwd, StatusOptions::default(), false, cancel)?;
    let mut state = RepoState {
        operation: detect_operation(git_dir),
        ..RepoState::default()
    };
    if let Some(copy) = tree.copies.first() {
        let status = &copy.status;
        if let Some(Head::Branch { name, .. }) = &status.head {
            state.branch = Some(name.clone());
        }
        if let Some(upstream) = &status.upstream {
            state.upstream = Some(upstream.name.clone());
            state.ahead = upstream.ahead;
            state.behind = upstream.behind;
            state.upstream_gone = upstream.gone;
        }
        state.changes = status.entries.len();
        state.tracked_changes = status.entries.iter().filter(|e| !e.untracked).count();
    }
    Ok(state)
}

/// Why **Pull all** leaves a repository alone, `None` when it may fast-forward it.
#[must_use]
pub fn pull_skip(state: &RepoState) -> Option<&'static str> {
    if state.operation.is_some() {
        Some("A merge, rebase or other operation is under way.")
    } else if state.branch.is_none() {
        Some("No branch is checked out.")
    } else if state.upstream.is_none() {
        Some("The branch has no upstream.")
    } else if state.upstream_gone {
        Some("The upstream branch is gone.")
    } else if state.tracked_changes > 0 {
        Some("It has uncommitted changes.")
    } else if state.ahead > 0 && state.behind > 0 {
        Some("The branch and its upstream have diverged.")
    } else {
        None
    }
}

/// What **Pull all** did to one repository.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pulled {
    Pulled,
    UpToDate,
    Skipped(&'static str),
}

/// `fetch --prune` of every remote.
pub fn fetch_one(runner: &GitRunner, cwd: &Path, cancel: &CancelToken) -> Result<(), SyncError> {
    fetch(runner, cwd, &FetchRequest::default(), cancel, None)?;
    Ok(())
}

/// Fetches, then `pull --ff-only` when the repository is clean and only behind.
pub fn pull_one(
    runner: &GitRunner,
    cwd: &Path,
    git_dir: &Path,
    cancel: &CancelToken,
) -> Result<Pulled, SyncError> {
    fetch_one(runner, cwd, cancel)?;
    let state = repo_state(runner, cwd, git_dir, cancel).map_err(|e| match e {
        StatusError::Git(e) => SyncError::Git(e),
        StatusError::Parse(e) => SyncError::Git(crate::git::GitError::Io(std::io::Error::other(e))),
    })?;
    if let Some(reason) = pull_skip(&state) {
        return Ok(Pulled::Skipped(reason));
    }
    if state.behind == 0 {
        return Ok(Pulled::UpToDate);
    }
    let request = PullRequest::new(PullMode::FastForwardOnly);
    pull(runner, cwd, &request, cancel, None)?;
    Ok(Pulled::Pulled)
}
