// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Repository sessions (Architecture, ADR-3): opening a project root starts a **session** with a write queue
//! ([`crate::queue`]), a snapshot of the repository (HEAD, upstream, counts, the operation in progress, and
//! two version numbers) and a refresher that keeps the snapshot current.
//!
//! The session does not watch files. The host tells it what changed ([`Session::on_fs_changed`]) and when the
//! view is shown again ([`Session::on_shown`]), and it refreshes as the Architecture note says:
//!
//! | Change | Refresh |
//! |---|---|
//! | `HEAD`, `refs/**`, `packed-refs` | refs and snapshot, at once |
//! | `MERGE_HEAD`, `rebase-merge/`, `rebase-apply/`, `CHERRY_PICK_HEAD`, `REVERT_HEAD`, `BISECT_LOG` | the operation, at once |
//! | `index`, or a file in the working tree | status, after a quiet 300 ms |
//! | anything else in `.git/` (objects, logs, lock files) | nothing |
//!
//! The snapshot's `refs_version` rises when HEAD, any ref, the counts or the operation change; its
//! `status_version` rises when the changed-file list does. Views re-read what they show when a version moves.
//! Changes are reported to a sink as [`Event`]s; the protocol maps them to `graft.snapshotChanged` and
//! `graft.statusChanged` (S1-9). The sink runs on the refresher's thread: it must not call back into the
//! session.
//!
//! Mutating work goes through [`Session::write`], which runs one job at a time and refreshes when the job is
//! done, so the versions a caller reads after it are the new ones.

use std::cell::Cell;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::git::{Access, CancelToken, GitCommand, GitError, GitOutput, GitRunner};
use crate::queue::{Pending, QueueError, RepoQueue};
use crate::status::{parse_status, read_status, Head, Status, StatusError, StatusOptions};

/// The oldest git Graft supports (Git Engine).
pub const MIN_GIT: (u32, u32) = (2, 38);

// ------------------------------------------------------------------ model

/// An operation that stopped and waits for the user: the banner above the graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Merge,
    Rebase,
    /// `git am`: patches being applied as commits.
    Am,
    CherryPick,
    Revert,
    Bisect,
}

/// What views show about a repository at a glance.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// The commit `HEAD` is at; `None` before the first commit.
    pub head: Option<String>,
    /// The checked-out branch; `None` when detached or unborn without a name.
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub upstream_gone: bool,
    pub operation: Option<Operation>,
    /// Rises when HEAD, a ref, the counts or the operation change.
    pub refs_version: u64,
    /// Rises when the list of changed files changes.
    pub status_version: u64,
}

/// What the session tells its listener.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    SnapshotChanged { root: PathBuf, snapshot: Snapshot },
    StatusChanged { root: PathBuf, status_version: u64 },
}

pub type EventSink = Arc<dyn Fn(Event) + Send + Sync>;

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Status(#[from] StatusError),
    #[error(transparent)]
    Queue(#[from] QueueError),
    /// `git` is older than [`MIN_GIT`].
    #[error("git {found} is older than the supported 2.38")]
    GitTooOld { found: String },
    /// `read` was given a command that changes the repository.
    #[error("a command that writes must go through the write queue")]
    NotARead,
}

/// Tunables; the defaults are the Architecture note's.
#[derive(Clone, Copy, Debug)]
pub struct SessionConfig {
    /// How long the working tree must be quiet before the status is read again.
    pub status_debounce: Duration,
    /// The longest a steady stream of changes may delay that read.
    pub status_max_wait: Duration,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            status_debounce: Duration::from_millis(300),
            status_max_wait: Duration::from_secs(2),
        }
    }
}

// --------------------------------------------------------- classification

/// Where a repository keeps its files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoPaths {
    /// The working tree's root.
    pub top_level: PathBuf,
    /// This working tree's git directory (`.git`, or `.git/worktrees/x` for a linked worktree).
    pub git_dir: PathBuf,
    /// Where refs and objects live: the same as `git_dir`, except for a linked worktree.
    pub common_dir: PathBuf,
}

