// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Fetch, pull and push (Sync, ADR-6), with git's progress read from stderr as it arrives.
//!
//! * **Fetch** is `fetch --prune`, for every remote or one, and optionally the submodules on demand.
//! * **Pull** takes one of three modes, `--ff-only`, `--rebase` or `--no-rebase`, never git's own default, so a
//!   pull never stops to ask how to reconcile. [`configured_pull_mode`] reads `pull.rebase` / `pull.ff` for the
//!   caller that wants to follow them.
//! * **Push** forces only with `--force-with-lease --force-if-includes`. Nothing here can build a plain
//!   `--force`: there is no such option, and a refspec that starts with `+` (git's own force marker) is
//!   refused.
//!
//! Failures that the screens treat apart are told apart: a push git or the server refused
//! ([`SyncError::Rejected`], with the server's own messages), a pull that cannot fast-forward, a dirty working
//! tree, and a credential failure. Everything else stays a [`GitError`] with git's stderr.
//!
//! All of these but the reads are mutating calls: the caller holds the repository's write queue (ADR-3).

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use regex::Regex;

use crate::git::{CancelToken, GitCommand, GitError, GitOutput, GitRunner};

// ---------------------------------------------------------------- progress

/// One progress report from git's stderr, such as `Receiving objects:  45% (45/100), 1.2 MiB | 1.0 MiB/s`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    /// `Receiving objects`, `Resolving deltas`, `Counting objects`, `Compressing objects`, …
    pub phase: String,
    /// The other side of the connection reported it (`remote: …`).
    pub remote: bool,
    pub percent: Option<u8>,
    pub done: Option<u64>,
    pub total: Option<u64>,
    /// The rest of the line (`1.2 MiB | 1.0 MiB/s`), unparsed.
    pub detail: String,
    /// The phase is finished (`, done.`).
    pub finished: bool,
}

fn progress_line() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"^(?P<remote>remote: )?(?P<phase>[A-Z][A-Za-z ]+): +(?:(?P<pct>\d+)% \((?P<done>\d+)/(?P<total>\d+)\)|(?P<count>\d+))(?P<rest>.*)$",
        )
        .unwrap()
    })
}

/// Reads one line of stderr as progress; `None` for any other line (`From …`, ` * branch`, errors).
pub fn parse_progress_line(line: &str) -> Option<Progress> {
    let caps = progress_line().captures(line.trim_end())?;
    let rest = caps["rest"].trim_start_matches(',').trim().to_owned();
    let finished = rest.ends_with("done.") || rest.contains(", done");
    let detail = rest
        .trim_end_matches('.')
        .trim_end_matches("done")
        .trim_end_matches(',')
        .trim()
        .to_owned();
    let number = |name: &str| caps.name(name).and_then(|m| m.as_str().parse::<u64>().ok());
    Some(Progress {
        phase: caps["phase"].to_owned(),
        remote: caps.name("remote").is_some(),
        percent: number("pct").map(|p| p.min(100) as u8),
        done: number("done").or_else(|| number("count")),
        total: number("total"),
        detail,
        finished,
    })
}

/// Splits a stream of stderr chunks into lines (git ends progress lines with `\r`, the rest with `\n`) and
/// parses the progress ones. A line cut by a chunk boundary is held until it is complete.
#[derive(Debug, Default)]
pub struct ProgressParser {
    pending: Vec<u8>,
}

impl ProgressParser {
    pub fn feed(&mut self, chunk: &[u8]) -> Vec<Progress> {
        let mut out = Vec::new();
        for &b in chunk {
            if b == b'\r' || b == b'\n' {
                if !self.pending.is_empty() {
                    let line = String::from_utf8_lossy(&self.pending).into_owned();
                    out.extend(parse_progress_line(&line));
                    self.pending.clear();
                }
            } else {
                self.pending.push(b);
            }
        }
        out
    }
}

type ProgressFn = Arc<dyn Fn(Progress) + Send + Sync>;

