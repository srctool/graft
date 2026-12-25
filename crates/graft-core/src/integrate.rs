// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Merge, rebase, cherry-pick, revert and reset (Branches and Tags), and continuing, skipping or aborting one
//! that stopped.
//!
//! A stop on conflicts is a result, not a failure: the repository then holds the operation, which the banner
//! shows. Nothing here opens an editor: messages are git's own, or the one already prepared.
//!
//! All of these are mutating calls: the caller holds the repository's write queue (ADR-3).

use std::fs;
use std::path::Path;

use crate::git::{CancelToken, GitCommand, GitError, GitRunner};
use crate::session::{detect_operation, Operation};

/// The most commits listed by a preview; the count says how many there are.
pub const LISTED: usize = 100;

#[derive(Debug, thiserror::Error)]
pub enum IntegrateError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error("not a commit or ref name: {0}")]
    Name(String),
    /// Changes in the way: nothing was done.
    #[error("local changes would be overwritten")]
    DirtyWorktree,
    /// Another operation waits to be continued or aborted.
    #[error("an operation is already in progress")]
    Busy,
    #[error("no operation is in progress")]
    Idle,
}

/// How an operation ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// There was nothing to bring in.
    UpToDate,
    /// The changes of a squash merge are staged and wait to be committed.
    Staged,
    /// It stopped: the files in conflict wait for the user.
    Conflicts,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MergeOptions {
    /// A merge commit even when a fast-forward would do.
    pub no_ff: bool,
    pub squash: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetMode {
    Soft,
    Mixed,
    Hard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resume {
    Continue,
    Skip,
    Abort,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub id: String,
    pub subject: String,
}

/// What a rebase or a reset would move off the branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leaving {
    /// Newest first, at most [`LISTED`].
    pub commits: Vec<Listed>,
    pub total: usize,
    /// Some of them are on the branch's upstream already, so a push would need force.
    pub pushed: bool,
    /// Tracked files with uncommitted changes, which `reset --hard` overwrites.
    pub changed: usize,
}

/// Where a stopped operation is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub operation: Operation,
    /// The step of a rebase, from 1, and how many there are.
    pub step: Option<(u32, u32)>,
    pub conflicts: usize,
}

pub struct Integrate<'a> {
    pub runner: &'a GitRunner,
    pub cwd: &'a Path,
    pub git_dir: &'a Path,
    pub cancel: &'a CancelToken,
}

fn plain(name: &str) -> Result<&str, IntegrateError> {
    if name.is_empty() || name.starts_with('-') || name.contains(['\0', '\n', ' ']) {
        return Err(IntegrateError::Name(name.to_owned()));
    }
    Ok(name)
}