/// What a changed path means for the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// HEAD or a ref: refresh the snapshot at once.
    Refs,
    /// An operation's marker file or folder: refresh the snapshot at once.
    Operation,
    /// The index or a working-tree file: read the status after a quiet moment.
    Status,
    /// Nothing the views show.
    Ignore,
}

fn is_operation_marker(first: &str) -> bool {
    matches!(
        first,
        "MERGE_HEAD"
            | "CHERRY_PICK_HEAD"
            | "REVERT_HEAD"
            | "BISECT_LOG"
            | "rebase-merge"
            | "rebase-apply"
    )
}

/// Sorts one changed path (absolute, or relative to the working tree's root).
pub fn classify_change(path: &Path, paths: &RepoPaths) -> Change {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        paths.top_level.join(path)
    };
    let first = |relative: &Path| {
        relative
            .components()
            .next()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    if let Ok(relative) = absolute.strip_prefix(&paths.git_dir) {
        let head = first(relative);
        let single = relative.components().count() == 1;
        match head.as_str() {
            "HEAD" if single => return Change::Refs,
            "index" if single => return Change::Status,
            marker if is_operation_marker(marker) => return Change::Operation,
            "refs" => return Change::Refs,
            // The rest may still be the common dir's (`packed-refs`), when the two are the same folder.
            _ => {}
        }
    }
    if let Ok(relative) = absolute.strip_prefix(&paths.common_dir) {
        let head = first(relative);
        return match head.as_str() {
            "refs" => Change::Refs,
            "packed-refs" if relative.components().count() == 1 => Change::Refs,
            _ => Change::Ignore,
        };
    }
    if let Ok(relative) = absolute.strip_prefix(&paths.top_level) {
        // Anything inside a `.git` folder (a submodule's, say) is not a file the user edits.
        let inside_git = relative
            .components()
            .any(|c| c.as_os_str().to_string_lossy().eq_ignore_ascii_case(".git"));
        return if inside_git || relative.as_os_str().is_empty() {
            Change::Ignore
        } else {
            Change::Status
        };
    }
    Change::Ignore
}

/// The operation in progress, from the markers in the git directory.
pub fn detect_operation(git_dir: &Path) -> Option<Operation> {
    let has = |name: &str| git_dir.join(name).exists();
    if has("rebase-apply/applying") {
        Some(Operation::Am)
    } else if has("rebase-merge") || has("rebase-apply") {
        Some(Operation::Rebase)
    } else if has("MERGE_HEAD") {
        Some(Operation::Merge)
    } else if has("CHERRY_PICK_HEAD") {
        Some(Operation::CherryPick)
    } else if has("REVERT_HEAD") {
        Some(Operation::Revert)
    } else if has("BISECT_LOG") {
        Some(Operation::Bisect)
    } else {
        None
    }
}

/// `(major, minor)` from `git version 2.54.0 (Apple Git-160)`.
pub fn parse_git_version(text: &str) -> Option<(u32, u32)> {
    let version = text.trim().strip_prefix("git version ")?;
    let mut numbers = version.split(|c: char| !c.is_ascii_digit());
    Some((numbers.next()?.parse().ok()?, numbers.next()?.parse().ok()?))
}

/// A local branch that something other than Graft moved off commits it had, or deleted while it had commits
/// nothing else holds (Reflog and Recovery, External rewrite banner).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rewrite {
    pub branch: String,
    /// Where it was.
    pub was: String,
    /// Where it is now; `None` when it was deleted.
    pub now: Option<String>,
    /// How many commits it had that are no longer on it.
    pub dropped: u32,
}

// ---------------------------------------------------------------- session

struct State {
    /// Each local branch's tip as of the last refresh; `None` before the first.
    tips: Option<HashMap<String, String>>,
    rewrites: Vec<Rewrite>,
    snapshot: Snapshot,
    entries: Status,
    refs_hash: u64,
}

