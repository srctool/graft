// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The repository's working trees (Worktrees): what `git worktree list --porcelain -z` says, and which of them a
//! folder belongs to, and the actions on them. A removal that would lose changes stashes them first.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::git::{CancelToken, GitCommand, GitError, GitRunner, ParseError};

/// One working tree. The first one git lists is the main one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
    /// Its folder, as git names it. A path that is not UTF-8 is shown with replacement characters.
    pub path: String,
    /// The commit checked out; `None` for the bare entry and on a branch with no commit yet.
    pub head: Option<String>,
    /// The branch, short (`main`); `None` when detached or bare.
    pub branch: Option<String>,
    pub bare: bool,
    pub detached: bool,
    /// Locked against pruning, with the reason given (empty when none).
    pub locked: Option<String>,
    /// Git would prune it, and why: usually its folder is gone.
    pub prunable: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum WorktreeError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Parse(#[from] ParseError),
    #[error("{0}")]
    Invalid(&'static str),
    #[error("there is no such working tree")]
    Unknown,
    #[error("it has changes or new files; remove it anyway to stash them first")]
    Dirty,
}

/// What a panel shows about one working tree beyond the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Standing {
    /// Changed and untracked files; `None` for a bare entry or a folder that is not there.
    pub changes: Option<usize>,
    /// Commits against the upstream; `None` without one.
    pub ahead_behind: Option<(u32, u32)>,
}

/// What a new working tree checks out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Checkout {
    /// A branch made now, at `start`.
    NewBranch {
        name: String,
        start: String,
    },
    /// A local branch, or a remote one, which gets a local branch that tracks it.
    Existing(String),
    Detached(String),
}

/// A name or revision from a request: never something git could read as an option.
pub(crate) fn plain(name: &str) -> Result<&str, WorktreeError> {
    let fine = !name.is_empty() && !name.starts_with('-') && !name.contains(['\0', '\n']);
    fine.then_some(name)
        .ok_or(WorktreeError::Invalid("not a branch or commit name"))
}

/// The actions, run from any working tree of the repository.
pub struct Worktrees<'a> {
    pub runner: &'a GitRunner,
    pub cwd: &'a Path,
    pub cancel: &'a CancelToken,
}

