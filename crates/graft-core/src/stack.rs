// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Stacked branches (Stacked Branches): a chain of branches each built on the one below. A branch's parent is
//! kept in git config (`graftParent`, and `graftParentTip`, the parent's commit when the branch was last put on
//! it), so other tools can read it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::git::{CancelToken, GitCommand, GitError, GitRunner};
use crate::integrate::IntegrateError;
use crate::session::{detect_operation, Operation};
use crate::sync::{push, PushRequest, PushTarget, SyncError};
use crate::worktree::list_worktrees;

/// How a branch stands against its upstream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Upstream {
    /// Never pushed.
    None,
    Same,
    /// Has commits to push.
    Ahead,
    /// The upstream has commits this branch lacks.
    Behind,
    /// Both moved: a restack or an amend, or someone else's push.
    Diverged,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StackBranch {
    pub name: String,
    pub parent: String,
    /// The tip commit.
    pub head: String,
    /// Commits above the parent.
    pub commits: u32,
    /// The parent has commits this branch is not built on.
    pub needs_restack: bool,
    pub upstream: Upstream,
    /// The other working tree it is checked out in, where git will not rebase it from here.
    pub elsewhere: Option<String>,
}

/// The branches on one trunk, each after its parent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stack {
    pub trunk: String,
    pub branches: Vec<StackBranch>,
}

/// How a restack or a sync ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Restacked {
    /// The branches that were moved, and those left because another working tree has them.
    Done {
        moved: Vec<String>,
        skipped: Vec<String>,
    },
    /// Conflicts while moving this branch: resolve, continue, then restack again.
    Conflicts { branch: String },
    /// Someone else pushed to these branches: nothing was changed.
    Diverged { branches: Vec<String> },
}

#[derive(Debug, thiserror::Error)]
pub enum StackError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Integrate(#[from] IntegrateError),
    #[error(transparent)]
    Sync(#[from] SyncError),
    #[error("not a plain branch name: {0}")]
    Name(String),
    #[error("no branch {0}")]
    Unknown(String),
    #[error("{0} is already built on {1}, so it can't be its parent")]
    Cycle(String, String),
    #[error("{0} is not part of a stack")]
    NotStacked(String),
    #[error("check out a branch first")]
    Detached,
}

/// The stack actions, run from a working tree.
pub struct Stacks<'a> {
    pub runner: &'a GitRunner,
    pub cwd: &'a Path,
    pub git_dir: &'a Path,
    pub cancel: &'a CancelToken,
}

fn plain(name: &str) -> Result<&str, StackError> {
    let bad = name.is_empty() || name.starts_with('-') || name.contains(['\0', '\n', ' ']);
    if bad {
        return Err(StackError::Name(name.to_owned()));
    }
    Ok(name)
}

fn parent_key(branch: &str) -> String {
    format!("branch.{branch}.graftParent")
}

fn tip_key(branch: &str) -> String {
    format!("branch.{branch}.graftParentTip")
}

#[derive(Clone, Default)]
struct Kept {
    parent: String,
    tip: String,
}