struct Inner {
    /// The root as the caller spelled it; git runs here.
    root: PathBuf,
    /// The same folder as git spells it (symbolic links resolved), to read the host's paths against.
    root_in_repo: PathBuf,
    paths: RepoPaths,
    runner: GitRunner,
    queue: RepoQueue,
    sink: EventSink,
    cancel: CancelToken,
    state: Mutex<State>,
    /// Refreshes run one at a time, so events leave in the order the data was read.
    refreshing: Mutex<()>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// Refs, HEAD, counts and operation (tracked changes only, cheap).
    Refs,
    /// Everything, including the changed-file list.
    Full,
}

impl Inner {
    fn read(&self, command: &GitCommand) -> Result<GitOutput, GitError> {
        self.queue
            .read(|| self.runner.run(command, &self.root, &self.cancel))
    }

    /// Whether `ancestor` is part of `tip`'s history.
    fn holds(&self, tip: &str, ancestor: &str) -> bool {
        self.count(&[&format!("{tip}..{ancestor}")]) == Some(0)
    }

    fn count(&self, range: &[&str]) -> Option<u32> {
        let mut args = vec!["rev-list", "--count"];
        args.extend(range);
        let out = self.read(&GitCommand::read(args)).ok()?;
        String::from_utf8_lossy(&out.stdout).trim().parse().ok()
    }

    fn rewritten(
        &self,
        before: &HashMap<String, String>,
        after: &HashMap<String, String>,
    ) -> Vec<Rewrite> {
        let mut found = Vec::new();
        for (branch, was) in before {
            let now = after.get(branch);
            if now == Some(was) {
                continue;
            }
            let dropped = match now {
                Some(now) => self.count(&[&format!("{now}..{was}")]),
                // Deleted: only what no branch, tag or remote still holds was lost with it.
                None => self.count(&[was, "--not", "--branches", "--tags", "--remotes"]),
            };
            if let Some(dropped) = dropped.filter(|n| *n > 0) {
                found.push(Rewrite {
                    branch: branch.clone(),
                    was: was.clone(),
                    now: now.cloned(),
                    dropped,
                });
            }
        }
        found.sort_by(|a, b| a.branch.cmp(&b.branch));
        found
    }

    /// `own`: the refresh that follows a job of Graft's, whose moves are not reported.
    fn refresh(&self, scope: Scope, emit: bool) -> Result<(), SessionError> {
        self.refresh_from(scope, emit, false)
    }