fn run_with_progress(
    runner: &GitRunner,
    cwd: &Path,
    command: &GitCommand,
    cancel: &CancelToken,
    on_progress: Option<ProgressFn>,
) -> Result<GitOutput, SyncError> {
    let result = match on_progress {
        Some(callback) => {
            let parser = Mutex::new(ProgressParser::default());
            runner.run_with_stderr(command, cwd, cancel, move |chunk| {
                let reports = parser.lock().unwrap().feed(chunk);
                for report in reports {
                    callback(report);
                }
            })
        }
        None => runner.run(command, cwd, cancel),
    };
    result.map_err(SyncError::from_git)
}

// ------------------------------------------------------------------ errors

/// Why a push ref was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RejectionKind {
    /// The remote has commits this branch lacks (`non-fast-forward`, `fetch first`).
    NonFastForward,
    /// `--force-with-lease`: the remote branch is not where this clone last saw it (`stale info`).
    StaleLease,
    /// `--force-if-includes`: a commit fetched from the remote is not in the branch being pushed.
    RemoteUpdated,
    /// A tag that exists already.
    TagExists,
    /// The server refused it (a hook, a protected branch): see [`Rejection::reason`].
    RemoteRejected,
    Other,
}

/// One ref git or the server refused to update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rejection {
    pub local_ref: String,
    pub remote_ref: String,
    pub kind: RejectionKind,
    /// Git's reason in parentheses, such as `non-fast-forward` or `pre-receive hook declined`.
    pub reason: String,
}

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error(transparent)]
    Git(GitError),
    /// The push was refused for these refs. `server_messages` are the lines the server sent (`remote: …`),
    /// verbatim, for a protected-branch message.
    #[error("the push was rejected: {}", .refs.iter().map(|r| r.reason.as_str()).collect::<Vec<_>>().join(", "))]
    Rejected {
        refs: Vec<Rejection>,
        server_messages: Vec<String>,
    },
    /// `pull --ff-only` and the branches have diverged.
    #[error("the branch cannot be fast-forwarded")]
    NotFastForward,
    /// A pull needs a clean working tree, or its changes would be overwritten (offer `--autostash`).
    #[error("local changes are in the way")]
    DirtyWorktree,
    /// A credential, passphrase, host key or key was refused or could not be asked for.
    #[error("authentication failed")]
    Auth { stderr: String },
    /// An argument that git would read as an option or a force marker.
    #[error("not a plain remote or ref name: {0}")]
    InvalidName(String),
}

impl SyncError {
    /// Sorts a failed git call into the cases the screens handle separately.
    pub fn from_git(error: GitError) -> Self {
        let GitError::Failed { stderr, .. } = &error else {
            return SyncError::Git(error);
        };
        let text = String::from_utf8_lossy(stderr).into_owned();
        let rejections = parse_rejections(&text);
        if !rejections.is_empty() {
            let server_messages = text
                .lines()
                .filter_map(|l| l.strip_prefix("remote: "))
                .map(|l| l.trim_end().to_owned())
                .collect();
            return SyncError::Rejected {
                refs: rejections,
                server_messages,
            };
        }
        if text.contains("Not possible to fast-forward")
            || text.contains("not possible to fast-forward")
        {
            return SyncError::NotFastForward;
        }
        if text.contains("You have unstaged changes")
            || text.contains("Please commit or stash them")
            || text.contains("would be overwritten by merge")
            || text.contains("cannot pull with rebase")
        {
            return SyncError::DirtyWorktree;
        }
        if [
            "Permission denied (publickey",
            "Authentication failed",
            "could not read Username",
            "could not read Password",
            "terminal prompts disabled",
            "Host key verification failed",
        ]
        .iter()
        .any(|needle| text.contains(needle))
        {
            return SyncError::Auth { stderr: text };
        }
        SyncError::Git(error)
    }
}

fn rejection_line() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^\s*! +\[(?P<what>rejected|remote rejected)\] +(?P<local>\S+) -> (?P<remote>\S+)(?: \((?P<reason>.*)\))?$")
            .unwrap()
    })
}

