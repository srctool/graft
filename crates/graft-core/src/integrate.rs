// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Merge, rebase, cherry-pick, revert and reset (Branches and Tags), and continuing, skipping or aborting one
//! that stopped.
//!
//! A stop on conflicts is a result, not a failure: the repository then holds the operation, which the banner
//! shows. Nothing here opens an editor: messages are git's own, or the one already prepared.
//!
//! All of these are mutating calls: the caller holds the repository's write queue (ADR-3).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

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
    /// The plan does not fit the commits: why.
    #[error("{0}")]
    Plan(&'static str),
    /// The branch moved since the list was read.
    #[error("the branch has moved since the commits were listed")]
    Moved,
    #[error("could not write the rebase plan: {0}")]
    Io(#[from] std::io::Error),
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
    /// An interactive rebase stopped where it was asked to (`edit`).
    Stopped,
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

/// The most commits an interactive rebase lists.
pub const PLAN_LIMIT: usize = 200;

/// What to do with one commit of an interactive rebase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Pick,
    Reword,
    Edit,
    Squash,
    Fixup,
    Drop,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub id: String,
    pub action: Action,
    /// The new message of a `reword`, or of the commit a `squash` makes.
    pub message: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planned {
    pub id: String,
    pub subject: String,
    pub message: String,
}

/// The commits an interactive rebase would replay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// The commit they are replayed on; `None` when the first commit of the repository is one of them.
    pub base: Option<String>,
    pub head: String,
    /// Oldest first, as git replays them.
    pub commits: Vec<Planned>,
    pub pushed: bool,
}

/// One argument of the shell git runs an editor or an `exec` line in.
fn quoted(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', r"'\''"))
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
            Ok(_) if detect_operation(self.git_dir) == Some(Operation::Rebase) => {
                Ok(Outcome::Stopped)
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

    /// `rebase -i --autosquash` onto `base` (`None`: from the first commit). The caller's runner sets the
    /// sequence editor that accepts git's list.
    pub fn autosquash(&self, base: Option<&str>) -> Result<Outcome, IntegrateError> {
        self.start(&[
            "rebase",
            "--interactive",
            "--autosquash",
            "--autostash",
            "--no-update-refs",
            base.unwrap_or("--root"),
        ])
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

    /// The commits from `from` up to `HEAD`, for a list to reorder. Merge commits are not replayed by a
    /// plain list, so a range that holds one is refused.
    pub fn plan(&self, from: &str) -> Result<Plan, IntegrateError> {
        let from = self
            .text(&[
                "rev-parse",
                "--verify",
                "-q",
                &format!("{}^{{commit}}", plain(from)?),
            ])?
            .trim()
            .to_owned();
        let head = self
            .head()
            .ok_or(IntegrateError::Plan("there is no commit yet"))?;
        if self
            .text(&["merge-base", "--is-ancestor", &from, &head])
            .is_err()
        {
            return Err(IntegrateError::Plan(
                "that commit is not on the current branch",
            ));
        }
        let parents = self.text(&["rev-list", "--parents", "-n", "1", &from, "--"])?;
        let base = parents.split_whitespace().nth(1).map(str::to_owned);
        let range = base
            .as_ref()
            .map_or_else(|| head.clone(), |base| format!("{base}..{head}"));
        let count = |args: &[&str]| -> Result<usize, GitError> {
            Ok(self.text(args)?.trim().parse().unwrap_or_default())
        };
        if count(&["rev-list", "--count", "--merges", &range, "--"])? > 0 {
            return Err(IntegrateError::Plan(
                "there is a merge commit in the way; a list cannot replay it",
            ));
        }
        let total = count(&["rev-list", "--count", &range, "--"])?;
        if total > PLAN_LIMIT {
            return Err(IntegrateError::Plan("that is more than 200 commits"));
        }
        let out = self.text(&[
            "log",
            "--reverse",
            "--topo-order",
            "-z",
            "--format=%H%x00%s%x00%B",
            &range,
            "--",
        ])?;
        let fields: Vec<&str> = out.split('\0').collect();
        let commits = fields
            .chunks_exact(3)
            .map(|f| Planned {
                id: f[0].to_owned(),
                subject: f[1].to_owned(),
                message: f[2].trim_end().to_owned(),
            })
            .collect();
        let pushed = count(&["rev-list", "--count", "@{upstream}..HEAD", "--"])
            .is_ok_and(|unpushed| total > unpushed);
        Ok(Plan {
            base,
            head,
            commits,
            pushed,
        })
    }

    /// Replays the commits of [`Self::plan`] as `steps` say. Every one of them is named once; `head` is the one
    /// the list was read at.
    pub fn interactive(
        &self,
        from: &str,
        head: &str,
        steps: &[Step],
    ) -> Result<Outcome, IntegrateError> {
        let plan = self.plan(from)?;
        if plan.head != head {
            return Err(IntegrateError::Moved);
        }
        let listed: HashSet<&str> = plan.commits.iter().map(|c| c.id.as_str()).collect();
        let named: HashSet<&str> = steps.iter().map(|s| s.id.as_str()).collect();
        if steps.len() != listed.len() || named != listed {
            return Err(IntegrateError::Plan("the list must name each commit once"));
        }
        let kept = steps.iter().find(|s| s.action != Action::Drop);
        if kept.is_some_and(|s| matches!(s.action, Action::Squash | Action::Fixup)) {
            return Err(IntegrateError::Plan(
                "the first commit kept has nothing to be squashed into",
            ));
        }

        // The messages outlive this call: a rebase that stops reads them when it is continued.
        let folder: PathBuf = self.git_dir.join("graft-rebase");
        if folder.exists() {
            fs::remove_dir_all(&folder)?;
        }
        fs::create_dir_all(&folder)?;
        let mut todo = String::new();
        for (at, step) in steps.iter().enumerate() {
            let message = step.message.as_deref().filter(|m| !m.trim().is_empty());
            let verb = match step.action {
                Action::Pick | Action::Reword => "pick",
                Action::Edit => "edit",
                // A squash with a written message is a fixup followed by the new message.
                Action::Squash if message.is_none() => "squash",
                Action::Squash | Action::Fixup => "fixup",
                Action::Drop => "drop",
            };
            todo.push_str(&format!("{verb} {}\n", step.id));
            if matches!(step.action, Action::Reword | Action::Squash) {
                if let Some(message) = message {
                    let file = folder.join(format!("message-{at}"));
                    fs::write(&file, message)?;
                    todo.push_str(&format!(
                        "exec git commit --amend --allow-empty -F {}\n",
                        quoted(&file)
                    ));
                }
            }
        }
        let list = folder.join("todo");
        fs::write(&list, todo)?;

        let base = plan.base.as_deref().unwrap_or("--root");
        // Git runs the editor through its shell, with the list's path after it: copy ours over it.
        let runner = self
            .runner
            .clone()
            .with_env("GIT_SEQUENCE_EDITOR", format!("cp {}", quoted(&list)));
        let with = Integrate {
            runner: &runner,
            ..*self
        };
        with.start(&[
            "rebase",
            "--interactive",
            "--no-autosquash",
            "--no-update-refs",
            "--empty=keep",
            base,
        ])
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
            Some(Operation::Am) => "am",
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