    fn refresh_from(&self, scope: Scope, emit: bool, own: bool) -> Result<(), SessionError> {
        let _one_at_a_time = self.refreshing.lock().unwrap();
        let status = match scope {
            Scope::Full => {
                let tree = self.queue.read(|| {
                    read_status(
                        &self.runner,
                        &self.root,
                        StatusOptions::default(),
                        false,
                        &self.cancel,
                    )
                })?;
                tree.copies
                    .into_iter()
                    .next()
                    .map(|c| c.status)
                    .unwrap_or_default()
            }
            Scope::Refs => {
                let out = self.read(&GitCommand::read([
                    "status",
                    "--porcelain=v2",
                    "-z",
                    "--branch",
                    "--untracked-files=no",
                ]))?;
                parse_status(&out.stdout).map_err(StatusError::from)?
            }
        };
        let refs = self.read(&GitCommand::read([
            "for-each-ref",
            "--format=%(refname)%00%(objectname)",
        ]))?;
        let mut hasher = DefaultHasher::new();
        refs.stdout.hash(&mut hasher);
        let refs_hash = hasher.finish();
        let operation = detect_operation(&self.paths.git_dir);
        let tips = local_tips(&refs.stdout);
        // What Graft's own job moved is not news; anything else that moved is looked at.
        let found = if own {
            Vec::new()
        } else {
            let before = self.state.lock().unwrap().tips.clone();
            before.map_or_else(Vec::new, |before| self.rewritten(&before, &tips))
        };

        let (head, branch) = match &status.head {
            Some(Head::Branch { name, commit }) => (commit.clone(), Some(name.clone())),
            Some(Head::Detached { commit }) => (Some(commit.clone()), None),
            None => (None, None),
        };
        let (upstream, ahead, behind, gone) = match &status.upstream {
            Some(u) => (Some(u.name.clone()), u.ahead, u.behind, u.gone),
            None => (None, 0, 0, false),
        };

        let mut events = Vec::new();
        {
            let mut state = self.state.lock().unwrap();
            let old = state.snapshot.clone();
            for rewrite in found {
                // The first place it was is the one to go back to.
                if !state.rewrites.iter().any(|r| r.branch == rewrite.branch) {
                    state.rewrites.push(rewrite);
                }
            }
            // A branch that holds its old commits again has nothing left to say.
            let settled: Vec<String> = state
                .rewrites
                .iter()
                .filter(|r| {
                    tips.get(&r.branch)
                        .is_some_and(|tip| *tip == r.was || self.holds(tip, &r.was))
                })
                .map(|r| r.branch.clone())
                .collect();
            state.rewrites.retain(|r| !settled.contains(&r.branch));
            state.tips = Some(tips);
            let snapshot = &mut state.snapshot;
            snapshot.head = head;
            snapshot.branch = branch;
            snapshot.upstream = upstream;
            snapshot.ahead = ahead;
            snapshot.behind = behind;
            snapshot.upstream_gone = gone;
            snapshot.operation = operation;
            let changed = (
                &snapshot.head,
                &snapshot.branch,
                &snapshot.upstream,
                snapshot.ahead,
                snapshot.behind,
                snapshot.upstream_gone,
                snapshot.operation,
            ) != (
                &old.head,
                &old.branch,
                &old.upstream,
                old.ahead,
                old.behind,
                old.upstream_gone,
                old.operation,
            ) || refs_hash != state.refs_hash;
            state.refs_hash = refs_hash;
            if changed {
                state.snapshot.refs_version += 1;
            }
            let mut status_changed = false;
            if scope == Scope::Full && status.entries != state.entries.entries {
                state.entries = status;
                state.snapshot.status_version += 1;
                status_changed = true;
            }
            if emit {
                if changed {
                    events.push(Event::SnapshotChanged {
                        root: self.root.clone(),
                        snapshot: state.snapshot.clone(),
                    });
                }
                if status_changed {
                    events.push(Event::StatusChanged {
                        root: self.root.clone(),
                        status_version: state.snapshot.status_version,
                    });
                }
            }
        }
        for event in events {
            (self.sink)(event);
        }
        Ok(())
    }
}

enum Command {
    Changes(Vec<Change>),
    Shown,
    Stop,
}

/// One repository's session.
pub struct Session {
    inner: Arc<Inner>,
    commands: Sender<Command>,
    refresher: Mutex<Option<JoinHandle<()>>>,
}

impl Session {
    fn start(
        root: PathBuf,
        root_in_repo: PathBuf,
        paths: RepoPaths,
        runner: GitRunner,
        sink: EventSink,
        config: SessionConfig,
    ) -> Result<Self, SessionError> {
        let inner = Arc::new(Inner {
            root,
            root_in_repo,
            paths,
            runner,
            queue: RepoQueue::new(),
            sink,
            cancel: CancelToken::new(),
            state: Mutex::new(State {
                tips: None,
                rewrites: Vec::new(),
                snapshot: Snapshot::default(),
                entries: Status::default(),
                refs_hash: 0,
            }),
            refreshing: Mutex::new(()),
        });
        // The first read sets the versions to 1 and tells nobody: the caller gets it from `open`.
        inner.refresh(Scope::Full, false)?;
        let (tx, rx) = mpsc::channel::<Command>();
        let worker = Arc::clone(&inner);
        let handle = thread::Builder::new()
            .name("graft-refresher".to_owned())
            .spawn(move || refresher(&worker, &rx, config))
            .expect("a thread for the refresher");
        Ok(Self {
            inner,
            commands: tx,
            refresher: Mutex::new(Some(handle)),
        })
    }

    pub fn root(&self) -> &Path {
        &self.inner.root
    }

    pub fn paths(&self) -> &RepoPaths {
        &self.inner.paths
    }

    /// The snapshot as of the last refresh.
    pub fn snapshot(&self) -> Snapshot {
        self.inner.state.lock().unwrap().snapshot.clone()
    }