impl Worktrees<'_> {
    pub fn list(&self) -> Result<Vec<Worktree>, WorktreeError> {
        list_worktrees(self.runner, self.cwd, self.cancel)
    }

    fn text(&self, command: GitCommand, cwd: &Path) -> Result<String, WorktreeError> {
        let out = self.runner.run(&command, cwd, self.cancel)?;
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn changes(&self, folder: &Path) -> Result<Vec<String>, WorktreeError> {
        let status = GitCommand::read(["status", "--porcelain", "--untracked-files=all"]);
        Ok(self
            .text(status, folder)?
            .lines()
            .map(str::to_owned)
            .collect())
    }

    pub fn standing(&self, tree: &Worktree) -> Standing {
        let folder = Path::new(&tree.path);
        if tree.bare || !folder.is_dir() {
            return Standing::default();
        }
        let counts =
            GitCommand::read(["rev-list", "--left-right", "--count", "HEAD...@{upstream}"]);
        let ahead_behind = self.text(counts, folder).ok().and_then(|text| {
            let (ahead, behind) = text.trim().split_once('\t')?;
            Some((ahead.parse().ok()?, behind.parse().ok()?))
        });
        Standing {
            changes: self.changes(folder).ok().map(|c| c.len()),
            ahead_behind,
        }
    }

    /// The listed working tree at `path`, never the main one.
    fn linked(&self, path: &str) -> Result<Worktree, WorktreeError> {
        let list = self.list()?;
        match list.iter().position(|w| w.path == path) {
            Some(0) => Err(WorktreeError::Invalid("the main working tree stays")),
            Some(at) => Ok(list[at].clone()),
            None => Err(WorktreeError::Unknown),
        }
    }

    /// Where a new working tree for `branch` goes: `../<repository>.worktrees/<branch>`.
    pub fn default_path(&self, branch: &str) -> Result<PathBuf, WorktreeError> {
        let list = self.list()?;
        let main = list.first().ok_or(WorktreeError::Unknown)?;
        let main = Path::new(&main.path);
        let name = main.file_name().ok_or(WorktreeError::Unknown)?;
        let mut folder = name.to_os_string();
        folder.push(".worktrees");
        let leaf = branch.replace(['/', '\\'], "-");
        Ok(main.with_file_name(folder).join(leaf))
    }

    /// Makes a working tree and returns its folder. A mutating call, like the rest below.
    pub fn add(&self, checkout: &Checkout, path: Option<&str>) -> Result<PathBuf, WorktreeError> {
        let (branch, start) = match checkout {
            Checkout::NewBranch { name, start } => (plain(name)?, plain(start)?),
            Checkout::Existing(name) => (plain(name)?, plain(name)?),
            Checkout::Detached(at) => (plain(at)?, plain(at)?),
        };
        let folder = match path.filter(|p| !p.trim().is_empty()) {
            // A relative path is read from the main working tree's folder.
            Some(given) => {
                let list = self.list()?;
                let main = list.first().ok_or(WorktreeError::Unknown)?;
                Path::new(&main.path).join(plain(given)?)
            }
            None => self.default_path(branch)?,
        };
        let mut args: Vec<OsString> = vec!["worktree".into(), "add".into()];
        let mut remote = None;
        match checkout {
            Checkout::NewBranch { .. } => args.extend(["-b".into(), branch.into()]),
            Checkout::Detached(_) => args.push("--detach".into()),
            Checkout::Existing(_) => {
                let reference = format!("refs/remotes/{branch}");
                let probe = GitCommand::read(["show-ref", "--verify", "--quiet", &reference]);
                if self.runner.run(&probe, self.cwd, self.cancel).is_ok() {
                    let local = branch.split_once('/').map_or(branch, |(_, rest)| rest);
                    args.extend(["--track".into(), "-b".into(), local.into()]);
                    remote = Some(local);
                }
            }
        }
        args.push("--".into());
        args.push(folder.as_os_str().into());
        // A detached or new tree starts at `start`; an existing branch is checked out by its name.
        args.push(if remote.is_some() { branch } else { start }.into());
        self.text(GitCommand::write(args), self.cwd)?;
        Ok(folder)
    }

    pub fn move_to(&self, path: &str, to: &str) -> Result<(), WorktreeError> {
        let tree = self.linked(path)?;
        let target = Path::new(&tree.path).with_file_name(plain(to)?);
        let command = GitCommand::write([
            OsString::from("worktree"),
            "move".into(),
            "--".into(),
            tree.path.into(),
            target.into_os_string(),
        ]);
        self.text(command, self.cwd)?;
        Ok(())
    }

    /// Locks against pruning and removal, or unlocks with `None`.
    pub fn lock(&self, path: &str, reason: Option<&str>) -> Result<(), WorktreeError> {
        let tree = self.linked(path)?;
        let mut args = vec!["worktree".to_owned()];
        match reason {
            Some(reason) => {
                args.push("lock".into());
                if !reason.is_empty() {
                    args.push(format!("--reason={reason}"));
                }
            }
            None => args.push("unlock".into()),
        }
        args.extend(["--".to_owned(), tree.path]);
        self.text(GitCommand::write(args), self.cwd)?;
        Ok(())
    }

    /// Removes a linked working tree. With changes or new files it needs `force`, which first puts them in a
    /// stash (shared by every working tree of the repository). Ignored files go with the folder.
    pub fn remove(&self, path: &str, force: bool) -> Result<(), WorktreeError> {
        let tree = self.linked(path)?;
        if tree.locked.is_some() {
            return Err(WorktreeError::Invalid("unlock it first"));
        }
        let folder = Path::new(&tree.path);
        if folder.is_dir() && !self.changes(folder)?.is_empty() {
            if !force {
                return Err(WorktreeError::Dirty);
            }
            let message = format!(
                "worktree removed: {}",
                tree.branch.as_deref().unwrap_or("detached")
            );
            let stash = GitCommand::write(["stash", "push", "--include-untracked", "-m", &message]);
            self.text(stash, folder)?;
            // What a stash cannot hold (a submodule's own changes) stays, and so does the folder.
            if !self.changes(folder)?.is_empty() {
                return Err(WorktreeError::Invalid(
                    "some changes could not be stashed, so the folder was kept",
                ));
            }
        }
        let command = GitCommand::write(["worktree", "remove", "--", &tree.path]);
        self.text(command, self.cwd)?;
        Ok(())
    }

    /// Forgets the entries whose folders are gone.
    pub fn prune(&self) -> Result<(), WorktreeError> {
        self.text(GitCommand::write(["worktree", "prune"]), self.cwd)?;
        Ok(())
    }

    /// Mends the links after a folder was moved by hand; `path` is where it is now.
    pub fn repair(&self, path: Option<&str>) -> Result<(), WorktreeError> {
        let mut args = vec!["worktree", "repair"];
        if let Some(path) = path.filter(|p| !p.is_empty()) {
            args.extend(["--", plain(path)?]);
        }
        self.text(GitCommand::write(args), self.cwd)?;
        Ok(())
    }
}