/// The refused refs in a push's stderr (` ! [rejected]        main -> main (non-fast-forward)`).
pub fn parse_rejections(stderr: &str) -> Vec<Rejection> {
    stderr
        .lines()
        .filter_map(|line| {
            let caps = rejection_line().captures(line.trim_end())?;
            let reason = caps.name("reason").map_or("", |m| m.as_str()).to_owned();
            let kind = if &caps["what"] == "remote rejected" {
                RejectionKind::RemoteRejected
            } else if reason.contains("stale info") {
                RejectionKind::StaleLease
            } else if reason.contains("remote ref updated since checkout") {
                RejectionKind::RemoteUpdated
            } else if reason.contains("already exists") {
                RejectionKind::TagExists
            } else if ["non-fast-forward", "fetch first", "needs force"]
                .iter()
                .any(|r| reason.contains(r))
            {
                RejectionKind::NonFastForward
            } else {
                RejectionKind::Other
            };
            Some(Rejection {
                local_ref: caps["local"].to_owned(),
                remote_ref: caps["remote"].to_owned(),
                kind,
                reason,
            })
        })
        .collect()
}

/// A remote or ref name that cannot be mistaken for an option or git's `+` force marker.
fn plain(name: &str) -> Result<&str, SyncError> {
    if name.is_empty()
        || name.starts_with('-')
        || name.starts_with('+')
        || name.contains(['\0', '\n'])
    {
        return Err(SyncError::InvalidName(name.to_owned()));
    }
    Ok(name)
}

// ------------------------------------------------------------------- fetch

/// What to fetch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FetchRequest {
    /// One remote; `None` fetches all of them (the default).
    pub remote: Option<String>,
    /// Fetch what changed inside submodules too (`--recurse-submodules=on-demand`).
    pub submodules: bool,
}

/// `git fetch --prune --progress [--all | <remote>] [--recurse-submodules=on-demand]`.
pub fn fetch_command(request: &FetchRequest) -> Result<GitCommand, SyncError> {
    let mut args: Vec<String> = ["fetch", "--prune", "--progress"].map(String::from).into();
    if request.submodules {
        args.push("--recurse-submodules=on-demand".to_owned());
    }
    match &request.remote {
        Some(remote) => args.push(plain(remote)?.to_owned()),
        None => args.push("--all".to_owned()),
    }
    Ok(GitCommand::write(args))
}

pub fn fetch(
    runner: &GitRunner,
    cwd: &Path,
    request: &FetchRequest,
    cancel: &CancelToken,
    on_progress: Option<ProgressFn>,
) -> Result<GitOutput, SyncError> {
    run_with_progress(runner, cwd, &fetch_command(request)?, cancel, on_progress)
}

// -------------------------------------------------------------------- pull

/// How a pull reconciles diverged branches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PullMode {
    /// Only fast-forward; refuse when the branches have diverged.
    FastForwardOnly,
    /// Replay local commits on top (`--rebase`).
    Rebase,
    /// Merge (`--no-rebase`).
    Merge,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PullRequest {
    pub mode: PullMode,
    /// Stash local changes around the pull (`--autostash`).
    pub auto_stash: bool,
    /// The remote and branch; `None` uses the branch's upstream.
    pub remote: Option<String>,
    pub branch: Option<String>,
}

impl PullRequest {
    pub fn new(mode: PullMode) -> Self {
        Self {
            mode,
            auto_stash: false,
            remote: None,
            branch: None,
        }
    }
}

pub fn pull_command(request: &PullRequest) -> Result<GitCommand, SyncError> {
    let mut args = vec!["pull".to_owned(), "--progress".to_owned()];
    args.push(
        match request.mode {
            PullMode::FastForwardOnly => "--ff-only",
            PullMode::Rebase => "--rebase",
            PullMode::Merge => "--no-rebase",
        }
        .to_owned(),
    );
    if request.auto_stash {
        args.push("--autostash".to_owned());
    }
    if let Some(remote) = &request.remote {
        args.push(plain(remote)?.to_owned());
        if let Some(branch) = &request.branch {
            args.push(plain(branch)?.to_owned());
        }
    }
    Ok(GitCommand::write(args))
}

pub fn pull(
    runner: &GitRunner,
    cwd: &Path,
    request: &PullRequest,
    cancel: &CancelToken,
    on_progress: Option<ProgressFn>,
) -> Result<GitOutput, SyncError> {
    run_with_progress(runner, cwd, &pull_command(request)?, cancel, on_progress)
}