impl Stacks<'_> {
    fn run(&self, command: GitCommand) -> Result<String, GitError> {
        let out = self.runner.run(&command, self.cwd, self.cancel)?;
        Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
    }

    /// The commit a local branch is at.
    fn tip(&self, branch: &str) -> Option<String> {
        let name = format!("refs/heads/{branch}");
        self.run(GitCommand::read(["rev-parse", "--verify", "-q", &name]))
            .ok()
    }

    fn contains(&self, ancestor: &str, of: &str) -> bool {
        self.run(GitCommand::read([
            "merge-base",
            "--is-ancestor",
            ancestor,
            of,
        ]))
        .is_ok()
    }

    pub fn current(&self) -> Option<String> {
        self.run(GitCommand::read([
            "symbolic-ref",
            "--quiet",
            "--short",
            "HEAD",
        ]))
        .ok()
    }

    /// Every branch with a recorded parent.
    fn kept(&self) -> Result<BTreeMap<String, Kept>, GitError> {
        let pattern = r"^branch\..*\.graftparent(tip)?$";
        let command = GitCommand::read(["config", "-z", "--get-regexp", pattern]).allowing_exit(1);
        let out = self.run(command)?;
        let mut kept: BTreeMap<String, Kept> = BTreeMap::new();
        for entry in out.split('\0') {
            let Some((key, value)) = entry.split_once('\n') else {
                continue;
            };
            let Some(rest) = key.strip_prefix("branch.") else {
                continue;
            };
            if let Some(name) = rest.strip_suffix(".graftparent") {
                kept.entry(name.to_owned()).or_default().parent = value.to_owned();
            } else if let Some(name) = rest.strip_suffix(".graftparenttip") {
                kept.entry(name.to_owned()).or_default().tip = value.to_owned();
            }
        }
        kept.retain(|name, k| plain(name).is_ok() && plain(&k.parent).is_ok());
        Ok(kept)
    }

    fn upstream(&self, branch: &str) -> Upstream {
        let range = format!("{branch}@{{upstream}}...{branch}");
        let count = GitCommand::read(["rev-list", "--left-right", "--count", &range, "--"]);
        let Ok(out) = self.run(count) else {
            return Upstream::None;
        };
        let mut sides = out.split_whitespace().map(|n| n != "0");
        match (sides.next(), sides.next()) {
            (Some(false), Some(false)) => Upstream::Same,
            (Some(false), Some(true)) => Upstream::Ahead,
            (Some(true), Some(false)) => Upstream::Behind,
            _ => Upstream::Diverged,
        }
    }

    fn describe(
        &self,
        name: &str,
        parent: &str,
        elsewhere: &BTreeMap<String, String>,
    ) -> Option<StackBranch> {
        let head = self.tip(name)?;
        let range = format!("{parent}..{name}");
        let commits = self
            .run(GitCommand::read(["rev-list", "--count", &range, "--"]))
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(0);
        Some(StackBranch {
            name: name.to_owned(),
            parent: parent.to_owned(),
            head,
            commits,
            needs_restack: self.tip(parent).is_some() && !self.contains(parent, name),
            upstream: self.upstream(name),
            elsewhere: elsewhere.get(name).cloned(),
        })
    }

    /// The branches other working trees have checked out, with their folders.
    fn elsewhere(&self) -> BTreeMap<String, String> {
        let here = self
            .run(GitCommand::read(["rev-parse", "--show-toplevel"]))
            .unwrap_or_default();
        let trees = list_worktrees(self.runner, self.cwd, self.cancel).unwrap_or_default();
        trees
            .into_iter()
            .filter(|t| t.path != here)
            .filter_map(|t| Some((t.branch?, t.path)))
            .collect()
    }

    /// Every stack of the repository, one per trunk.
    pub fn list(&self) -> Result<Vec<Stack>, StackError> {
        let mut kept = self.kept()?;
        kept.retain(|name, _| self.tip(name).is_some());
        let elsewhere = self.elsewhere();
        let trunks: BTreeSet<&str> = kept
            .values()
            .map(|k| k.parent.as_str())
            .filter(|p| !kept.contains_key(*p))
            .collect();
        let mut stacks = Vec::new();
        for trunk in trunks {
            let mut branches = Vec::new();
            // Depth first, so each branch comes after its parent and a chain stays together.
            let mut open = vec![trunk.to_owned()];
            while let Some(parent) = open.pop() {
                if parent != trunk {
                    let below = &kept[&parent].parent;
                    branches.extend(self.describe(&parent, below, &elsewhere));
                }
                let children = kept.iter().rev().filter(|(_, k)| k.parent == parent);
                open.extend(children.map(|(name, _)| name.clone()));
            }
            stacks.push(Stack {
                trunk: trunk.to_owned(),
                branches,
            });
        }
        Ok(stacks)
    }

    /// The stack `branch` is in, as a member or as its trunk.
    pub fn stack_of(&self, branch: &str) -> Result<Stack, StackError> {
        self.list()?
            .into_iter()
            .find(|s| s.trunk == branch || s.branches.iter().any(|b| b.name == branch))
            .ok_or_else(|| StackError::NotStacked(branch.to_owned()))
    }

    fn remember(&self, branch: &str, parent: &str, tip: &str) -> Result<(), GitError> {
        self.run(GitCommand::write(["config", &parent_key(branch), parent]))?;
        self.run(GitCommand::write(["config", &tip_key(branch), tip]))?;
        Ok(())
    }

    /// A new branch on top of the current one, checked out.
    pub fn create(&self, name: &str) -> Result<(), StackError> {
        let parent = self.current().ok_or(StackError::Detached)?;
        let tip = self
            .tip(&parent)
            .ok_or_else(|| StackError::Unknown(parent.clone()))?;
        self.run(GitCommand::write(["switch", "-c", plain(name)?]))?;
        self.remember(name, &parent, &tip)?;
        Ok(())
    }

    /// Sets or, with `None`, forgets `branch`'s parent. The commits are not moved: that is a restack.
    pub fn set_parent(&self, branch: &str, parent: Option<&str>) -> Result<(), StackError> {
        let branch = plain(branch)?;
        if self.tip(branch).is_none() {
            return Err(StackError::Unknown(branch.to_owned()));
        }
        let kept = self.kept()?;
        let Some(parent) = parent else {
            if kept.contains_key(branch) {
                self.run(GitCommand::write([
                    "config",
                    "--unset",
                    &parent_key(branch),
                ]))?;
                let tip = GitCommand::write(["config", "--unset", &tip_key(branch)]);
                self.run(tip.allowing_exit(5))?;
            }
            return Ok(());
        };
        let parent = plain(parent)?;
        if self.tip(parent).is_none() {
            return Err(StackError::Unknown(parent.to_owned()));
        }
        let mut below = Some(parent.to_owned());
        let mut seen = BTreeSet::new();
        while let Some(name) = below {
            if name == branch {
                return Err(StackError::Cycle(parent.to_owned(), branch.to_owned()));
            }
            if !seen.insert(name.clone()) {
                break;
            }
            below = kept.get(&name).map(|k| k.parent.clone());
        }
        // A tip already recorded still marks where this branch's own commits start.
        let tip = match kept.get(branch).filter(|k| self.contains(&k.tip, branch)) {
            Some(k) => k.tip.clone(),
            None => self.run(GitCommand::read(["merge-base", parent, branch]))?,
        };
        self.remember(branch, parent, &tip)?;
        Ok(())
    }

    fn switch(&self, branch: &str) -> Result<(), GitError> {
        self.run(GitCommand::write(["switch", "--quiet", branch]))?;
        Ok(())
    }

    fn clean(&self) -> Result<(), StackError> {
        let status = GitCommand::read(["status", "--porcelain", "--untracked-files=no"]);
        if detect_operation(self.git_dir).is_some_and(|o| o != Operation::Bisect) {
            return Err(IntegrateError::Busy.into());
        }
        if !self.run(status)?.is_empty() {
            return Err(IntegrateError::DirtyWorktree.into());
        }
        Ok(())
    }

    /// Puts every branch of the stack on its parent's tip, lowest first. Only a branch's own commits (those
    /// above the recorded parent tip) are replayed, so a parent that was amended or squash-merged leaves none of
    /// its old commits behind.
    pub fn restack(&self, branch: &str) -> Result<Restacked, StackError> {
        self.clean()?;
        let stack = self.stack_of(branch)?;
        let start = self.current();
        let kept = self.kept()?;
        let mut moved = Vec::new();
        let mut skipped: Vec<String> = Vec::new();
        for b in &stack.branches {
            let Some(parent_tip) = self.tip(&b.parent) else {
                continue;
            };
            let recorded = kept.get(&b.name).map(|k| k.tip.clone()).unwrap_or_default();
            if self.contains(&b.parent, &b.name) {
                if recorded != parent_tip {
                    self.remember(&b.name, &b.parent, &parent_tip)?;
                }
                continue;
            }
            if b.elsewhere.is_some() || skipped.contains(&b.parent) {
                skipped.push(b.name.clone());
                continue;
            }
            let from = if !recorded.is_empty() && self.contains(&recorded, &b.name) {
                recorded
            } else {
                self.run(GitCommand::read(["merge-base", &b.parent, &b.name]))?
            };
            let rebase = GitCommand::write(["rebase", "--onto", &parent_tip, &from, &b.name]);
            if let Err(error) = self.runner.run(&rebase, self.cwd, self.cancel) {
                if detect_operation(self.git_dir) == Some(Operation::Rebase) {
                    return Ok(Restacked::Conflicts {
                        branch: b.name.clone(),
                    });
                }
                return Err(error.into());
            }
            self.remember(&b.name, &b.parent, &parent_tip)?;
            moved.push(b.name.clone());
        }
        if let Some(start) = start.filter(|s| self.current().as_ref() != Some(s)) {
            self.switch(&start)?;
        }
        Ok(Restacked::Done { moved, skipped })
    }

    /// The remote a branch pushes to and pulls from.
    pub fn remote_of(&self, branch: &str) -> String {
        let key = format!("branch.{branch}.remote");
        self.run(GitCommand::read(["config", "--get", &key]))
            .ok()
            .filter(|r| !r.is_empty() && r != ".")
            .unwrap_or_else(|| "origin".to_owned())
    }

    /// Whether the upstream's tip was once this branch's: then it is an older state of ours, not someone's push.
    fn seen(&self, branch: &str, commit: &str) -> bool {
        let log = GitCommand::read(["reflog", "show", "--format=%H", branch, "--"]);
        self.run(log)
            .is_ok_and(|out| out.lines().any(|line| line == commit))
    }

    /// Fetches, brings the trunk and branches that only fell behind up to date, then restacks.
    pub fn sync(&self, branch: &str) -> Result<Restacked, StackError> {
        self.clean()?;
        let stack = self.stack_of(branch)?;
        let trunk = stack.trunk.clone();
        let remote = self.remote_of(&trunk);
        let fetch = GitCommand::write(["fetch", "--prune", plain(&remote)?]);
        self.runner
            .run(&fetch, self.cwd, self.cancel)
            .map_err(SyncError::from_git)?;
        let names = std::iter::once(&trunk).chain(stack.branches.iter().map(|b| &b.name));
        let mut behind = Vec::new();
        let mut diverged = Vec::new();
        for name in names {
            match self.upstream(name) {
                Upstream::Behind => behind.push(name.clone()),
                Upstream::Diverged => {
                    let upstream = format!("{name}@{{upstream}}");
                    let theirs = self.run(GitCommand::read(["rev-parse", &upstream]))?;
                    if !self.seen(name, &theirs) {
                        diverged.push(name.clone());
                    }
                }
                _ => {}
            }
        }
        if !diverged.is_empty() {
            return Ok(Restacked::Diverged { branches: diverged });
        }
        let elsewhere = self.elsewhere();
        for name in behind {
            let upstream = format!("{name}@{{upstream}}");
            if self.current().as_ref() == Some(&name) {
                self.run(GitCommand::write([
                    "merge",
                    "--ff-only",
                    "--quiet",
                    &upstream,
                ]))?;
            } else if !elsewhere.contains_key(&name) {
                let to = self.run(GitCommand::read(["rev-parse", &upstream]))?;
                let name = format!("refs/heads/{name}");
                self.run(GitCommand::write(["update-ref", &name, &to]))?;
            }
        }
        self.restack(branch)
    }

    /// Pushes every branch of the stack that has something to push; a rewritten one only with a lease.
    pub fn push(&self, branch: &str) -> Result<Vec<String>, StackError> {
        let mut pushed = Vec::new();
        for b in self.stack_of(branch)?.branches {
            if matches!(b.upstream, Upstream::Same | Upstream::Behind) {
                continue;
            }
            let mut request = PushRequest::branch(self.remote_of(&b.name));
            request.target = PushTarget::Branch(Some(b.name.clone()));
            request.set_upstream = b.upstream == Upstream::None;
            request.force_with_lease = b.upstream == Upstream::Diverged;
            push(self.runner, self.cwd, &request, self.cancel, None)?;
            pushed.push(b.name);
        }
        Ok(pushed)
    }

    /// Takes a merged branch out of its stack and deletes it: what was on it now sits on its parent, and a
    /// restack drops its commits from them.
    pub fn remove_merged(&self, branch: &str) -> Result<(), StackError> {
        let kept = self.kept()?;
        let parent = kept
            .get(branch)
            .map(|k| k.parent.clone())
            .ok_or_else(|| StackError::NotStacked(branch.to_owned()))?;
        if self.current().as_deref() == Some(branch) {
            self.clean()?;
            self.switch(&parent)?;
        }
        for (child, k) in kept.iter().filter(|(_, k)| k.parent == branch) {
            self.remember(child, &parent, &k.tip)?;
        }
        // Git drops the branch's config section with it.
        self.run(GitCommand::write(["branch", "-D", plain(branch)?]))?;
        Ok(())
    }
}
