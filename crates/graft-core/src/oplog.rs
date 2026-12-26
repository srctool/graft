// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The operation log (Storage Formats, Git Engine): one line per Graft action in
//! `$GIT_COMMON_DIR/graft/oplog.jsonl`, and Undo and Redo, which put the refs of an action back.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::git::{CancelToken, GitCommand, GitError, GitRunner};
use crate::session::RepoPaths;

pub const VERSION: u32 = 1;
/// The newest entries kept.
pub const KEPT: usize = 1000;
/// The most of a command's stderr kept.
const STDERR_LIMIT: usize = 4096;

/// A mutating command as it ran.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    pub argv: Vec<String>,
    pub code: Option<i32>,
    pub stderr: String,
}

/// Collects the mutating commands of one action.
pub type Recorder = Arc<Mutex<Vec<Command>>>;

/// Where `HEAD` points: the branch it is on (`None` when detached) and the commit (`None` before the first).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Head {
    pub branch: Option<String>,
    pub id: Option<String>,
}

/// The local refs and `HEAD` at one moment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Refs {
    pub head: Head,
    pub refs: BTreeMap<String, String>,
}

/// A ref before and after; `None` where it did not exist.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Moved {
    pub name: String,
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub version: u32,
    pub id: u64,
    /// Unix seconds.
    pub time: u64,
    /// The request that did it, such as `graft.commit`.
    pub action: String,
    /// The git directory it ran in, so a linked worktree undoes its own actions only.
    pub worktree: String,
    pub commands: Vec<Command>,
    pub head_before: Head,
    pub head_after: Head,
    pub refs: Vec<Moved>,
    /// For an undo or a redo: the entry it undid or redid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<u64>,
}

impl Entry {
    fn moved_something(&self) -> bool {
        !self.refs.is_empty() || self.head_before != self.head_after
    }
}

pub const UNDO: &str = "graft.undo";
pub const REDO: &str = "graft.redo";

#[derive(Debug, thiserror::Error)]
pub enum OpLogError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error("could not write the operation log: {0}")]
    Io(#[from] std::io::Error),
    #[error("the operation log was written by a newer Graft, so it is only read")]
    Newer,
    #[error("there is nothing to undo")]
    NothingToUndo,
    #[error("there is nothing to redo")]
    NothingToRedo,
    #[error("{0} has moved since, so this can't be undone or redone")]
    Moved(String),
    #[error("{0} is checked out in another worktree")]
    ElsewhereCheckedOut(String),
}

/// `scheme://user:password@host` without what is before the `@`, and tokens by their shape.
pub fn redact(text: &str) -> String {
    let url = Regex::new(r"([A-Za-z][A-Za-z0-9+.-]*)://[^\s/@'\x22]+@").expect("a fixed pattern");
    let token = Regex::new(
        r"(gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|glpat-[A-Za-z0-9_-]{20,})",
    )
    .expect("a fixed pattern");
    token
        .replace_all(&url.replace_all(text, "$1://***@"), "***")
        .into_owned()
}

/// The command as the log keeps it.
pub fn command(args: &[std::ffi::OsString], code: Option<i32>, stderr: &[u8]) -> Command {
    let text = String::from_utf8_lossy(&stderr[stderr.len().saturating_sub(STDERR_LIMIT)..]);
    Command {
        argv: args.iter().map(|a| redact(&a.to_string_lossy())).collect(),
        code,
        stderr: redact(&text),
    }
}

/// Reads the local branches, the tags and `HEAD`.
pub fn read_refs(
    runner: &GitRunner,
    cwd: &std::path::Path,
    cancel: &CancelToken,
) -> Result<Refs, GitError> {
    let line = |args: &[&str]| -> Result<Option<String>, GitError> {
        match runner.run(&GitCommand::read(args.iter().copied()), cwd, cancel) {
            Ok(out) => Ok(Some(
                String::from_utf8_lossy(&out.stdout).trim_end().to_owned(),
            )),
            Err(GitError::Failed { .. }) => Ok(None),
            Err(e) => Err(e),
        }
    };
    let head = Head {
        branch: line(&["symbolic-ref", "-q", "HEAD"])?,
        id: line(&["rev-parse", "-q", "--verify", "HEAD"])?,
    };
    let listed = runner.run(
        &GitCommand::read([
            "for-each-ref",
            "--format=%(objectname)%00%(refname)",
            "refs/heads",
            "refs/tags",
        ]),
        cwd,
        cancel,
    )?;
    let refs = String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter_map(|l| l.split_once('\0'))
        .map(|(id, name)| (name.to_owned(), id.to_owned()))
        .collect();
    Ok(Refs { head, refs })
}

