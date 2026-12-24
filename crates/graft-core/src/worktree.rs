// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The repository's working trees (Worktrees): what `git worktree list --porcelain -z` says, and which of them a
//! folder belongs to. Listing only; creating, removing and the rest come with the worktrees milestone.

use std::path::Path;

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