pub fn list_command() -> GitCommand {
    GitCommand::read(["worktree", "list", "--porcelain", "-z"])
}

/// Each attribute ends in NUL, and an empty one ends a working tree's record.
pub fn parse_worktrees(stdout: &[u8]) -> Result<Vec<Worktree>, ParseError> {
    let mut list = Vec::new();
    let mut current: Option<Worktree> = None;
    for field in stdout.split(|b| *b == 0) {
        if field.is_empty() {
            list.extend(current.take());
            continue;
        }
        let text = String::from_utf8_lossy(field);
        let (key, value) = text.split_once(' ').unwrap_or((&text, ""));
        if key == "worktree" {
            list.extend(current.take());
            current = Some(Worktree {
                path: value.to_owned(),
                head: None,
                branch: None,
                bare: false,
                detached: false,
                locked: None,
                prunable: None,
            });
            continue;
        }
        let tree = current
            .as_mut()
            .ok_or_else(|| ParseError("a worktree attribute before its path".to_owned()))?;
        match key {
            // All zeros is a branch without a commit.
            "HEAD" => tree.head = value.bytes().any(|b| b != b'0').then(|| value.to_owned()),
            "branch" => {
                tree.branch = Some(
                    value
                        .strip_prefix("refs/heads/")
                        .unwrap_or(value)
                        .to_owned(),
                );
            }
            "bare" => tree.bare = true,
            "detached" => tree.detached = true,
            "locked" => tree.locked = Some(value.to_owned()),
            "prunable" => tree.prunable = Some(value.to_owned()),
            // A later git may say more about a working tree.
            _ => {}
        }
    }
    list.extend(current);
    Ok(list)
}

pub fn list_worktrees(
    runner: &GitRunner,
    cwd: &Path,
    cancel: &CancelToken,
) -> Result<Vec<Worktree>, WorktreeError> {
    let out = runner.run(&list_command(), cwd, cancel)?;
    Ok(parse_worktrees(&out.stdout)?)
}

/// Which working tree `folder` is in: the deepest one that holds it, since a linked one may sit inside the main one.
pub fn containing(list: &[Worktree], folder: &Path) -> Option<usize> {
    let folder = folder.canonicalize().ok()?;
    list.iter()
        .enumerate()
        .filter_map(|(i, w)| Some((i, Path::new(&w.path).canonicalize().ok()?)))
        .filter(|(_, path)| folder.starts_with(path))
        .max_by_key(|(_, path)| path.components().count())
        .map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_every_attribute_and_the_order() {
        let out = b"worktree /r\0HEAD 1111\0branch refs/heads/main\0\0\
                    worktree /r/.worktree/a b\0HEAD 2222\0detached\0locked on a stick\0\0\
                    worktree /gone\0HEAD 3333\0branch refs/heads/feat/x\0locked\0prunable gitdir file points to non-existent location\0\0";
        let list = parse_worktrees(out).unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].branch.as_deref(), Some("main"));
        assert_eq!(list[0].head.as_deref(), Some("1111"));
        assert_eq!(list[0].locked, None);
        assert_eq!(list[1].path, "/r/.worktree/a b");
        assert!(list[1].detached);
        assert_eq!(list[1].branch, None);
        assert_eq!(list[1].locked.as_deref(), Some("on a stick"));
        assert_eq!(list[2].branch.as_deref(), Some("feat/x"));
        assert_eq!(list[2].locked.as_deref(), Some(""));
        assert!(list[2].prunable.is_some());
    }

    #[test]
    fn a_bare_entry_and_an_unborn_branch_have_no_commit() {
        let out = b"worktree /r.git\0bare\0\0\
                    worktree /w\0HEAD 0000000000000000000000000000000000000000\0branch refs/heads/new\0\0";
        let list = parse_worktrees(out).unwrap();
        assert!(list[0].bare);
        assert_eq!(list[0].head, None);
        assert_eq!(list[1].head, None);
        assert_eq!(list[1].branch.as_deref(), Some("new"));
    }

    #[test]
    fn refuses_an_attribute_with_no_worktree() {
        assert!(parse_worktrees(b"HEAD 1111\0\0").is_err());
    }
}