impl Integrate<'_> {
    fn text(&self, args: &[&str]) -> Result<String, GitError> {
        let command = GitCommand::read(args.iter().copied());
        let out = self.runner.run(&command, self.cwd, self.cancel)?;
        Ok(crate::text::decode(&out.stdout).into_owned())
    }

    fn head(&self) -> Option<String> {
        self.text(&["rev-parse", "--verify", "-q", "HEAD"])
            .ok()
            .map(|id| id.trim().to_owned())
    }

    fn unmerged(&self) -> Result<usize, GitError> {
        let out = self.text(&["diff", "--name-only", "--diff-filter=U", "-z"])?;
        Ok(out.split('\0').filter(|f| !f.is_empty()).count())
    }

    /// Runs `args`, which may stop on conflicts, and says how it ended.
    fn start(&self, args: &[&str]) -> Result<Outcome, IntegrateError> {
        if detect_operation(self.git_dir).is_some_and(|o| o != Operation::Bisect) {
            return Err(IntegrateError::Busy);
        }
        self.finish(args)
    }

    fn finish(&self, args: &[&str]) -> Result<Outcome, IntegrateError> {
        let before = self.head();
        let command = GitCommand::write(args.iter().copied());
        // `--continue` asks for a message in an editor: `true` keeps the one git prepared.
        let runner = self.runner.clone().with_env("GIT_EDITOR", "true");
        match runner.run(&command, self.cwd, self.cancel) {
            Ok(_) if self.head() == before && detect_operation(self.git_dir).is_none() => {
                Ok(Outcome::UpToDate)
            }
            Ok(_) => Ok(Outcome::Done),
            Err(error @ GitError::Failed { .. }) => {
                if self.unmerged()? > 0 || detect_operation(self.git_dir).is_some() {
                    return Ok(Outcome::Conflicts);
                }
                let GitError::Failed { stderr, .. } = &error else {
                    return Err(error.into());
                };
                let text = String::from_utf8_lossy(stderr);
                if [
                    "would be overwritten",
                    "commit or stash",
                    "commit your changes or stash",
                ]
                .iter()
                .any(|m| text.contains(m))
                    || text.contains("unstaged changes")
                    || text.contains("uncommitted changes")
                {
                    return Err(IntegrateError::DirtyWorktree);
                }
                Err(error.into())
            }
            Err(error) => Err(error.into()),
        }
    }

    pub fn merge(&self, name: &str, options: MergeOptions) -> Result<Outcome, IntegrateError> {
        let mut args = vec!["merge", "--no-edit"];
        if options.squash {
            args.push("--squash");
        } else if options.no_ff {
            args.push("--no-ff");
        }
        args.push(plain(name)?);
        let outcome = self.start(&args)?;
        // A squash moves nothing: what it brought is in the index.
        if options.squash && outcome == Outcome::UpToDate {
            let staged = self.text(&["diff", "--cached", "--name-only", "-z"])?;
            if !staged.is_empty() {
                return Ok(Outcome::Staged);
            }
        }
        Ok(outcome)
    }

    pub fn rebase(&self, onto: &str) -> Result<Outcome, IntegrateError> {
        self.start(&["rebase", plain(onto)?])
    }

    fn is_merge(&self, commit: &str) -> Result<bool, GitError> {
        let line = self.text(&["rev-list", "--parents", "-n", "1", commit, "--"])?;
        Ok(line.split_whitespace().count() > 2)
    }

    /// Applies (`cherry-pick`) or undoes (`revert`) `commits` in the order given. A merge commit counts against
    /// its first parent.
    fn apply(&self, verb: &str, commits: &[String]) -> Result<Outcome, IntegrateError> {
        let mut args = vec![verb];
        if verb == "revert" {
            args.push("--no-edit");
        }
        let mut merge = false;
        for commit in commits {
            merge |= self.is_merge(plain(commit)?)?;
        }
        if merge {
            args.extend(["-m", "1"]);
        }
        if commits.is_empty() {
            return Err(IntegrateError::Name(String::new()));
        }
        args.extend(commits.iter().map(String::as_str));
        self.start(&args)
    }

    pub fn cherry_pick(&self, commits: &[String]) -> Result<Outcome, IntegrateError> {
        self.apply("cherry-pick", commits)
    }

    pub fn revert(&self, commits: &[String]) -> Result<Outcome, IntegrateError> {
        self.apply("revert", commits)
    }

    pub fn reset(&self, target: &str, mode: ResetMode) -> Result<(), IntegrateError> {
        let mode = match mode {
            ResetMode::Soft => "--soft",
            ResetMode::Mixed => "--mixed",
            ResetMode::Hard => "--hard",
        };
        let command = GitCommand::write(["reset", "--quiet", mode, plain(target)?, "--"]);
        self.runner.run(&command, self.cwd, self.cancel)?;
        Ok(())
    }

    /// The commits of `HEAD` that are not in `target`.
    pub fn leaving(&self, target: &str) -> Result<Leaving, IntegrateError> {
        let range = format!("{}..HEAD", plain(target)?);
        let total: usize = self
            .text(&["rev-list", "--count", &range, "--"])?
            .trim()
            .parse()
            .unwrap_or_default();
        let listed = format!("--max-count={LISTED}");
        let commits = self
            .text(&["log", &listed, "--format=%h%x00%s", &range, "--"])?
            .lines()
            .filter_map(|l| l.split_once('\0'))
            .map(|(id, subject)| Listed {
                id: id.to_owned(),
                subject: subject.to_owned(),
            })
            .collect();
        // Without an upstream nothing is pushed.
        let pushed = self
            .text(&["rev-list", "--count", "@{upstream}..HEAD", "--"])
            .ok()
            .and_then(|n| n.trim().parse::<usize>().ok())
            .is_some_and(|unpushed| total > unpushed);
        let changed = self
            .text(&["status", "--porcelain=v2", "-z", "--untracked-files=no"])?
            .split('\0')
            .filter(|l| l.starts_with("1 ") || l.starts_with("2 ") || l.starts_with("u "))
            .count();
        Ok(Leaving {
            commits,
            total,
            pushed,
            changed,
        })
    }

    /// The operation that waits, if any.
    pub fn progress(&self) -> Result<Option<Progress>, IntegrateError> {
        let Some(operation) = detect_operation(self.git_dir) else {
            return Ok(None);
        };
        let number = |file: &str| -> Option<u32> {
            fs::read_to_string(self.git_dir.join(file))
                .ok()?
                .trim()
                .parse()
                .ok()
        };
        let step = number("rebase-merge/msgnum")
            .zip(number("rebase-merge/end"))
            .or_else(|| number("rebase-apply/next").zip(number("rebase-apply/last")));
        Ok(Some(Progress {
            operation,
            step,
            conflicts: self.unmerged()?,
        }))
    }

    /// Continues, skips a step of, or aborts the operation in progress.
    pub fn resume(&self, how: Resume) -> Result<Outcome, IntegrateError> {
        let verb = match detect_operation(self.git_dir) {
            Some(Operation::Merge) => "merge",
            Some(Operation::Rebase) => "rebase",
            Some(Operation::CherryPick) => "cherry-pick",
            Some(Operation::Revert) => "revert",
            Some(Operation::Bisect) | None => return Err(IntegrateError::Idle),
        };
        let flag = match how {
            Resume::Continue => "--continue",
            // A merge is one step: there is nothing to skip to.
            Resume::Skip if verb == "merge" => return Err(IntegrateError::Idle),
            Resume::Skip => "--skip",
            Resume::Abort => "--abort",
        };
        if how == Resume::Continue && self.unmerged()? > 0 {
            return Ok(Outcome::Conflicts);
        }
        match self.finish(&[verb, flag])? {
            // Aborting goes back to where `HEAD` already is.
            Outcome::UpToDate => Ok(Outcome::Done),
            other => Ok(other),
        }
    }
}