/// The mode the user's git config asks for: `pull.rebase` first, then `pull.ff`. `None` when neither says,
/// which is when Graft asks once per repository.
pub fn configured_pull_mode(
    runner: &GitRunner,
    cwd: &Path,
    cancel: &CancelToken,
) -> Result<Option<PullMode>, GitError> {
    let get = |key: &str| -> Result<Option<String>, GitError> {
        match runner.run(&GitCommand::read(["config", "--get", key]), cwd, cancel) {
            Ok(out) => Ok(Some(
                String::from_utf8_lossy(&out.stdout).trim().to_lowercase(),
            )),
            // `config --get` exits 1 for a key that is not set.
            Err(GitError::Failed { code: Some(1), .. }) => Ok(None),
            Err(e) => Err(e),
        }
    };
    if let Some(value) = get("pull.rebase")? {
        return Ok(match value.as_str() {
            "false" | "no" | "off" | "0" => Some(PullMode::Merge),
            "" => None,
            _ => Some(PullMode::Rebase),
        });
    }
    Ok(match get("pull.ff")?.as_deref() {
        Some("only") => Some(PullMode::FastForwardOnly),
        Some("false" | "no" | "off" | "0") => Some(PullMode::Merge),
        _ => None,
    })
}

// -------------------------------------------------------------------- push

/// What a push sends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PushTarget {
    /// The current branch (`HEAD`), or a named branch.
    Branch(Option<String>),
    /// One tag.
    Tag(String),
    /// Delete a branch on the remote.
    DeleteBranch(String),
    /// Every tag (`--tags`).
    AllTags,
    /// Delete a tag on the remote.
    DeleteTag(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushRequest {
    pub remote: String,
    pub target: PushTarget,
    /// Set the upstream (`-u`), as a first push does.
    pub set_upstream: bool,
    /// Overwrite the remote branch, but only if it is where this clone last saw it and its tip is in this
    /// branch's history: `--force-with-lease --force-if-includes`. There is no plain force.
    pub force_with_lease: bool,
    /// Also push the annotated tags that point into what is pushed (`--follow-tags`).
    pub follow_tags: bool,
    /// For a deletion: the commit the remote branch must still be at (`--force-with-lease=<ref>:<commit>`).
    pub expected: Option<String>,
}

impl PushRequest {
    pub fn branch(remote: impl Into<String>) -> Self {
        Self {
            remote: remote.into(),
            target: PushTarget::Branch(None),
            set_upstream: false,
            force_with_lease: false,
            follow_tags: false,
            expected: None,
        }
    }
}

pub fn push_command(request: &PushRequest) -> Result<GitCommand, SyncError> {
    let mut args = vec!["push".to_owned(), "--progress".to_owned()];
    if request.set_upstream {
        args.push("-u".to_owned());
    }
    if request.force_with_lease {
        args.push("--force-with-lease".to_owned());
        args.push("--force-if-includes".to_owned());
    }
    if request.follow_tags {
        args.push("--follow-tags".to_owned());
    }
    match &request.target {
        PushTarget::DeleteBranch(name) => {
            if let Some(commit) = &request.expected {
                args.push(format!(
                    "--force-with-lease=refs/heads/{}:{}",
                    plain(name)?,
                    plain(commit)?
                ));
            }
            args.push("--delete".to_owned());
        }
        PushTarget::DeleteTag(_) => args.push("--delete".to_owned()),
        PushTarget::AllTags => args.push("--tags".to_owned()),
        PushTarget::Branch(_) | PushTarget::Tag(_) => {}
    }
    args.push(plain(&request.remote)?.to_owned());
    match &request.target {
        PushTarget::Branch(None) => {}
        PushTarget::Branch(Some(name)) | PushTarget::DeleteBranch(name) => {
            args.push(plain(name)?.to_owned());
        }
        PushTarget::Tag(name) | PushTarget::DeleteTag(name) => {
            args.push(format!("refs/tags/{}", plain(name)?));
        }
        PushTarget::AllTags => {}
    }
    Ok(GitCommand::write(args))
}

pub fn push(
    runner: &GitRunner,
    cwd: &Path,
    request: &PushRequest,
    cancel: &CancelToken,
    on_progress: Option<ProgressFn>,
) -> Result<GitOutput, SyncError> {
    run_with_progress(runner, cwd, &push_command(request)?, cancel, on_progress)
}
