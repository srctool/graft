// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Rewriting all of history with `git filter-repo`, always after every ref is copied to
//! `refs/graft/backup/<time>/` (History Rewriting, ADR-18). Only branches and tags are rewritten, so the
//! backups, the remote-tracking refs and the stash keep the old commits.

use std::path::{Path, PathBuf};

use crate::git::{CancelToken, GitCommand, GitError, GitRunner};

const BACKUPS: &str = "refs/graft/backup/";

#[derive(Debug, thiserror::Error)]
pub enum RewriteError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error("{0}")]
    Invalid(String),
    #[error("git filter-repo is not installed")]
    NotInstalled,
    #[error("commit, stash or shelve your changes first: a rewrite replaces the files you have")]
    Dirty,
    #[error("finish or abort what is in progress first")]
    Busy,
    #[error("remove the other worktrees first: a rewrite would move their branches under them")]
    Worktrees,
    #[error("there is no such backup")]
    NoBackup,
    #[error("could not write: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    /// Every commit by `from` becomes one by `name <email>`.
    Author {
        from: String,
        name: String,
        email: String,
    },
    /// A file or folder, gone from every commit.
    RemovePath {
        path: String,
    },
    /// One expression a line: `old==>new`, or `old` alone for `***REMOVED***`.
    ReplaceText {
        text: String,
    },
    StripLarge {
        size: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backup {
    pub id: String,
    pub refs: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    /// Commits the change touches first; `None` when git cannot tell without doing it.
    pub commits: Option<usize>,
    /// Branches with an upstream: they need a force push afterwards.
    pub pushed: Vec<String>,
}

fn refuse(text: &str) -> RewriteError {
    RewriteError::Invalid(text.to_owned())
}

/// A path inside the repository, as filter-repo and `rev-list` take it.
fn check_path(path: &str) -> Result<(), RewriteError> {
    let bad = path.trim().is_empty()
        || path.contains(['\0', '\n'])
        || path.starts_with('/')
        || path.split('/').any(|part| part == "..");
    if bad {
        return Err(refuse("give a path inside the repository"));
    }
    Ok(())
}

impl Operation {
    fn check(&self) -> Result<(), RewriteError> {
        match self {
            Operation::Author { from, name, email } => {
                let ok = [from, name, email]
                    .iter()
                    .all(|v| !v.trim().is_empty() && !v.contains(['<', '>', '\n', '\0']));
                if ok {
                    Ok(())
                } else {
                    Err(refuse("give the old email, and the new name and email"))
                }
            }
            Operation::RemovePath { path } => check_path(path),
            Operation::ReplaceText { text } => {
                if text.trim().is_empty() {
                    Err(refuse("give the text to replace"))
                } else {
                    Ok(())
                }
            }
            Operation::StripLarge { size } => {
                let digits = size.strip_suffix(['K', 'M', 'G']).unwrap_or(size);
                if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                    Ok(())
                } else {
                    Err(refuse("give a size such as 500K or 10M"))
                }
            }
        }
    }

    /// filter-repo's own arguments; `file` holds what is too long or too secret for a command line.
    fn args(&self, file: &Path) -> Vec<String> {
        let file = file.to_string_lossy();
        match self {
            Operation::Author { .. } => vec![format!("--mailmap={file}")],
            Operation::RemovePath { path } => {
                vec!["--invert-paths".to_owned(), format!("--path={path}")]
            }
            Operation::ReplaceText { .. } => vec![format!("--replace-text={file}")],
            Operation::StripLarge { size } => vec![format!("--strip-blobs-bigger-than={size}")],
        }
    }

    fn file_content(&self) -> Option<String> {
        match self {
            Operation::Author { from, name, email } => Some(format!("{name} <{email}> <{from}>\n")),
            Operation::ReplaceText { text } => Some(format!("{}\n", text.trim_end())),
            _ => None,
        }
    }
}

pub struct Rewrite<'a> {
    pub runner: &'a GitRunner,
    pub cwd: &'a Path,
    pub git_dir: &'a Path,
    pub cancel: &'a CancelToken,
}

