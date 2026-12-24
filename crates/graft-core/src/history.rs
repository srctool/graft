// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Local history (ADR-14): a snapshot is a commit of the whole working tree (tracked and untracked, not
//! ignored), built in a temporary index so the user's own is never touched, and chained per working tree under
//! `refs/graft/history/<worktree-id>`. Nothing under `refs/graft/` is ever pushed.
//!
//! Taking, thinning and restoring write to the repository: the caller holds its write queue (ADR-3).

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::git::{CancelToken, GitCommand, GitError, GitRunner, ParseError};
use crate::session::RepoPaths;
use crate::text::GitPath;

const REF_PREFIX: &str = "refs/graft/history/";
const VERSION: u32 = 1;
const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;

/// One snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub tree: String,
    /// When it was taken, in Unix seconds.
    pub time: i64,
    /// What caused it: `changes`, `manual`, or the operation it was taken before.
    pub trigger: String,
    /// The name the user gave it; a named snapshot is never thinned away.
    pub label: Option<String>,
    /// The commit `HEAD` was on; `None` before the first commit.
    pub head: Option<String>,
}

/// How a file of the working tree differs from a snapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Since {
    Modified,
    /// In the snapshot, gone now.
    Deleted,
    /// Made after the snapshot: there is nothing in it to restore.
    Added,
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// Larger files are left out of snapshots, and so are never overwritten by a restore.
    pub max_file_bytes: u64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            max_file_bytes: 10 * 1024 * 1024,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HistoryError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Parse(#[from] ParseError),
    #[error("could not prepare the snapshot's index: {0}")]
    Io(#[from] std::io::Error),
    /// Written by a later Graft: it is shown to nobody and never rewritten.
    #[error("local history was written by a newer Graft")]
    NewerFormat,
    #[error("not a snapshot in this working tree's history")]
    Unknown,
    /// Discarding would lose it: no snapshot can hold a copy.
    #[error("a file is too large to be backed up, so it was not discarded")]
    TooLarge,
    #[error("only files can be discarded, not folders")]
    NotAFile,
}

/// Everything history needs to work in one working tree.
pub struct History<'a> {
    pub runner: &'a GitRunner,
    pub paths: &'a RepoPaths,
    pub cancel: &'a CancelToken,
    pub options: Options,
}

/// A temporary index, removed however its use ends.
pub(crate) struct TempIndex(pub(crate) PathBuf);

impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