fn moved(before: &Refs, after: &Refs) -> Vec<Moved> {
    let mut names: Vec<&String> = before.refs.keys().chain(after.refs.keys()).collect();
    names.sort();
    names.dedup();
    names
        .into_iter()
        .filter(|name| before.refs.get(*name) != after.refs.get(*name))
        .map(|name| Moved {
            name: name.clone(),
            before: before.refs.get(name).cloned(),
            after: after.refs.get(name).cloned(),
        })
        .collect()
}

pub struct OpLog<'a> {
    pub paths: &'a RepoPaths,
}

impl OpLog<'_> {
    fn file(&self) -> PathBuf {
        self.paths.common_dir.join("graft").join("oplog.jsonl")
    }

    fn worktree(&self) -> String {
        self.paths.git_dir.to_string_lossy().into_owned()
    }

    fn lines(&self) -> Result<Vec<String>, OpLogError> {
        match fs::read(self.file()) {
            Ok(bytes) => Ok(String::from_utf8_lossy(&bytes)
                .lines()
                .map(str::to_owned)
                .collect()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e.into()),
        }
    }

    /// The entries, oldest first. A line that can't be read is passed over.
    pub fn entries(&self) -> Result<Vec<Entry>, OpLogError> {
        Ok(self
            .lines()?
            .iter()
            .filter_map(|l| serde_json::from_str::<Entry>(l).ok())
            .filter(|e| e.version <= VERSION)
            .collect())
    }

    /// Adds the entry for an action that ran, and drops the oldest beyond [`KEPT`].
    pub fn record(
        &self,
        action: &str,
        of: Option<u64>,
        before: &Refs,
        after: &Refs,
        commands: Vec<Command>,
    ) -> Result<(), OpLogError> {
        #[derive(Deserialize)]
        struct Header {
            version: u32,
            id: u64,
        }
        let mut lines = self.lines()?;
        let headers: Vec<Header> = lines
            .iter()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        if headers.iter().any(|h| h.version > VERSION) {
            return Err(OpLogError::Newer);
        }
        let entry = Entry {
            version: VERSION,
            id: headers.iter().map(|h| h.id).max().unwrap_or(0) + 1,
            time: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            action: action.to_owned(),
            worktree: self.worktree(),
            commands,
            head_before: before.head.clone(),
            head_after: after.head.clone(),
            refs: moved(before, after),
            of,
        };
        let text = serde_json::to_string(&entry).map_err(std::io::Error::other)?;
        let file = self.file();
        fs::create_dir_all(file.parent().expect("the log is in a folder"))?;
        if lines.len() < KEPT {
            // One write, so two worktrees adding at once don't mix their lines.
            let mut out = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&file)?;
            out.write_all(format!("{text}\n").as_bytes())?;
        } else {
            lines.push(text);
            let kept = lines[lines.len() - KEPT..].join("\n") + "\n";
            let temporary = file.with_extension("jsonl.tmp");
            let mut out = fs::File::create(&temporary)?;
            out.write_all(kept.as_bytes())?;
            out.sync_all()?;
            fs::rename(temporary, file)?;
        }
        Ok(())
    }

    /// What Undo and Redo would act on in this worktree.
    pub fn stacks(&self) -> Result<(Option<Entry>, Option<Entry>), OpLogError> {
        let mine = self.worktree();
        let mut done: Vec<Entry> = Vec::new();
        let mut undone: Vec<Entry> = Vec::new();
        for entry in self.entries()?.into_iter().filter(|e| e.worktree == mine) {
            match (entry.action.as_str(), entry.of) {
                (UNDO, Some(of)) => shift(&mut done, &mut undone, of),
                (REDO, Some(of)) => shift(&mut undone, &mut done, of),
                _ if entry.moved_something() => {
                    done.push(entry);
                    undone.clear();
                }
                _ => {}
            }
        }
        Ok((done.pop(), undone.pop()))
    }
}

fn shift(from: &mut Vec<Entry>, to: &mut Vec<Entry>, id: u64) {
    if let Some(at) = from.iter().rposition(|e| e.id == id) {
        to.push(from.remove(at));
    }
}