impl Rewrite<'_> {
    fn out(&self, command: GitCommand) -> Result<String, GitError> {
        let out = self.runner.run(&command, self.cwd, self.cancel)?.stdout;
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    fn read<const N: usize>(&self, args: [&str; N]) -> Result<String, GitError> {
        self.out(GitCommand::read(args))
    }

    pub fn installed(&self) -> bool {
        self.read(["filter-repo", "--version"]).is_ok()
    }

    /// `(name, id)` of the refs matching `pattern`.
    fn refs(&self, patterns: &[&str]) -> Result<Vec<(String, String)>, RewriteError> {
        let mut args = vec!["for-each-ref", "--format=%(refname)%00%(objectname)"];
        args.extend(patterns);
        Ok(self
            .out(GitCommand::read(args))?
            .lines()
            .filter_map(|line| line.split_once('\0'))
            .map(|(name, id)| (name.to_owned(), id.to_owned()))
            .collect())
    }

    fn ready(&self) -> Result<(), RewriteError> {
        const PENDING: [&str; 6] = [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "BISECT_LOG",
            "rebase-merge",
            "rebase-apply",
        ];
        if PENDING.iter().any(|p| self.git_dir.join(p).exists()) {
            return Err(RewriteError::Busy);
        }
        if !self
            .read(["status", "--porcelain", "--untracked-files=no"])?
            .is_empty()
        {
            return Err(RewriteError::Dirty);
        }
        let worktrees = self.read(["worktree", "list", "--porcelain"])?;
        if worktrees
            .lines()
            .filter(|l| l.starts_with("worktree "))
            .count()
            > 1
        {
            return Err(RewriteError::Worktrees);
        }
        Ok(())
    }

    pub fn backups(&self) -> Result<Vec<Backup>, RewriteError> {
        let mut found: Vec<Backup> = Vec::new();
        for (name, _) in self.refs(&[BACKUPS])? {
            let Some(id) = name.strip_prefix(BACKUPS).and_then(|r| r.split('/').next()) else {
                continue;
            };
            match found.last_mut() {
                Some(last) if last.id == id => last.refs += 1,
                _ => found.push(Backup {
                    id: id.to_owned(),
                    refs: 1,
                }),
            }
        }
        found.reverse();
        Ok(found)
    }

    /// Copies every ref that is not Graft's under `refs/graft/backup/<time>/`.
    pub fn backup(&self, time: u64) -> Result<String, RewriteError> {
        let taken = self.backups()?;
        let mut id = time.to_string();
        let mut at = 1;
        while taken.iter().any(|b| b.id == id) {
            at += 1;
            id = format!("{time}-{at}");
        }
        let mut input = String::new();
        for (name, oid) in self.refs(&["refs/"])? {
            if let Some(rest) = name.strip_prefix("refs/") {
                if !rest.starts_with("graft/") {
                    input.push_str(&format!("create {BACKUPS}{id}/{rest} {oid}\n"));
                }
            }
        }
        if input.is_empty() {
            return Err(refuse("there is nothing to back up yet"));
        }
        self.out(GitCommand::write(["update-ref", "--stdin"]).with_input(input))?;
        Ok(id)
    }

    fn backup_refs(&self, id: &str) -> Result<Vec<(String, String)>, RewriteError> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
            return Err(RewriteError::NoBackup);
        }
        let refs = self.refs(&[&format!("{BACKUPS}{id}/")])?;
        if refs.is_empty() {
            return Err(RewriteError::NoBackup);
        }
        Ok(refs)
    }

    fn head_branch(&self) -> Option<String> {
        self.read(["symbolic-ref", "-q", "HEAD"])
            .ok()
            .map(|b| b.trim().to_owned())
    }

    /// Puts every ref of a backup back. Refs made since stay.
    pub fn restore(&self, id: &str) -> Result<(), RewriteError> {
        self.ready()?;
        let refs = self.backup_refs(id)?;
        let current = self.head_branch();
        let mut input = String::new();
        for (name, oid) in &refs {
            let target = format!("refs/{}", &name[BACKUPS.len() + id.len() + 1..]);
            // The checked-out branch moves with its files, and never over one git does not track.
            if current.as_deref() == Some(target.as_str()) {
                self.out(GitCommand::write(["reset", "-q", "--keep", oid]))?;
            } else if !target.starts_with("refs/remotes/") || !target.ends_with("/HEAD") {
                input.push_str(&format!("update {target} {oid}\n"));
            }
        }
        if !input.is_empty() {
            self.out(GitCommand::write(["update-ref", "--stdin"]).with_input(input))?;
        }
        Ok(())
    }

    /// Deletes a backup: the old commits can then be collected.
    pub fn forget(&self, id: &str) -> Result<(), RewriteError> {
        let input: String = self
            .backup_refs(id)?
            .iter()
            .map(|(name, _)| format!("delete {name}\n"))
            .collect();
        self.out(GitCommand::write(["update-ref", "--stdin"]).with_input(input))?;
        Ok(())
    }

    pub fn preview(&self, operation: &Operation) -> Result<Preview, RewriteError> {
        operation.check()?;
        let count = |args: &[&str]| -> Result<usize, RewriteError> {
            let mut all = vec!["rev-list", "--count", "--branches", "--tags"];
            all.extend(args);
            let out = self.out(GitCommand::read(all))?;
            Ok(out.trim().parse().unwrap_or(0))
        };
        let commits = match operation {
            Operation::Author { from, .. } => Some(count(&[
                "--fixed-strings",
                "--regexp-ignore-case",
                &format!("--author=<{from}>"),
            ])?),
            Operation::RemovePath { path } => Some(count(&["--", path])?),
            _ => None,
        };
        let pushed = self
            .read([
                "for-each-ref",
                "--format=%(refname:short)%00%(upstream)",
                "refs/heads/",
            ])?
            .lines()
            .filter_map(|line| line.split_once('\0'))
            .filter(|(_, upstream)| !upstream.is_empty())
            .map(|(name, _)| name.to_owned())
            .collect();
        Ok(Preview { commits, pushed })
    }

    /// Backs every ref up, then rewrites the branches and tags. Answers with the backup's id.
    pub fn run(&self, operation: &Operation, time: u64) -> Result<String, RewriteError> {
        operation.check()?;
        if !self.installed() {
            return Err(RewriteError::NotInstalled);
        }
        self.ready()?;
        let id = self.backup(time)?;
        let refs: Vec<String> = self
            .refs(&["refs/heads/", "refs/tags/"])?
            .into_iter()
            .map(|r| r.0)
            .collect();
        let head = self.read(["rev-parse", "HEAD"])?.trim().to_owned();
        let file: PathBuf = self.git_dir.join("graft-rewrite-input");
        if let Some(content) = operation.file_content() {
            std::fs::write(&file, content)?;
        }
        let mut args = vec!["filter-repo".to_owned()];
        args.extend(operation.args(&file));
        // `--force` since this is no fresh clone, which the backup makes safe. `--refs` must be last.
        args.extend(["--force", "--replace-refs=delete-no-add", "--refs"].map(str::to_owned));
        args.extend(refs);
        let done = self.out(GitCommand::write(args));
        // It can hold the secret being removed.
        let _ = std::fs::remove_file(&file);
        done?;
        // With `--refs`, filter-repo leaves the files and the index as they were: bring them to the new HEAD.
        let new = self.read(["rev-parse", "HEAD"])?.trim().to_owned();
        if new != head {
            self.out(GitCommand::write(["read-tree", "-m", "-u", &head, &new]))?;
        }
        Ok(id)
    }

    /// A new repository at `into` holding only `folder`, with its history. This one is not changed.
    pub fn extract(&self, folder: &str, into: &Path) -> Result<(), RewriteError> {
        check_path(folder)?;
        if !self.installed() {
            return Err(RewriteError::NotInstalled);
        }
        if into.exists() {
            return Err(refuse("there is already a folder of that name"));
        }
        let clone: [std::ffi::OsString; 6] = [
            "clone".into(),
            "-q".into(),
            "--no-local".into(),
            "--".into(),
            self.cwd.into(),
            into.into(),
        ];
        self.out(GitCommand::write(clone))?;
        let filter = GitCommand::write([
            "filter-repo".to_owned(),
            format!("--subdirectory-filter={folder}"),
        ]);
        self.runner.run(&filter, into, self.cancel)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::Operation;

    #[test]
    fn filter_repo_is_given_one_argument_per_value_and_secrets_go_through_a_file() {
        let secret = Operation::ReplaceText {
            text: "hunter2==>x".to_owned(),
        };
        let args = secret.args(Path::new("input"));
        assert_eq!(args, ["--replace-text=input"]);
        assert_eq!(secret.file_content().as_deref(), Some("hunter2==>x\n"));
        let author = Operation::Author {
            from: "old@x".to_owned(),
            name: "New".to_owned(),
            email: "new@x".to_owned(),
        };
        assert_eq!(
            author.file_content().as_deref(),
            Some("New <new@x> <old@x>\n")
        );
        for bad in [
            Operation::RemovePath {
                path: "../x".to_owned(),
            },
            Operation::RemovePath {
                path: String::new(),
            },
            Operation::StripLarge {
                size: "10 M".to_owned(),
            },
        ] {
            assert!(bad.check().is_err(), "{bad:?}");
        }
    }
}