    /// Runs a read-only git command, in parallel with other reads (at most four at once) and with
    /// `GIT_OPTIONAL_LOCKS=0`.
    pub fn read(&self, command: &GitCommand) -> Result<GitOutput, SessionError> {
        if command.access() != Access::Read {
            return Err(SessionError::NotARead);
        }
        Ok(self.inner.read(command)?)
    }

    /// Queues a mutating job: it runs after the jobs queued before it, alone, and the session refreshes when
    /// it is done. The job gets a [`Writer`] for running git in this repository.
    pub fn write<T: Send + 'static>(
        &self,
        job: impl FnOnce(&Writer<'_>) -> T + Send + 'static,
    ) -> Pending<T> {
        self.write_with(&self.inner.cancel.clone(), job)
    }

    /// [`write`](Self::write) with a token of the caller's own: setting it skips the job if it has not
    /// started and stops the git process if it has.
    pub fn write_with<T: Send + 'static>(
        &self,
        cancel: &CancelToken,
        job: impl FnOnce(&Writer<'_>) -> T + Send + 'static,
    ) -> Pending<T> {
        self.write_as("", cancel, job)
    }

    /// [`write_with`](Self::write_with) for a request of the user's: what it ran and what it moved are added to the
    /// operation log under `action`. An empty `action` logs nothing.
    pub fn write_as<T: Send + 'static>(
        &self,
        action: &str,
        cancel: &CancelToken,
        job: impl FnOnce(&Writer<'_>) -> T + Send + 'static,
    ) -> Pending<T> {
        let action = action.to_owned();
        let inner = Arc::clone(&self.inner);
        let token = cancel.clone();
        self.inner.queue.submit(cancel, move || {
            let commands = crate::oplog::Recorder::default();
            let recording = inner.runner.recording(commands.clone());
            let writer = Writer {
                runner: &recording,
                quiet: &inner.runner,
                cwd: &inner.root,
                cancel: &token,
                undid: Cell::new(None),
            };
            // What moved since the last look was not this job's doing.
            let _ = inner.refresh(Scope::Refs, true);
            // The log is a convenience: when it can't be read or written the action runs all the same.
            let refs = || crate::oplog::read_refs(&inner.runner, &inner.root, &inner.cancel).ok();
            // A bisect moves HEAD about on purpose; its own Abort is the way back, so there is nothing to undo.
            // A config value can be a secret, and the log keeps the commands it saw.
            let unlogged = action.is_empty()
                || action.starts_with("graft.bisect.")
                || action.starts_with("graft.config.")
                || action.starts_with("graft.rewrite.");
            let before = if unlogged { None } else { refs() };
            let result = job(&writer);
            let commands = std::mem::take(&mut *commands.lock().unwrap());
            if let (Some(before), false) = (before, commands.is_empty()) {
                if let Some(after) = refs() {
                    let log = crate::oplog::OpLog {
                        paths: &inner.paths,
                    };
                    let of = writer.undid.get();
                    if let Err(error) = log.record(&action, of, &before, &after, commands) {
                        eprintln!("graft: operation log: {error}");
                    }
                }
            }
            // A failed refresh leaves the old snapshot; the next change or `refresh` tries again.
            let _ = inner.refresh_from(Scope::Full, true, true);
            result
        })
    }

