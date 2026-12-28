// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Patches (Patches note): made from commits (`format-patch`, which keeps the author and message) or from changes
//! (`diff --binary`), and applied as commits (`am --3way`) or into the working tree (`apply`). The patch goes to
//! git on stdin, never through a file of its own.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::git::{CancelToken, GitCommand, GitError, GitRunner};
use crate::session::{detect_operation, Operation};
use crate::text::GitPath;

/// A patch larger than this is not one a person made to share.
pub const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum PatchError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error("there is nothing to put in a patch")]
    Nothing,
    #[error("that is not a patch")]
    NotAPatch,
    #[error("the patch is too large")]
    Large,
    #[error("there is no such commit")]
    Unknown,
    #[error("finish or abort the operation in progress first")]
    Busy,
    #[error("that patch does not apply here")]
    Rejected,
    #[error("could not write the temporary index: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// From `format-patch`: commits, with their authors.
    Mail,
    Diff,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchFile {
    pub path: GitPath,
    /// `None` for a binary file.
    pub added: Option<u64>,
    pub removed: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct Preview {
    pub kind: Kind,
    pub files: Vec<PatchFile>,
    /// The commits a mail patch would make, by subject.
    pub subjects: Vec<String>,
    /// Whether it applies as it is; a three-way merge may still manage when it does not.
    pub clean: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applied {
    Done,
    Conflicts,
}

pub struct Patches<'a> {
    pub runner: &'a GitRunner,
    pub cwd: &'a Path,
    pub git_dir: &'a Path,
    pub cancel: &'a CancelToken,
}

pub fn kind(patch: &[u8]) -> Option<Kind> {
    let lines = || patch.split(|b| *b == b'\n');
    let has_diff = lines().any(|l| l.starts_with(b"diff --git ") || l.starts_with(b"+++ "));
    if !has_diff {
        return None;
    }
    let first = lines().find(|l| !l.is_empty())?;
    let mail = first.starts_with(b"From ") || first.starts_with(b"From: ");
    Some(if mail { Kind::Mail } else { Kind::Diff })
}

fn checked(patch: &[u8]) -> Result<Kind, PatchError> {
    if patch.len() > MAX_BYTES {
        return Err(PatchError::Large);
    }
    kind(patch).ok_or(PatchError::NotAPatch)
}

/// A patch ends with a newline, which a paste often loses.
fn ended(patch: &[u8]) -> Vec<u8> {
    let mut patch = patch.to_vec();
    if patch.last() != Some(&b'\n') {
        patch.push(b'\n');
    }
    patch
}

impl Patches<'_> {
    fn out(&self, command: GitCommand) -> Result<Vec<u8>, GitError> {
        Ok(self.runner.run(&command, self.cwd, self.cancel)?.stdout)
    }

    fn id(&self, rev: &str) -> Result<String, PatchError> {
        let spec = format!("{rev}^{{commit}}");
        let command = GitCommand::read([
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &spec,
        ]);
        let out = self.out(command).map_err(|_| PatchError::Unknown)?;
        Ok(String::from_utf8_lossy(&out).trim().to_owned())
    }

    /// One mail per commit, in the order given (oldest first is the order they apply in).
    pub fn of_commits(&self, commits: &[String]) -> Result<Vec<u8>, PatchError> {
        let mut patch = Vec::new();
        for commit in commits {
            let id = self.id(commit)?;
            patch.extend(self.out(GitCommand::read([
                "format-patch",
                "--stdout",
                "--binary",
                "-1",
                &id,
                "--",
            ]))?);
        }
        if patch.is_empty() {
            return Err(PatchError::Nothing);
        }
        Ok(patch)
    }

    /// What `target` has that `base` doesn't: as commits, or as one diff from where they parted.
    pub fn of_range(&self, base: &str, target: &str, mails: bool) -> Result<Vec<u8>, PatchError> {
        let (base, target) = (self.id(base)?, self.id(target)?);
        let patch = if mails {
            let range = format!("{base}..{target}");
            self.out(GitCommand::read([
                "format-patch",
                "--stdout",
                "--binary",
                &range,
                "--",
            ]))?
        } else {
            let range = format!("{base}...{target}");
            self.out(GitCommand::read(["diff", "--binary", &range, "--"]))?
        };
        if patch.is_empty() {
            return Err(PatchError::Nothing);
        }
        Ok(patch)
    }

    /// The working tree's changes, new files included, against `HEAD`; only `paths` when some are given. Built in
    /// an index of its own, so the real one is left as it is.
    pub fn of_changes(&self, paths: &[GitPath]) -> Result<Vec<u8>, PatchError> {
        let index: PathBuf = self.git_dir.join("graft-patch-index");
        let runner = self.runner.clone().with_env("GIT_INDEX_FILE", &index);
        let run = |command: GitCommand| runner.run(&command, self.cwd, self.cancel);
        let result = (|| {
            let head = self.id("HEAD")?;
            run(GitCommand::write(["read-tree", &head]))?;
            let specs = paths.iter().map(|path| {
                let mut spec = OsString::from(":(literal)");
                spec.push(path.to_os_string());
                spec
            });
            let mut add: Vec<OsString> = ["add", "-A", "--"].map(OsString::from).to_vec();
            add.extend(specs);
            run(GitCommand::write(add))?;
            let diff = GitCommand::read(["diff", "--cached", "--binary", &head, "--"]);
            Ok::<_, PatchError>(run(diff)?.stdout)
        })();
        let _ = std::fs::remove_file(&index);
        let patch = result?;
        if patch.is_empty() {
            return Err(PatchError::Nothing);
        }
        Ok(patch)
    }

    pub fn preview(&self, patch: &[u8]) -> Result<Preview, PatchError> {
        let kind = checked(patch)?;
        let patch = ended(patch);
        let numbers = self
            .out(GitCommand::read(["apply", "--numstat", "-z", "-"]).with_input(patch.clone()))
            .map_err(|_| PatchError::NotAPatch)?;
        let mut files = Vec::new();
        for record in numbers.split(|b| *b == 0).filter(|r| !r.is_empty()) {
            let mut fields = record.splitn(3, |b| *b == b'\t');
            let number =
                |field: Option<&[u8]>| std::str::from_utf8(field?).ok()?.parse::<u64>().ok();
            let (added, removed) = (number(fields.next()), number(fields.next()));
            if let Some(path) = fields.next().filter(|p| !p.is_empty()) {
                files.push(PatchFile {
                    path: GitPath::from_bytes(path.to_vec()),
                    added,
                    removed,
                });
            }
        }
        let subjects = if kind == Kind::Mail {
            patch
                .split(|b| *b == b'\n')
                .filter_map(|l| l.strip_prefix(b"Subject: "))
                .map(|l| {
                    let text = String::from_utf8_lossy(l);
                    match text.strip_prefix("[PATCH").and_then(|t| t.split_once("] ")) {
                        Some((_, subject)) => subject.to_owned(),
                        None => text.into_owned(),
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        let check = GitCommand::read(["apply", "--check", "-"]).with_input(patch);
        let clean = match self.out(check) {
            Ok(_) => true,
            Err(GitError::Failed { .. }) => false,
            Err(other) => return Err(other.into()),
        };
        Ok(Preview {
            kind,
            files,
            subjects,
            clean,
        })
    }

    fn unmerged(&self) -> Result<bool, GitError> {
        let command = GitCommand::read(["diff", "--name-only", "--diff-filter=U", "-z"]);
        Ok(!self.out(command)?.is_empty())
    }

    fn idle(&self) -> Result<(), PatchError> {
        match detect_operation(self.git_dir) {
            Some(operation) if operation != Operation::Bisect => Err(PatchError::Busy),
            _ => Ok(()),
        }
    }

    /// The patch's commits on the current branch, with their authors.
    pub fn commit(&self, patch: &[u8]) -> Result<Applied, PatchError> {
        if checked(patch)? != Kind::Mail {
            return Err(PatchError::NotAPatch);
        }
        self.idle()?;
        let command = GitCommand::write(["am", "--3way"]).with_input(ended(patch));
        match self.out(command) {
            Ok(_) => Ok(Applied::Done),
            // Stopped part way: the user resolves, continues or aborts.
            Err(GitError::Failed { .. })
                if detect_operation(self.git_dir) == Some(Operation::Am) =>
            {
                Ok(Applied::Conflicts)
            }
            Err(other) => Err(other.into()),
        }
    }

    /// The patch's changes in the working tree. When it does not apply as it is, a three-way merge is tried, which
    /// stages what it merges and can leave conflicts.
    pub fn apply(&self, patch: &[u8]) -> Result<Applied, PatchError> {
        checked(patch)?;
        self.idle()?;
        let patch = ended(patch);
        let plain = GitCommand::write(["apply", "-"]).with_input(patch.clone());
        match self.out(plain) {
            Ok(_) => return Ok(Applied::Done),
            Err(GitError::Failed { .. }) => {}
            Err(other) => return Err(other.into()),
        }
        let merged = GitCommand::write(["apply", "--3way", "-"]).with_input(patch);
        match self.out(merged) {
            Ok(_) => Ok(Applied::Done),
            Err(GitError::Failed { .. }) if self.unmerged()? => Ok(Applied::Conflicts),
            Err(GitError::Failed { .. }) => Err(PatchError::Rejected),
            Err(other) => Err(other.into()),
        }
    }
}
