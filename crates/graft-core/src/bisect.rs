// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Bisect (Bisect note): `git bisect`, by default in a working tree of its own so the user's files and branch stay
//! where they are. What it has found is read back from git's own refs and log, so a bisect started or continued in
//! a terminal (`git bisect run`) shows the same way.

use std::path::{Path, PathBuf};

use crate::git::{CancelToken, GitCommand, GitError, GitRunner};

/// Commits of the range that `state` lists.
const MAX_RANGE: usize = 500;

#[derive(Debug, thiserror::Error)]
pub enum BisectError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error("{0}")]
    Invalid(&'static str),
    #[error("no bisect is running")]
    Idle,
    #[error("a bisect is already running")]
    Running,
    #[error("the temporary working tree could not be written: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Good,
    Bad,
    Skip,
}

#[derive(Clone, Debug, Default)]
pub struct Start {
    pub bad: String,
    pub good: String,
    /// The words for the older and newer state, instead of `good` and `bad`.
    pub terms: Option<(String, String)>,
    pub first_parent: bool,
    /// In the current working tree rather than one of its own.
    pub here: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub id: String,
    pub subject: String,
}

#[derive(Clone, Debug)]
pub struct State {
    /// The folder the bisect runs in.
    pub folder: PathBuf,
    /// Whether that is a working tree made for it.
    pub temporary: bool,
    pub term_old: String,
    pub term_new: String,
    /// The commit checked out to be tried.
    pub current: Option<Commit>,
    /// Commits left to try, and about how many steps that is.
    pub left: u32,
    pub steps: u32,
    /// The commits the first bad one is among, newest first.
    pub range: Vec<Commit>,
    pub found: Option<Commit>,
    pub log: String,
}

/// The first bad commit, once git has written it to the log: `# first <term> commit: [<id>] subject`. Newer gits
/// quote the term (`# first 'bad' commit:`).
fn first_found<'a>(log: &'a str, term: &str) -> Option<&'a str> {
    log.lines().find_map(|line| {
        let rest = line.strip_prefix("# first ")?;
        let rest = rest.strip_prefix(term).or_else(|| {
            rest.strip_prefix('\'')?
                .strip_prefix(term)?
                .strip_prefix('\'')
        })?;
        rest.strip_prefix(" commit: [")?.split(']').next()
    })
}

pub struct Bisects<'a> {
    pub runner: &'a GitRunner,
    /// The working tree the user is in.
    pub cwd: &'a Path,
    /// The repository's shared git directory.
    pub common_dir: &'a Path,
    pub cancel: &'a CancelToken,
}