    /// Runs several reads as one job, in parallel with other reads (at most four at once), with the
    /// caller's cancel token. Use it for core functions that run more than one git command; every command
    /// must be a read.
    pub fn read_with<T>(&self, cancel: &CancelToken, job: impl FnOnce(&Writer<'_>) -> T) -> T {
        self.inner.queue.read(|| {
            job(&Writer {
                runner: &self.inner.runner,
                quiet: &self.inner.runner,
                cwd: &self.inner.root,
                cancel,
                undid: Cell::new(None),
            })
        })
    }

    /// The branches rewritten from outside since the session opened, until put back or dismissed.
    pub fn rewrites(&self) -> Vec<Rewrite> {
        self.inner.state.lock().unwrap().rewrites.clone()
    }

    pub fn dismiss_rewrite(&self, branch: &str) {
        self.inner
            .state
            .lock()
            .unwrap()
            .rewrites
            .retain(|r| r.branch != branch);
    }

    /// Reads everything again now and reports what changed.
    pub fn refresh(&self) -> Result<Snapshot, SessionError> {
        self.inner.refresh(Scope::Full, true)?;
        Ok(self.snapshot())
    }

    /// The host reports changed paths (`fs.changed`): absolute, or relative to the root.
    pub fn on_fs_changed(&self, paths: &[PathBuf]) {
        let changes: Vec<Change> = paths
            .iter()
            .map(|p| {
                // Paths come spelled as the host knows the root, which may differ from git's spelling.
                let path = match p.strip_prefix(&self.inner.root) {
                    Ok(rest) => self.inner.root_in_repo.join(rest),
                    Err(_) if p.is_relative() => self.inner.root_in_repo.join(p),
                    Err(_) => p.clone(),
                };
                classify_change(&path, &self.inner.paths)
            })
            .filter(|c| *c != Change::Ignore)
            .collect();
        if !changes.is_empty() {
            let _ = self.commands.send(Command::Changes(changes));
        }
    }

    /// The view is visible again: whatever may have gone stale is read now.
    pub fn on_shown(&self) {
        let _ = self.commands.send(Command::Shown);
    }

    /// Stops the refresher and the write queue (queued jobs finish) and cancels running git processes.
    pub fn close(&self) {
        let _ = self.commands.send(Command::Stop);
        if let Some(handle) = self.refresher.lock().unwrap().take() {
            let _ = handle.join();
        }
        self.inner.queue.close();
        self.inner.cancel.cancel();
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.close();
    }
}

/// What a job runs git with: the runner, the repository's folder and the job's cancel token. Reads get one
/// from [`Session::read_with`] and must only run reading commands.
pub struct Writer<'a> {
    runner: &'a GitRunner,
    cwd: &'a Path,
    cancel: &'a CancelToken,
    quiet: &'a GitRunner,
    undid: Cell<Option<u64>>,
}

impl Writer<'_> {
    /// Runs git without noting it in the operation log: Graft's own bookkeeping, such as a snapshot.
    pub fn quiet_runner(&self) -> &GitRunner {
        self.quiet
    }

    /// The log entry this job undid or redid.
    pub fn undid(&self, id: u64) {
        self.undid.set(Some(id));
    }

    pub fn run(&self, command: &GitCommand) -> Result<GitOutput, GitError> {
        self.runner.run(command, self.cwd, self.cancel)
    }

    pub fn runner(&self) -> &GitRunner {
        self.runner
    }

    pub fn cwd(&self) -> &Path {
        self.cwd
    }

    pub fn cancel_token(&self) -> &CancelToken {
        self.cancel
    }
}

/// `for-each-ref`'s local branches, by short name.
fn local_tips(refs: &[u8]) -> HashMap<String, String> {
    String::from_utf8_lossy(refs)
        .lines()
        .filter_map(|line| line.split_once('\0'))
        .filter_map(|(name, id)| {
            Some((name.strip_prefix("refs/heads/")?.to_owned(), id.to_owned()))
        })
        .collect()
}