impl History<'_> {
    /// `main`, or the linked working tree's name under `$GIT_COMMON_DIR/worktrees/`.
    fn reference(&self) -> String {
        let linked = self.paths.git_dir != self.paths.common_dir;
        let id = self
            .paths
            .git_dir
            .file_name()
            .filter(|_| linked)
            .map_or_else(|| "main".into(), |n| n.to_string_lossy());
        format!("{REF_PREFIX}{id}")
    }

    fn run(&self, runner: &GitRunner, command: &GitCommand) -> Result<Vec<u8>, GitError> {
        Ok(runner
            .run(command, &self.paths.top_level, self.cancel)?
            .stdout)
    }

    /// The first line `command` prints, or `None` when it fails: `rev-parse --verify` of what is not there.
    fn probe(&self, what: &str) -> Result<Option<String>, HistoryError> {
        let command = GitCommand::read(["rev-parse", "--verify", "--quiet", what]);
        match self.run(self.runner, &command) {
            Ok(out) => Ok(Some(String::from_utf8_lossy(&out).trim().to_owned())),
            Err(GitError::Failed { code: Some(1), .. }) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// The changed and untracked files over the size limit.
    fn oversized(&self) -> Result<Vec<OsString>, HistoryError> {
        let command = GitCommand::read([
            "ls-files",
            "-z",
            "--others",
            "--modified",
            "--exclude-standard",
        ]);
        let out = self.run(self.runner, &command)?;
        let mut large = Vec::new();
        for raw in out.split(|b| *b == 0).filter(|p| !p.is_empty()) {
            let path = GitPath::from_bytes(raw.to_vec()).to_os_string();
            let size = fs::symlink_metadata(self.paths.top_level.join(&path)).map(|m| m.len());
            if size.is_ok_and(|s| s > self.options.max_file_bytes) {
                large.push(path);
            }
        }
        large.dedup();
        Ok(large)
    }

    /// `.` without the files a snapshot leaves out.
    fn pathspecs(&self) -> Result<Vec<OsString>, HistoryError> {
        let mut specs = vec![OsString::from(".")];
        for path in self.oversized()? {
            let mut spec = OsString::from(":(exclude,literal)");
            spec.push(path);
            specs.push(spec);
        }
        Ok(specs)
    }

    fn write_tree(&self) -> Result<String, HistoryError> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let folder = self.paths.git_dir.join("graft");
        fs::create_dir_all(&folder)?;
        let temp = TempIndex(folder.join(format!(
            "history-index.{}.{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )));
        // Starting from the real index keeps its file times, so unchanged files are not read again.
        match copy_index(&self.paths.git_dir.join("index"), &temp.0) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let runner = self.runner.clone().with_env("GIT_INDEX_FILE", &temp.0);
        let mut args: Vec<OsString> = ["add", "-A", "--"].map(OsString::from).to_vec();
        args.extend(self.pathspecs()?);
        self.run(&runner, &GitCommand::write(args))?;
        let out = self.run(&runner, &GitCommand::write(["write-tree"]))?;
        Ok(String::from_utf8_lossy(&out).trim().to_owned())
    }

    /// Commits `tree` as Graft, never as the user: a mirrored repository would otherwise carry their name.
    fn commit(
        &self,
        tree: &str,
        parent: Option<&str>,
        message: &str,
        time: Option<i64>,
    ) -> Result<String, HistoryError> {
        let mut runner = self.runner.clone();
        for role in ["AUTHOR", "COMMITTER"] {
            runner = runner
                .with_env(format!("GIT_{role}_NAME"), "Graft")
                .with_env(format!("GIT_{role}_EMAIL"), "graft@localhost");
            if let Some(time) = time {
                runner = runner.with_env(format!("GIT_{role}_DATE"), format!("@{time} +0000"));
            }
        }
        let mut args = vec!["commit-tree".to_owned(), tree.to_owned()];
        if let Some(parent) = parent {
            args.extend(["-p".to_owned(), parent.to_owned()]);
        }
        args.extend(["-F".to_owned(), "-".to_owned()]);
        let command = GitCommand::write(args).with_input(message.as_bytes().to_vec());
        let out = self.run(&runner, &command)?;
        Ok(String::from_utf8_lossy(&out).trim().to_owned())
    }

    /// Moves the chain, only if it is still where it was read.
    fn set_tip(&self, id: &str, old: Option<&str>) -> Result<(), HistoryError> {
        let old = old.map_or_else(|| "0".repeat(id.len()), str::to_owned);
        let command = GitCommand::write(["update-ref", &self.reference(), id, &old]);
        self.run(self.runner, &command)?;
        Ok(())
    }

    /// Takes a snapshot. `None` when nothing has changed since the last one and no `label` asks for a new one.
    pub fn take(&self, trigger: &str, label: Option<&str>) -> Result<Option<Entry>, HistoryError> {
        let previous = self.list(Some(1))?.into_iter().next();
        let tree = self.write_tree()?;
        let label = label.map(one_line).filter(|label| !label.is_empty());
        if label.is_none() && previous.as_ref().is_some_and(|p| p.tree == tree) {
            return Ok(None);
        }
        let head = self.probe("HEAD^{commit}")?;
        let message = message(&one_line(trigger), label.as_deref(), head.as_deref());
        let parent = previous.as_ref().map(|p| p.id.as_str());
        let id = self.commit(&tree, parent, &message, None)?;
        self.set_tip(&id, parent)?;
        Ok(self.list(Some(1))?.into_iter().next())
    }

    /// The snapshots, newest first.
    pub fn list(&self, limit: Option<usize>) -> Result<Vec<Entry>, HistoryError> {
        let reference = self.reference();
        if self.probe(&reference)?.is_none() {
            return Ok(Vec::new());
        }
        let mut args = vec![
            "log".to_owned(),
            "--first-parent".to_owned(),
            "--no-show-signature".to_owned(),
            "-z".to_owned(),
            "--format=%H%x00%T%x00%ct%x00%B".to_owned(),
        ];
        if let Some(limit) = limit {
            args.push(format!("--max-count={limit}"));
        }
        args.extend(["--end-of-options".to_owned(), reference]);
        parse_entries(&self.run(self.runner, &GitCommand::read(args))?)
    }

    /// The files that differ between snapshot `id` and the working tree as it is now.
    pub fn changes(&self, id: &str) -> Result<Vec<(Since, GitPath)>, HistoryError> {
        self.known(id)?;
        let now = self.write_tree()?;
        let command = GitCommand::read([
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--name-status",
            "--end-of-options",
            id,
            &now,
        ]);
        let out = self.run(self.runner, &command)?;
        // A file over the limit is in neither side as it is now, so nothing true can be said of it.
        let large = self.oversized()?;
        let mut fields = out.split(|b| *b == 0).filter(|f| !f.is_empty());
        let mut changes = Vec::new();
        while let (Some(status), Some(path)) = (fields.next(), fields.next()) {
            let since = match status.first() {
                Some(b'D') => Since::Deleted,
                Some(b'A') => Since::Added,
                _ => Since::Modified,
            };
            let path = GitPath::from_bytes(path.to_vec());
            if !large.contains(&path.to_os_string()) {
                changes.push((since, path));
            }
        }
        Ok(changes)
    }

    fn known(&self, id: &str) -> Result<(), HistoryError> {
        if self.list(None)?.iter().any(|e| e.id == id) {
            Ok(())
        } else {
            Err(HistoryError::Unknown)
        }
    }

    /// Puts files back as they were in snapshot `id`; the index is left alone. No `files` means the whole
    /// tree: files the snapshot lacks are removed only if git tracks them, so later untracked ones stay.
    /// Take a snapshot first, so that this can be undone.
    pub fn restore(&self, id: &str, files: &[GitPath]) -> Result<(), HistoryError> {
        self.known(id)?;
        let mut args: Vec<OsString> = ["restore", "--worktree"].map(OsString::from).to_vec();
        args.push(format!("--source={id}").into());
        args.push("--".into());
        if files.is_empty() {
            args.extend(self.pathspecs()?);
        } else {
            args.extend(files.iter().map(literal));
        }
        self.run(self.runner, &GitCommand::write(args))?;
        Ok(())
    }

    /// Throws away the changes to `files`, after a snapshot of them. Without `to_head` a file goes back to what
    /// is staged; with it, to the last commit, and its staged change goes too. A file git does not track is
    /// deleted. Nothing is touched if any of them cannot be backed up.
    pub fn discard(&self, files: &[GitPath], to_head: bool) -> Result<(), HistoryError> {
        let large = self.oversized()?;
        for file in files {
            let path = file.to_os_string();
            if large.contains(&path) {
                return Err(HistoryError::TooLarge);
            }
            let on_disk = fs::symlink_metadata(self.paths.top_level.join(&path));
            if on_disk.is_ok_and(|m| m.is_dir()) {
                return Err(HistoryError::NotAFile);
            }
        }
        self.take("before discard", None)?;

        let specs: Vec<OsString> = files.iter().map(literal).collect();
        let born = self.probe("HEAD^{commit}")?.is_some();
        let mut known = self.names(&["ls-files", "-z"], &specs)?;
        if to_head && born {
            known.extend(self.names(&["ls-tree", "-r", "-z", "--name-only", "HEAD"], &specs)?);
        }
        let (tracked, untracked): (Vec<&GitPath>, Vec<&GitPath>) =
            files.iter().partition(|f| known.contains(f.as_bytes()));
        if !tracked.is_empty() {
            let mut args: Vec<&str> = vec!["restore", "--worktree"];
            if to_head && born {
                args.extend(["--source=HEAD", "--staged"]);
            } else if to_head {
                // Before the first commit there is nothing to go back to: the file is unstaged and deleted.
                args = vec!["rm", "--cached", "--force", "--quiet"];
            }
            self.run_on(&args, &tracked)?;
        }
        let mut gone = untracked;
        if to_head && !born {
            gone.extend(tracked);
        }
        if !gone.is_empty() {
            self.run_on(&["clean", "--force", "--quiet"], &gone)?;
        }
        Ok(())
    }

    /// The paths a listing command prints for `specs`. `ls-tree` takes plain paths, not pathspec magic.
    fn names(
        &self,
        command: &[&str],
        specs: &[OsString],
    ) -> Result<HashSet<Vec<u8>>, HistoryError> {
        let mut args: Vec<OsString> = command.iter().map(OsString::from).collect();
        args.push("--".into());
        if command[0] == "ls-tree" {
            args.extend(specs.iter().map(|s| {
                let text = s.as_encoded_bytes();
                GitPath::from_bytes(text[LITERAL.len()..].to_vec()).to_os_string()
            }));
        } else {
            args.extend_from_slice(specs);
        }
        let out = self.run(self.runner, &GitCommand::read(args))?;
        Ok(out
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .map(<[u8]>::to_vec)
            .collect())
    }

    fn run_on(&self, command: &[&str], files: &[&GitPath]) -> Result<(), HistoryError> {
        let mut args: Vec<OsString> = command.iter().map(OsString::from).collect();
        args.push("--".into());
        args.extend(files.iter().map(|f| literal(f)));
        self.run(self.runner, &GitCommand::write(args))?;
        Ok(())
    }

    /// Drops what retention no longer keeps and re-chains the rest. Returns how many went.
    pub fn thin(&self, now: i64) -> Result<usize, HistoryError> {
        let entries = self.list(None)?;
        let kept = retained(&entries, now);
        let dropped = entries.len() - kept.len();
        if dropped == 0 {
            return Ok(0);
        }
        let mut parent: Option<String> = None;
        for entry in kept.iter().rev() {
            let message = message(
                &entry.trigger,
                entry.label.as_deref(),
                entry.head.as_deref(),
            );
            let id = self.commit(&entry.tree, parent.as_deref(), &message, Some(entry.time))?;
            parent = Some(id);
        }
        if let Some(tip) = parent {
            self.set_tip(&tip, Some(&entries[0].id))?;
        }
        Ok(dropped)
    }
}

/// Copies the index together with its own time. Git reads a file again when it was written no earlier than the
/// index; a copy that looks newer (`fs::copy` on Linux) would have git take a just-changed file for unchanged.
fn copy_index(from: &Path, to: &Path) -> std::io::Result<()> {
    let written = fs::metadata(from)?.modified()?;
    fs::copy(from, to)?;
    fs::File::options()
        .write(true)
        .open(to)?
        .set_modified(written)
}

const LITERAL: &str = ":(literal)";

/// The pathspec for exactly this file.
fn literal(file: &GitPath) -> OsString {
    let mut spec = OsString::from(LITERAL);
    spec.push(file.to_os_string());
    spec
}

/// Now, in Unix seconds.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn message(trigger: &str, label: Option<&str>, head: Option<&str>) -> String {
    let mut text = format!(
        "{}\n\nGraft-History-Version: {VERSION}\nGraft-Trigger: {trigger}\n",
        label.unwrap_or(trigger)
    );
    if let Some(label) = label {
        text.push_str(&format!("Graft-Label: {label}\n"));
    }
    if let Some(head) = head {
        text.push_str(&format!("Graft-Head: {head}\n"));
    }
    text
}

fn parse_entries(out: &[u8]) -> Result<Vec<Entry>, HistoryError> {
    let text = String::from_utf8_lossy(out);
    let mut fields: Vec<&str> = text.split('\0').collect();
    if fields.last() == Some(&"") {
        fields.pop();
    }
    if fields.len() % 4 != 0 {
        return Err(ParseError("a snapshot record without its four fields".to_owned()).into());
    }
    fields
        .chunks(4)
        .map(|f| {
            let trailers: HashMap<&str, &str> = f[3]
                .rsplit("\n\n")
                .find(|block| !block.trim().is_empty())
                .unwrap_or_default()
                .lines()
                .filter_map(|line| line.split_once(": "))
                .collect();
            let version = trailers
                .get("Graft-History-Version")
                .and_then(|v| v.parse::<u32>().ok())
                .ok_or_else(|| ParseError("a snapshot without a format version".to_owned()))?;
            if version > VERSION {
                return Err(HistoryError::NewerFormat);
            }
            Ok(Entry {
                id: f[0].to_owned(),
                tree: f[1].to_owned(),
                time: f[2]
                    .parse()
                    .map_err(|_| ParseError("a snapshot without a time".to_owned()))?,
                trigger: trailers.get("Graft-Trigger").unwrap_or(&"").to_string(),
                label: trailers.get("Graft-Label").map(|s| s.to_string()),
                head: trailers.get("Graft-Head").map(|s| s.to_string()),
            })
        })
        .collect()
}

/// Retention (Local History): every snapshot for a day, one an hour for a week, one a day for a month, then
/// none. Named ones and the newest stay. `entries` are newest first, and so is the answer.
fn retained(entries: &[Entry], now: i64) -> Vec<&Entry> {
    let mut buckets = HashSet::new();
    entries
        .iter()
        .enumerate()
        .filter(|(i, e)| {
            let age = now - e.time;
            let first_in_bucket = |size: i64, buckets: &mut HashSet<(i64, i64)>| {
                buckets.insert((size, e.time / size))
            };
            let by_age = if age < DAY {
                true
            } else if age < 7 * DAY {
                first_in_bucket(HOUR, &mut buckets)
            } else if age < 30 * DAY {
                first_in_bucket(DAY, &mut buckets)
            } else {
                false
            };
            by_age || *i == 0 || e.label.is_some()
        })
        .map(|(_, e)| e)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(time: i64, label: Option<&str>) -> Entry {
        Entry {
            id: time.to_string(),
            tree: String::new(),
            time,
            trigger: "changes".to_owned(),
            label: label.map(str::to_owned),
            head: None,
        }
    }

    #[test]
    fn thins_by_age_and_keeps_named_ones() {
        // Mid-hour, so that each pair below shares its bucket.
        let now = 100 * DAY + HOUR / 2;
        let entries = [
            entry(now - 60, None),
            entry(now - 120, None),
            entry(now - 2 * DAY, None),
            entry(now - 2 * DAY - 60, None),
            entry(now - 10 * DAY, None),
            entry(now - 10 * DAY - 60, None),
            entry(now - 40 * DAY, None),
            entry(now - 50 * DAY, Some("before refactor")),
        ];
        let kept: Vec<i64> = retained(&entries, now)
            .iter()
            .map(|e| now - e.time)
            .collect();
        assert_eq!(kept, [60, 120, 2 * DAY, 10 * DAY, 50 * DAY]);
    }

    #[test]
    fn a_newer_format_is_refused() {
        let out = b"a\0b\x001\0s\n\nGraft-History-Version: 2\n\0";
        assert!(matches!(parse_entries(out), Err(HistoryError::NewerFormat)));
    }
}
