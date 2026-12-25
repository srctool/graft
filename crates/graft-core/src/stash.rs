// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Plain `git stash`, compatible with the command line (Stash). A stash is named by its commit, never by
//! `stash@{n}`: the number moves whenever another one is made, here or in a terminal.
//!
//! What is dropped or cleared is first copied to `refs/graft/backup/<time>-<hash>/stash`, so it can be had
//! back for [`KEEP_SECONDS`].
//!
//! Everything but `list`, `files` and `dropped` changes the repository: the caller holds the write queue.

use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::diff::{read_diff, DiffError, DiffOptions, DiffTarget};
use crate::git::{CancelToken, GitCommand, GitError, GitRunner};
use crate::stage::{apply_selection, Direction, Selection, StageError};
use crate::text::GitPath;

/// How long a dropped stash can be restored: 30 days.
pub const KEEP_SECONDS: u64 = 30 * 24 * 60 * 60;

#[derive(Debug, thiserror::Error)]
pub enum StashError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Diff(#[from] DiffError),
    #[error(transparent)]
    Stage(#[from] StageError),
    #[error("that stash is no longer there")]
    Gone,
    #[error("there is nothing to stash")]
    Nothing,
    #[error("your local changes would be overwritten")]
    DirtyWorktree,
    #[error("{0} is not a valid name")]
    Name(String),
    #[error("there is no commit to stash against yet")]
    NoCommit,
    #[error("could not prepare the stash: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stash {
    pub id: String,
    /// The commit it was made on.
    pub base: String,
    /// Unix seconds.
    pub time: u64,
    /// The message as git wrote it, such as `On main: half a fix`.
    pub message: String,
    /// The branch it was made on, when the message says so.
    pub branch: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct PushOptions {
    pub message: Option<String>,
    pub include_untracked: bool,
    /// Leave what is staged in the index and the working tree.
    pub keep_index: bool,
    /// Only these files; empty takes everything.
    pub paths: Vec<GitPath>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applied {
    Done,
    /// Files are in conflict; the stash is kept.
    Conflicts,
}

/// One file of a stash and the commit whose diff shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StashFile {
    pub path: GitPath,
    /// Git's status letter; `?` for a file that was untracked.
    pub status: char,
    pub commit: String,
}

pub struct Stashes<'a> {
    pub runner: &'a GitRunner,
    pub cwd: &'a Path,
    pub git_dir: &'a Path,
    pub cancel: &'a CancelToken,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn branch_of(message: &str) -> Option<String> {
    let rest = message
        .strip_prefix("On ")
        .or_else(|| message.strip_prefix("WIP on "))?;
    let (branch, _) = rest.split_once(':')?;
    (branch != "(no branch)").then(|| branch.to_owned())
}

fn literal(path: &GitPath) -> OsString {
    let mut spec = OsString::from(":(literal)");
    spec.push(path.to_os_string());
    spec
}

impl Stashes<'_> {
    fn read(&self, args: &[&str]) -> Result<String, GitError> {
        let command = GitCommand::read(args.iter().copied());
        let out = self.runner.run(&command, self.cwd, self.cancel)?;
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn write(&self, args: Vec<OsString>) -> Result<String, GitError> {
        let out = self
            .runner
            .run(&GitCommand::write(args), self.cwd, self.cancel)?;
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Newest first.
    pub fn list(&self) -> Result<Vec<Stash>, StashError> {
        let out = self.read(&["stash", "list", "-z", "--format=%H%x00%P%x00%ct%x00%gs"])?;
        let fields: Vec<&str> = out.split('\0').collect();
        Ok(fields
            .chunks_exact(4)
            .map(|f| Stash {
                id: f[0].trim_start().to_owned(),
                base: f[1].split(' ').next().unwrap_or_default().to_owned(),
                time: f[2].parse().unwrap_or_default(),
                message: f[3].to_owned(),
                branch: branch_of(f[3]),
            })
            .collect())
    }

    fn top(&self) -> Option<String> {
        self.read(&["rev-parse", "--verify", "-q", "refs/stash"])
            .ok()
            .map(|s| s.trim().to_owned())
    }

    /// `stash@{n}` of the stash `id` now, and the stash.
    fn find(&self, id: &str) -> Result<(String, Stash), StashError> {
        let list = self.list()?;
        let at = list
            .iter()
            .position(|s| s.id == id)
            .ok_or(StashError::Gone)?;
        Ok((format!("stash@{{{at}}}"), list[at].clone()))
    }

    pub fn push(&self, options: &PushOptions) -> Result<(), StashError> {
        let mut args: Vec<OsString> = vec!["stash".into(), "push".into()];
        if options.include_untracked {
            args.push("--include-untracked".into());
        }
        if options.keep_index {
            args.push("--keep-index".into());
        }
        if let Some(message) = options.message.as_deref().filter(|m| !m.trim().is_empty()) {
            args.extend(["-m".into(), message.into()]);
        }
        args.push("--".into());
        args.extend(options.paths.iter().map(literal));
        self.made(args)
    }

    /// Runs a command that should leave a new stash on top.
    fn made(&self, args: Vec<OsString>) -> Result<(), StashError> {
        let before = self.top();
        self.write(args)?;
        if self.top() == before {
            return Err(StashError::Nothing);
        }
        Ok(())
    }

    /// Stashes hunks or lines of unstaged files (`None` takes a whole file). The patch is staged into a
    /// copy of the index made from `HEAD`, so what is really staged stays as it is.
    pub fn push_selection(
        &self,
        items: &[(GitPath, Option<Selection>)],
        context: u32,
        message: Option<&str>,
    ) -> Result<(), StashError> {
        if self.read(&["rev-parse", "--verify", "-q", "HEAD"]).is_err() {
            return Err(StashError::NoCommit);
        }
        let index = self.git_dir.join("graft-stash-index");
        let temporary = self.runner.clone().with_env("GIT_INDEX_FILE", &index);
        let with = Stashes {
            runner: &temporary,
            ..*self
        };
        let result = (|| {
            with.write(vec!["read-tree".into(), "HEAD".into()])?;
            for (path, selection) in items {
                let Some(selection) = selection else {
                    with.write(vec!["add".into(), "-A".into(), "--".into(), literal(path)])?;
                    continue;
                };
                // Read against the real index: the ids the view holds come from there.
                let options = DiffOptions {
                    context_lines: context,
                    ..DiffOptions::default()
                };
                let diff = read_diff(
                    self.runner,
                    self.cwd,
                    &DiffTarget::Unstaged,
                    options,
                    std::slice::from_ref(path),
                    self.cancel,
                )?;
                let file = diff
                    .files
                    .iter()
                    .find(|f| f.file.path == *path)
                    .ok_or(StashError::Nothing)?;
                apply_selection(
                    &temporary,
                    self.cwd,
                    file,
                    selection,
                    Direction::Stage,
                    self.cancel,
                )?;
            }
            let mut args: Vec<OsString> = vec!["stash".into(), "push".into(), "--staged".into()];
            if let Some(message) = message.filter(|m| !m.trim().is_empty()) {
                args.extend(["-m".into(), message.into()]);
            }
            with.made(args)
        })();
        let _ = fs::remove_file(&index);
        result
    }

    /// Puts a stash back; `pop` then drops it, unless it conflicts.
    pub fn apply(&self, id: &str, pop: bool, index: bool) -> Result<Applied, StashError> {
        let (name, _) = self.find(id)?;
        let mut args: Vec<OsString> = vec!["stash".into(), "apply".into()];
        if index {
            args.push("--index".into());
        }
        args.push(name.into());
        match self.write(args) {
            Ok(_) => {
                if pop {
                    self.drop(id)?;
                }
                Ok(Applied::Done)
            }
            Err(error @ GitError::Failed { .. }) => {
                if !self.read(&["ls-files", "-u"])?.is_empty() {
                    return Ok(Applied::Conflicts);
                }
                let text = error.to_string();
                if ["would be overwritten", "already exists, no checkout"]
                    .iter()
                    .any(|m| text.contains(m))
                {
                    return Err(StashError::DirtyWorktree);
                }
                Err(error.into())
            }
            Err(error) => Err(error.into()),
        }
    }

    fn keep(&self, id: &str) -> Result<(), StashError> {
        let name = format!("refs/graft/backup/{}-{id}/stash", now());
        self.write(vec!["update-ref".into(), name.into(), id.into()])?;
        self.prune()
    }

    pub fn drop(&self, id: &str) -> Result<(), StashError> {
        let (name, _) = self.find(id)?;
        self.keep(id)?;
        self.write(vec!["stash".into(), "drop".into(), name.into()])?;
        Ok(())
    }

    pub fn clear(&self) -> Result<(), StashError> {
        for stash in self.list()? {
            self.keep(&stash.id)?;
        }
        self.write(vec!["stash".into(), "clear".into()])?;
        Ok(())
    }

    pub fn branch(&self, id: &str, branch: &str) -> Result<(), StashError> {
        if branch.starts_with('-')
            || self
                .read(&["check-ref-format", "--branch", branch])
                .is_err()
        {
            return Err(StashError::Name(branch.to_owned()));
        }
        let (name, _) = self.find(id)?;
        self.write(vec![
            "stash".into(),
            "branch".into(),
            branch.into(),
            name.into(),
        ])?;
        Ok(())
    }

    /// Gives a stash a new message. It moves to the top, as dropping and storing it does.
    pub fn rename(&self, id: &str, message: &str) -> Result<(), StashError> {
        if message.trim().is_empty() {
            return Err(StashError::Name("an empty message".to_owned()));
        }
        let (name, stash) = self.find(id)?;
        let message = match &stash.branch {
            Some(branch) => format!("On {branch}: {message}"),
            None => message.to_owned(),
        };
        self.keep(id)?;
        self.write(vec!["stash".into(), "drop".into(), name.into()])?;
        self.store(id, &message)?;
        self.forget(id)
    }

    fn store(&self, id: &str, message: &str) -> Result<(), StashError> {
        self.write(vec![
            "stash".into(),
            "store".into(),
            "-m".into(),
            message.into(),
            id.into(),
        ])?;
        Ok(())
    }

    /// The backups as `(ref, stash id, time dropped)`.
    fn backups(&self) -> Result<Vec<(String, String, u64)>, StashError> {
        let out = self.read(&[
            "for-each-ref",
            "--format=%(refname)%00%(objectname)",
            "refs/graft/backup",
        ])?;
        Ok(out
            .lines()
            .filter_map(|line| {
                let (name, id) = line.split_once('\0')?;
                let folder = name
                    .strip_prefix("refs/graft/backup/")?
                    .strip_suffix("/stash")?;
                let time = folder.split_once('-')?.0.parse().ok()?;
                Some((name.to_owned(), id.to_owned(), time))
            })
            .collect())
    }

    fn forget(&self, id: &str) -> Result<(), StashError> {
        for (name, kept, _) in self.backups()? {
            if kept == id {
                self.write(vec!["update-ref".into(), "-d".into(), name.into()])?;
            }
        }
        Ok(())
    }

    /// The stashes that were dropped in the last 30 days, newest first.
    pub fn dropped(&self) -> Result<Vec<Stash>, StashError> {
        let listed = self.list()?;
        let mut kept = self.backups()?;
        kept.retain(|(_, id, time)| {
            now().saturating_sub(*time) <= KEEP_SECONDS && !listed.iter().any(|s| s.id == *id)
        });
        kept.sort_by_key(|k| std::cmp::Reverse(k.2));
        kept.dedup_by(|a, b| a.1 == b.1);
        kept.into_iter()
            .map(|(_, id, _)| {
                let out = self.read(&["show", "-s", "--format=%P%x00%ct%x00%s", &id])?;
                let mut f = out.trim_end().split('\0');
                let mut next = || f.next().unwrap_or_default().to_owned();
                let (parents, time, message) = (next(), next(), next());
                Ok(Stash {
                    base: parents.split(' ').next().unwrap_or_default().to_owned(),
                    time: time.parse().unwrap_or_default(),
                    branch: branch_of(&message),
                    message,
                    id,
                })
            })
            .collect()
    }

    pub fn restore(&self, id: &str) -> Result<(), StashError> {
        let stash = self
            .dropped()?
            .into_iter()
            .find(|s| s.id == id)
            .ok_or(StashError::Gone)?;
        self.store(id, &stash.message)?;
        self.forget(id)
    }

    /// Deletes backups older than [`KEEP_SECONDS`].
    pub fn prune(&self) -> Result<(), StashError> {
        for (name, _, time) in self.backups()? {
            if now().saturating_sub(time) > KEEP_SECONDS {
                self.write(vec!["update-ref".into(), "-d".into(), name.into()])?;
            }
        }
        Ok(())
    }

    /// What a stash holds: the tracked changes against its base, then the untracked files.
    pub fn files(&self, id: &str) -> Result<Vec<StashFile>, StashError> {
        if id.len() < 7 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(StashError::Gone);
        }
        let run = |args: &[&str]| {
            let command = GitCommand::read(args.iter().copied());
            self.runner.run(&command, self.cwd, self.cancel)
        };
        let changed = run(&[
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--name-status",
            &format!("{id}^1"),
            id,
            "--",
        ])?
        .stdout;
        let mut files = Vec::new();
        let mut parts = changed.split(|b| *b == 0).filter(|p| !p.is_empty());
        while let (Some(status), Some(path)) = (parts.next(), parts.next()) {
            files.push(StashFile {
                path: GitPath::from_bytes(path),
                status: status.first().map_or('M', |b| *b as char),
                commit: id.to_owned(),
            });
        }
        let third = format!("{id}^3");
        if let Ok(untracked) = self.read(&["rev-parse", "--verify", "-q", &third]) {
            let commit = untracked.trim().to_owned();
            let out = run(&["ls-tree", "-r", "-z", "--name-only", &commit])?.stdout;
            files.extend(
                out.split(|b| *b == 0)
                    .filter(|p| !p.is_empty())
                    .map(|path| StashFile {
                        path: GitPath::from_bytes(path),
                        status: '?',
                        commit: commit.clone(),
                    }),
            );
        }
        Ok(files)
    }
}