/// The refresher thread: refs and operation changes at once, status changes after a quiet moment.
fn refresher(inner: &Inner, commands: &mpsc::Receiver<Command>, config: SessionConfig) {
    // When the pending status read is due, and the latest it may be pushed back to.
    let mut due: Option<(Instant, Instant)> = None;
    loop {
        let command = match due {
            Some((at, _)) => {
                match commands.recv_timeout(at.saturating_duration_since(Instant::now())) {
                    Ok(command) => Some(command),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
            None => match commands.recv() {
                Ok(command) => Some(command),
                Err(_) => return,
            },
        };
        match command {
            None => {
                due = None;
                let _ = inner.refresh(Scope::Full, true);
            }
            Some(Command::Stop) => return,
            Some(Command::Shown) => {
                due = None;
                let _ = inner.refresh(Scope::Full, true);
            }
            Some(Command::Changes(changes)) => {
                if changes
                    .iter()
                    .any(|c| matches!(c, Change::Refs | Change::Operation))
                {
                    let _ = inner.refresh(Scope::Refs, true);
                }
                if changes.contains(&Change::Status) {
                    let now = Instant::now();
                    let latest = due.map_or(now + config.status_max_wait, |(_, latest)| latest);
                    due = Some(((now + config.status_debounce).min(latest), latest));
                }
            }
        }
    }
}

// --------------------------------------------------------------- registry

/// What `open` found.
pub struct Opened {
    pub git_version: String,
    /// `None` when the root is not inside a git repository.
    pub session: Option<Arc<Session>>,
}

/// The open sessions, one per project root (and per worktree or submodule opened on its own).
pub struct Sessions {
    runner: GitRunner,
    sink: EventSink,
    config: SessionConfig,
    open: Mutex<HashMap<PathBuf, Arc<Session>>>,
}

impl Sessions {
    /// The git the sessions run, for a read that needs no session.
    pub fn runner(&self) -> &GitRunner {
        &self.runner
    }

    pub fn new(runner: GitRunner, sink: EventSink, config: SessionConfig) -> Self {
        Self {
            runner,
            sink,
            config,
            open: Mutex::new(HashMap::new()),
        }
    }

    /// Opens `root`, or returns its session when it is open already.
    pub fn open(&self, root: &Path) -> Result<Opened, SessionError> {
        let cancel = CancelToken::new();
        let text = self
            .runner
            .run(&GitCommand::read(["--version"]), root, &cancel)?;
        let git_version = String::from_utf8_lossy(&text.stdout).trim().to_owned();
        match parse_git_version(&git_version) {
            Some(found) if found >= MIN_GIT => {}
            _ => return Err(SessionError::GitTooOld { found: git_version }),
        }
        if let Some(existing) = self.open.lock().unwrap().get(root) {
            return Ok(Opened {
                git_version,
                session: Some(Arc::clone(existing)),
            });
        }
        let located = self.runner.run(
            &GitCommand::read([
                "rev-parse",
                "--path-format=absolute",
                "--show-toplevel",
                "--absolute-git-dir",
                "--git-common-dir",
                "--show-prefix",
            ]),
            root,
            &cancel,
        );
        let out = match located {
            Ok(out) => out,
            Err(GitError::Failed { stderr, .. })
                if String::from_utf8_lossy(&stderr).contains("not a git repository") =>
            {
                return Ok(Opened {
                    git_version,
                    session: None,
                });
            }
            Err(e) => return Err(e.into()),
        };
        let text = String::from_utf8_lossy(&out.stdout);
        let mut lines = text.lines();
        let (Some(top), Some(git_dir), Some(common), Some(prefix)) =
            (lines.next(), lines.next(), lines.next(), lines.next())
        else {
            return Err(GitError::Io(std::io::Error::other("rev-parse printed too little")).into());
        };
        let paths = RepoPaths {
            top_level: PathBuf::from(top),
            git_dir: PathBuf::from(git_dir),
            common_dir: PathBuf::from(common),
        };
        // Where `root` is inside the repository, as git spells it (empty at the top).
        let root_in_repo = paths.top_level.join(prefix.trim_end_matches('/'));
        let session = Arc::new(Session::start(
            root.to_path_buf(),
            root_in_repo,
            paths,
            self.runner.clone(),
            Arc::clone(&self.sink),
            self.config,
        )?);
        self.open
            .lock()
            .unwrap()
            .insert(root.to_path_buf(), Arc::clone(&session));
        Ok(Opened {
            git_version,
            session: Some(session),
        })
    }

    /// Every open session.
    pub fn all(&self) -> Vec<Arc<Session>> {
        self.open.lock().unwrap().values().cloned().collect()
    }

    /// Closes every session.
    pub fn close_all(&self) {
        let sessions: Vec<_> = self.open.lock().unwrap().drain().map(|(_, s)| s).collect();
        for session in sessions {
            session.close();
        }
    }

    pub fn get(&self, root: &Path) -> Option<Arc<Session>> {
        self.open.lock().unwrap().get(root).cloned()
    }

    /// Closes the session of `root`, if it is open.
    pub fn close(&self, root: &Path) {
        let session = self.open.lock().unwrap().remove(root);
        if let Some(session) = session {
            session.close();
        }
    }
}