/// Puts the refs of `entry` back (`redo` false) or forward again. Nothing is changed unless every one of them
/// is still where the entry, or its undo, left it.
pub fn apply(
    entry: &Entry,
    redo: bool,
    runner: &GitRunner,
    cwd: &std::path::Path,
    cancel: &CancelToken,
) -> Result<(), OpLogError> {
    let (from_head, to_head) = if redo {
        (&entry.head_before, &entry.head_after)
    } else {
        (&entry.head_after, &entry.head_before)
    };
    let changes: Vec<(&str, Option<&String>, Option<&String>)> = entry
        .refs
        .iter()
        .map(|m| {
            let (from, to) = if redo {
                (m.before.as_ref(), m.after.as_ref())
            } else {
                (m.after.as_ref(), m.before.as_ref())
            };
            (m.name.as_str(), from, to)
        })
        .collect();
    let now = read_refs(runner, cwd, cancel)?;
    for (name, from, _) in &changes {
        if now.refs.get(*name) != *from {
            return Err(OpLogError::Moved(short(name)));
        }
    }
    let switches = from_head.branch != to_head.branch;
    let detached_moves = from_head.branch.is_none() && from_head.id != to_head.id;
    if (switches && now.head != *from_head && now.head.branch != from_head.branch)
        || (detached_moves && now.head != *from_head)
    {
        return Err(OpLogError::Moved("HEAD".to_owned()));
    }
    // A branch checked out in another worktree would leave that worktree behind its own HEAD.
    let listed = runner.run(
        &GitCommand::read([
            "for-each-ref",
            "--format=%(refname)%00%(HEAD)%00%(worktreepath)",
            "refs/heads",
        ]),
        cwd,
        cancel,
    )?;
    for line in String::from_utf8_lossy(&listed.stdout).lines() {
        let mut fields = line.split('\0');
        let (name, here, tree) = (fields.next(), fields.next(), fields.next());
        let elsewhere = here != Some("*") && tree.is_some_and(|t| !t.is_empty());
        if let Some(name) = name.filter(|n| elsewhere && changes.iter().any(|c| c.0 == *n)) {
            return Err(OpLogError::ElsewhereCheckedOut(short(name)));
        }
    }

    let git = |args: Vec<String>| runner.run(&GitCommand::write(args), cwd, cancel);
    let update = |name: &str, from: Option<&String>, to: Option<&String>| {
        let zero = "0".repeat(from.or(to).map_or(40, String::len));
        let mut args = vec!["update-ref".to_owned()];
        match to {
            Some(to) => args.extend([name.to_owned(), to.clone(), from.cloned().unwrap_or(zero)]),
            None => args.extend([
                "-d".to_owned(),
                name.to_owned(),
                from.cloned().unwrap_or(zero),
            ]),
        }
        git(args)
    };
    let after_switch = if switches {
        to_head.branch.as_deref()
    } else {
        now.head.branch.as_deref()
    };

    // Branches that have to exist before HEAD can move to them.
    for (name, from, to) in &changes {
        if from.is_none() {
            update(name, *from, *to)?;
        }
    }
    if switches {
        match (&to_head.branch, &to_head.id) {
            (Some(branch), _) => git(vec!["switch".into(), "--no-guess".into(), short(branch)])?,
            (None, Some(id)) => git(vec!["switch".into(), "--detach".into(), id.clone()])?,
            (None, None) => return Err(OpLogError::Moved("HEAD".to_owned())),
        };
    }
    // A commit is undone by moving only the branch, which leaves its changes staged; anything else also moves
    // the files, and `--keep` refuses rather than lose a change that isn't committed.
    let mode = if entry.action.ends_with("commit") || entry.action.ends_with("Commit") {
        "--soft"
    } else {
        "--keep"
    };
    for (name, from, to) in &changes {
        if from.is_none() || (to.is_none() && after_switch == Some(*name)) {
            continue;
        }
        match to {
            Some(to) if after_switch == Some(*name) => {
                git(vec![
                    "reset".into(),
                    mode.into(),
                    (*to).clone(),
                    "--".into(),
                ])?;
            }
            _ => {
                update(name, *from, *to)?;
            }
        }
    }
    // The first commit of a repository: the branch HEAD is on goes away, and the index keeps the files.
    for (name, from, to) in &changes {
        if to.is_none() && from.is_some() && after_switch == Some(*name) {
            update(name, *from, *to)?;
        }
    }
    if from_head.branch.is_none() && to_head.branch.is_none() {
        if let (true, Some(id)) = (detached_moves, &to_head.id) {
            git(vec!["reset".into(), mode.into(), id.clone(), "--".into()])?;
        }
    }
    Ok(())
}

fn short(name: &str) -> String {
    name.strip_prefix("refs/heads/")
        .or_else(|| name.strip_prefix("refs/tags/"))
        .unwrap_or(name)
        .to_owned()
}