/// Words git takes as terms, and that can't be read as options.
fn term(word: &str) -> bool {
    !word.is_empty()
        && !word.starts_with('-')
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

impl Bisects<'_> {
    fn temporary(&self) -> PathBuf {
        self.common_dir.join("graft").join("bisect")
    }

    fn out(&self, folder: &Path, command: GitCommand) -> Result<String, GitError> {
        let out = self.runner.run(&command, folder, self.cancel)?;
        Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
    }

    fn git_dir(&self, folder: &Path) -> Result<PathBuf, GitError> {
        let command = GitCommand::read(["rev-parse", "--absolute-git-dir"]);
        Ok(PathBuf::from(self.out(folder, command)?))
    }

    /// The folder a bisect is running in: the temporary tree first.
    fn running(&self) -> Result<Option<PathBuf>, BisectError> {
        let temporary = self.temporary();
        for folder in [temporary.as_path(), self.cwd] {
            if folder.is_dir() && self.git_dir(folder)?.join("BISECT_LOG").is_file() {
                return Ok(Some(folder.to_path_buf()));
            }
        }
        Ok(None)
    }

    fn commit(&self, folder: &Path, rev: &str) -> Result<Commit, BisectError> {
        let command = GitCommand::read([
            "log",
            "-1",
            "--format=%H%x00%s",
            "--end-of-options",
            rev,
            "--",
        ]);
        let line = self.out(folder, command)?;
        let (id, subject) = line
            .split_once('\0')
            .ok_or(BisectError::Invalid("there is no such commit"))?;
        Ok(Commit {
            id: id.to_owned(),
            subject: subject.to_owned(),
        })
    }

    pub fn start(&self, start: &Start) -> Result<(), BisectError> {
        if self.running()?.is_some() {
            return Err(BisectError::Running);
        }
        // Resolved here, in the user's tree, so `HEAD` means theirs; ids are also safe as arguments.
        let bad = self.commit(self.cwd, &start.bad)?.id;
        let good = self.commit(self.cwd, &start.good)?.id;
        let mut args = vec!["bisect".to_owned(), "start".to_owned()];
        if let Some((old, new)) = &start.terms {
            if !term(old) || !term(new) || old == new {
                return Err(BisectError::Invalid(
                    "a term is one word, and the two differ",
                ));
            }
            args.push(format!("--term-old={old}"));
            args.push(format!("--term-new={new}"));
        }
        if start.first_parent {
            args.push("--first-parent".to_owned());
        }
        args.extend([bad.clone(), good, "--".to_owned()]);
        let folder = if start.here {
            self.cwd.to_path_buf()
        } else {
            self.add_temporary(&bad)?
        };
        if let Err(error) = self.out(&folder, GitCommand::write(args)) {
            // A start that fails half-way leaves no bisect behind.
            let _ = self.out(&folder, GitCommand::write(["bisect", "reset"]));
            self.remove_temporary(&folder)?;
            return Err(error.into());
        }
        Ok(())
    }

    fn add_temporary(&self, at: &str) -> Result<PathBuf, BisectError> {
        let folder = self.temporary();
        // A folder left from a bisect that was reset in a terminal.
        self.remove_temporary(&folder)?;
        std::fs::create_dir_all(self.common_dir.join("graft"))?;
        let mut command: Vec<std::ffi::OsString> = ["worktree", "add", "--detach", "--"]
            .map(Into::into)
            .to_vec();
        command.push(folder.clone().into_os_string());
        command.push(at.into());
        self.runner
            .run(&GitCommand::write(command), self.cwd, self.cancel)?;
        Ok(folder)
    }

    /// Removes the temporary tree, if `folder` is it. It is Graft's own: what a test run left in it goes too.
    fn remove_temporary(&self, folder: &Path) -> Result<(), BisectError> {
        if folder != self.temporary() || !folder.exists() {
            return Ok(());
        }
        let mut command: Vec<std::ffi::OsString> = ["worktree", "remove", "--force", "--"]
            .map(Into::into)
            .to_vec();
        command.push(folder.as_os_str().to_owned());
        self.runner
            .run(&GitCommand::write(command), self.cwd, self.cancel)?;
        Ok(())
    }

    /// Marks the commit under test, or `rev`.
    pub fn mark(&self, mark: Mark, rev: Option<&str>) -> Result<(), BisectError> {
        let folder = self.running()?.ok_or(BisectError::Idle)?;
        let (old, new) = self.terms(&folder)?;
        let word = match mark {
            Mark::Good => old,
            Mark::Bad => new,
            Mark::Skip => "skip".to_owned(),
        };
        let mut args = vec!["bisect".to_owned(), word];
        if let Some(rev) = rev {
            args.push(self.commit(&folder, rev)?.id);
        }
        // Exit 2: only skipped commits are left, which the state shows.
        self.out(&folder, GitCommand::write(args).allowing_exit(2))?;
        Ok(())
    }

    /// Ends the bisect and puts things back as they were.
    pub fn reset(&self) -> Result<(), BisectError> {
        let Some(folder) = self.running()? else {
            // Nothing running, but a tree may be left from a reset in a terminal.
            return self.remove_temporary(&self.temporary());
        };
        self.out(&folder, GitCommand::write(["bisect", "reset"]))?;
        self.remove_temporary(&folder)
    }

    /// Runs a saved `git bisect log` again.
    pub fn replay(&self, log: &str, here: bool) -> Result<(), BisectError> {
        if self.running()?.is_some() {
            return Err(BisectError::Running);
        }
        // A log is a shell script to `git bisect replay`'s reader; it takes only its own lines, and so do we.
        let own = |line: &str| {
            line.is_empty() || line.starts_with('#') || line.starts_with("git bisect ")
        };
        if !log.lines().all(own) {
            return Err(BisectError::Invalid("that is not a `git bisect log`"));
        }
        let folder = if here {
            self.cwd.to_path_buf()
        } else {
            self.add_temporary("HEAD")?
        };
        std::fs::create_dir_all(self.common_dir.join("graft"))?;
        let saved = self.common_dir.join("graft").join("bisect-replay");
        std::fs::write(&saved, format!("{log}\n"))?;
        let mut args: Vec<std::ffi::OsString> = ["bisect", "replay"].map(Into::into).to_vec();
        args.push(saved.clone().into_os_string());
        let done = self.out(&folder, GitCommand::write(args));
        let _ = std::fs::remove_file(&saved);
        if let Err(error) = done {
            let _ = self.out(&folder, GitCommand::write(["bisect", "reset"]));
            self.remove_temporary(&folder)?;
            return Err(error.into());
        }
        Ok(())
    }

    fn terms(&self, folder: &Path) -> Result<(String, String), BisectError> {
        // `BISECT_TERMS` holds the new term, then the old one.
        let text =
            std::fs::read_to_string(self.git_dir(folder)?.join("BISECT_TERMS")).unwrap_or_default();
        let mut lines = text.lines();
        let new = lines.next().filter(|w| term(w)).unwrap_or("bad");
        let old = lines.next().filter(|w| term(w)).unwrap_or("good");
        Ok((old.to_owned(), new.to_owned()))
    }

    pub fn state(&self) -> Result<Option<State>, BisectError> {
        let Some(folder) = self.running()? else {
            return Ok(None);
        };
        let (term_old, term_new) = self.terms(&folder)?;
        let log = std::fs::read_to_string(self.git_dir(&folder)?.join("BISECT_LOG"))?;
        let found = first_found(&log, &term_new)
            .map(|id| self.commit(&folder, id))
            .transpose()?;

        let bad = format!("refs/bisect/{term_new}");
        let refs = self.out(
            &folder,
            GitCommand::read(["for-each-ref", "--format=%(refname)", "refs/bisect"]),
        )?;
        let good_prefix = format!("refs/bisect/{term_old}-");
        let goods: Vec<&str> = refs
            .lines()
            .filter(|r| r.starts_with(&good_prefix))
            .collect();
        let mut range = Vec::new();
        let (mut left, mut steps) = (0, 0);
        // Until both ends are marked there is no range.
        if refs.lines().any(|r| r == bad) && !goods.is_empty() {
            let mut ends = vec![bad.as_str(), "--not"];
            ends.extend(goods);
            let mut count = vec!["rev-list", "--bisect-vars"];
            count.extend(&ends);
            count.push("--");
            for line in self.out(&folder, GitCommand::read(count))?.lines() {
                if let Some((key, value)) = line.split_once('=') {
                    match key {
                        "bisect_nr" => left = value.parse().unwrap_or(0),
                        "bisect_steps" => steps = value.parse().unwrap_or(0),
                        _ => {}
                    }
                }
            }
            let max = format!("--max-count={MAX_RANGE}");
            let mut list = vec!["log", "--format=%H%x00%s", max.as_str()];
            list.extend(&ends);
            list.push("--");
            range = self
                .out(&folder, GitCommand::read(list))?
                .lines()
                .filter_map(|l| l.split_once('\0'))
                .map(|(id, subject)| Commit {
                    id: id.to_owned(),
                    subject: subject.to_owned(),
                })
                .collect();
        }
        let current = match found {
            Some(_) => None,
            None => Some(self.commit(&folder, "HEAD")?),
        };
        if found.is_some() {
            (left, steps) = (0, 0);
        }
        Ok(Some(State {
            temporary: folder == self.temporary(),
            folder,
            term_old,
            term_new,
            current,
            left,
            steps,
            range,
            found,
            log,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::first_found;

    #[test]
    fn the_found_commit_is_read_with_the_term_quoted_or_not() {
        let plain = "# bad: [aaa] x\n# first bad commit: [abc123] change 7\n";
        let quoted = "# first 'slow' commit: [abc123] change 7\n";
        assert_eq!(first_found(plain, "bad"), Some("abc123"));
        assert_eq!(first_found(quoted, "slow"), Some("abc123"));
        assert_eq!(first_found(quoted, "bad"), None);
    }
}
