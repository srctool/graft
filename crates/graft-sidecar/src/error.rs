// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! JSON-RPC errors: the shared ranges, plus Graft's codes in `data.code` (Sidecar Protocol, Conventions).
//!
//! | `error.code` | Meaning | `data.code` |
//! |---|---|---|
//! | -32602 | invalid parameters | `GRAFT-S-PARAMS-INVALID` |
//! | -32001 | cancelled | `GRAFT-S-REQUEST-CANCELLED` |
//! | -32002 | not found: no session for the root, no such branch | `GRAFT-S-SESSION-NOTOPEN`, `GIT-R-REF-NOTFOUND` |
//! | -32003 | conflict: the branch exists, the selection is stale | `GIT-R-BRANCH-EXISTS`, `GIT-S-STAGE-STALE` |
//! | -32004 | the host could not place a `croft://` root, or did not answer | `GRAFT-S-ROOT-UNRESOLVED` |
//! | -32010 | a commit guard blocks | `GIT-C-COMMIT-GUARD` (`data.findings`) |
//! | -32011 | a push was rejected | `GIT-R-PUSH-REJ` (`data.rejections`) |
//! | -32012 | local changes are in the way | `GIT-R-WORKTREE-DIRTY` |
//! | -32013 | authentication failed | `GIT-R-AUTH-FAIL` |
//! | -32014 | cannot fast-forward | `GIT-R-PULL-NOFF` |
//! | -32015 | not a valid name | `GIT-R-REF-INVALID` |
//! | -32016 | nothing to commit, or no message | `GIT-C-COMMIT-NOTHING`, `GIT-C-COMMIT-NOMSG` |
//! | -32017 | cannot be staged in parts | `GIT-S-STAGE-UNSUPPORTED`, `GIT-S-STAGE-NEWLINE` |
//! | -32018 | the branch is in another worktree | `GIT-R-BRANCH-OTHERWT` |
//! | -32019 | git failed or its output was not understood | `GIT-X-RUN-FAIL`, `GIT-X-PARSE-FAIL`, `GIT-R-REPO-UNTRUSTED` (`data.command`) |
//! | -32020 | git is missing or too old | `GIT-X-GIT-OLD`, `GIT-X-GIT-SPAWN` |
//! | -32021 | a file cannot be shown as text | `GRAFT-S-FILE-NOTAFILE`, `GRAFT-S-FILE-NOTIMAGE`, `GRAFT-S-FILE-NOTTEXT`, `GRAFT-S-FILE-TOOLARGE` (`data.size`, `data.limit`) |
//! | -32030 | the hosting account cannot be used | `GRAFT-S-HOSTING-BADTOKEN`, `-NETWORK`, `-DENIED`, `-NOKEYCHAIN`, `-NOGH`, `-GITHUB` (a status in `data.status`), `-SIGNEDOUT`, `-RATELIMIT` (`data.resetsAt`), `-FORBIDDEN` (`data.sso`), `-NOTFOUND`, `-NOTTEXT`, `-TOOLARGE`, `-CANCELLED` |
//!
//! `data.detail` holds the argv, the exit code and the redacted stderr, for logs and **Show output**; the
//! message is safe to show.

use std::sync::OnceLock;

use graft_core::branch::BranchError;
use graft_core::changelists::ChangelistError;
use graft_core::commit::CommitError;
use graft_core::diff::DiffError;
use graft_core::file::FileError;
use graft_core::git::GitError;
use graft_core::guard::{Finding, GuardError, Severity};
use graft_core::history::HistoryError;
use graft_core::log::LogError;
use graft_core::queue::QueueError;
use graft_core::session::SessionError;
use graft_core::stage::StageError;
use graft_core::status::StatusError;
use graft_core::sync::{RejectionKind, SyncError};
use regex::Regex;
use serde_json::{json, Value};

use crate::wire::path_fields;

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;
pub const CANCELLED: i64 = -32001;
pub const NOT_FOUND: i64 = -32002;
pub const CONFLICT: i64 = -32003;
pub const GUARD_BLOCKED: i64 = -32010;
pub const PUSH_REJECTED: i64 = -32011;
pub const DIRTY_WORKTREE: i64 = -32012;
pub const AUTH_FAILED: i64 = -32013;
pub const NOT_FAST_FORWARD: i64 = -32014;
pub const INVALID_NAME: i64 = -32015;
pub const NOTHING_TO_COMMIT: i64 = -32016;
pub const CANNOT_STAGE_IN_PARTS: i64 = -32017;
pub const IN_OTHER_WORKTREE: i64 = -32018;
pub const GIT_FAILED: i64 = -32019;
pub const GIT_UNAVAILABLE: i64 = -32020;
pub const FILE_NOT_TEXT: i64 = -32021;
pub const HOSTING_UNUSABLE: i64 = -32030;

/// An error as it goes on the wire.
#[derive(Clone, Debug, PartialEq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    pub data: Value,
}

impl RpcError {
    pub fn new(code: i64, graft_code: &str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: json!({ "code": graft_code }),
        }
    }

    pub fn with(mut self, key: &str, value: Value) -> Self {
        self.data[key] = value;
        self
    }

    pub fn params(message: impl Into<String>) -> Self {
        Self::new(INVALID_PARAMS, "GRAFT-S-PARAMS-INVALID", message)
    }

    pub fn not_open(root: &str) -> Self {
        Self::new(
            NOT_FOUND,
            "GRAFT-S-SESSION-NOTOPEN",
            "That folder is not open in Graft, or it is not a Git repository.",
        )
        .with("detail", json!({ "root": root }))
    }

    pub fn cancelled() -> Self {
        Self::new(CANCELLED, "GRAFT-S-REQUEST-CANCELLED", "Cancelled.")
    }

    pub fn internal(what: &str) -> Self {
        Self::new(
            INTERNAL_ERROR,
            "GRAFT-S-INTERNAL-FAIL",
            "Something went wrong inside Graft.",
        )
        .with("detail", json!(what))
    }

    pub fn method_not_found(method: &str) -> Self {
        Self::new(
            METHOD_NOT_FOUND,
            "GRAFT-S-METHOD-NOTFOUND",
            format!("No method named {method}."),
        )
    }

    pub fn to_json(&self) -> Value {
        // Croft reads `data.detail` as text, and drops the whole of `data`, Graft's code included, when it isn't.
        let mut data = self.data.clone();
        if let Some(detail) = data
            .get_mut("detail")
            .filter(|d| !d.is_string() && !d.is_null())
        {
            *detail = Value::String(serde_json::to_string_pretty(detail).unwrap_or_default());
        }
        json!({ "code": self.code, "message": self.message, "data": data })
    }
}

fn token_in_url() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\b([a-z][a-z0-9+.-]*)://[^/\s@]*@").unwrap())
}

fn token_by_shape() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\b(?:gh[pousr]_[A-Za-z0-9]{8,}|github_pat_[A-Za-z0-9_]{8,})").unwrap()
    })
}

/// Hides credentials in text that may go to a log or to the view: `user:token@` in a URL, and the shapes of
/// GitHub tokens.
pub fn redact(text: &str) -> String {
    let text = token_in_url().replace_all(text, "$1://***@");
    token_by_shape().replace_all(&text, "***").into_owned()
}

fn git_detail(args: &[std::ffi::OsString], code: Option<i32>, stderr: &[u8]) -> Value {
    json!({
        "argv": args.iter().map(|a| redact(&a.to_string_lossy())).collect::<Vec<_>>(),
        "exitCode": code,
        "stderr": redact(&String::from_utf8_lossy(stderr)),
    })
}

impl From<&GitError> for RpcError {
    fn from(error: &GitError) -> Self {
        match error {
            GitError::Cancelled => RpcError::cancelled(),
            GitError::Failed { args, code, stderr } if error.untrusted().is_some() => {
                let command = error.untrusted().and_then(|u| u.command);
                let message = match &command {
                    Some(command) => format!(
                        "Git won't open this folder because another user owns it. If you trust it, run: {command}"
                    ),
                    None => "Git won't open this folder because another user owns it. Show the output for what \
                             it said."
                        .to_owned(),
                };
                let out = RpcError::new(GIT_FAILED, "GIT-R-REPO-UNTRUSTED", message)
                    .with("detail", git_detail(args, *code, stderr));
                match command {
                    Some(command) => out.with("command", json!(command)),
                    None => out,
                }
            }
            GitError::Failed { args, code, stderr } => RpcError::new(
                GIT_FAILED,
                "GIT-X-RUN-FAIL",
                "Git could not do that. Show the output for what it said.",
            )
            .with("detail", git_detail(args, *code, stderr)),
            GitError::Spawn(e) => RpcError::new(
                GIT_UNAVAILABLE,
                "GIT-X-GIT-SPAWN",
                "Git could not be started. Check that it is installed.",
            )
            .with("detail", json!(e.to_string())),
            GitError::Io(e) => RpcError::new(GIT_FAILED, "GIT-X-RUN-IO", "Talking to Git failed.")
                .with("detail", json!(e.to_string())),
        }
    }
}

impl From<GitError> for RpcError {
    fn from(error: GitError) -> Self {
        (&error).into()
    }
}

fn parse_failure(what: &str) -> RpcError {
    RpcError::new(
        GIT_FAILED,
        "GIT-X-PARSE-FAIL",
        "Git printed something Graft did not understand.",
    )
    .with("detail", json!(what))
}

impl From<graft_core::git::ParseError> for RpcError {
    fn from(error: graft_core::git::ParseError) -> Self {
        parse_failure(&error.0)
    }
}

impl From<StatusError> for RpcError {
    fn from(error: StatusError) -> Self {
        match error {
            StatusError::Git(e) => e.into(),
            StatusError::Parse(e) => e.into(),
        }
    }
}

impl From<DiffError> for RpcError {
    fn from(error: DiffError) -> Self {
        match error {
            DiffError::Git(e) => e.into(),
            DiffError::Parse(e) => e.into(),
        }
    }
}

impl From<FileError> for RpcError {
    fn from(error: FileError) -> Self {
        match error {
            FileError::Git(e) => e.into(),
            FileError::NotFound => RpcError::new(
                NOT_FOUND,
                "GIT-R-FILE-NOTFOUND",
                "That file is not there on this side.",
            ),
            FileError::NotAFile => RpcError::new(
                FILE_NOT_TEXT,
                "GRAFT-S-FILE-NOTAFILE",
                "That is not a regular file (a folder, a link or a submodule).",
            ),
            FileError::NotText => RpcError::new(
                FILE_NOT_TEXT,
                "GRAFT-S-FILE-NOTTEXT",
                "That file is not UTF-8 text.",
            ),
            FileError::TooLarge { size, limit } => RpcError::new(
                FILE_NOT_TEXT,
                "GRAFT-S-FILE-TOOLARGE",
                "That file is too large to preview.",
            )
            .with("size", json!(size))
            .with("limit", json!(limit)),
            // The system's message can name a path outside the repository; the log has the detail.
            FileError::Io(e) => RpcError::new(
                GIT_FAILED,
                "GRAFT-S-FILE-READFAIL",
                "Could not read that file.",
            )
            .with("detail", json!(e.kind().to_string())),
        }
    }
}

impl From<LogError> for RpcError {
    fn from(error: LogError) -> Self {
        match error {
            LogError::Git(e) => e.into(),
            LogError::Parse(e) => e.into(),
        }
    }
}

impl From<GuardError> for RpcError {
    fn from(error: GuardError) -> Self {
        match error {
            GuardError::Git(e) => e.into(),
            GuardError::Diff(e) => e.into(),
        }
    }
}

impl From<StageError> for RpcError {
    fn from(error: StageError) -> Self {
        match error {
            StageError::Git(e) => e.into(),
            StageError::UnknownId(_) => RpcError::new(
                CONFLICT,
                "GIT-S-STAGE-STALE",
                "The file changed since you selected those lines. Select them again.",
            ),
            StageError::Unsupported => RpcError::new(
                CANNOT_STAGE_IN_PARTS,
                "GIT-S-STAGE-UNSUPPORTED",
                "Only a changed text file can be staged in parts. Stage the whole file instead.",
            ),
            StageError::MissingNewline => RpcError::new(
                CANNOT_STAGE_IN_PARTS,
                "GIT-S-STAGE-NEWLINE",
                "That selection would leave a line without its newline before more lines. Select the whole hunk.",
            ),
        }
    }
}

impl From<CommitError> for RpcError {
    fn from(error: CommitError) -> Self {
        match error {
            CommitError::Git(e) => e.into(),
            CommitError::EmptyMessage => RpcError::new(
                NOTHING_TO_COMMIT,
                "GIT-C-COMMIT-NOMSG",
                "Write a commit message first.",
            ),
            CommitError::NothingStaged => RpcError::new(
                NOTHING_TO_COMMIT,
                "GIT-C-COMMIT-NOTHING",
                "Nothing is staged. Stage some changes to commit them.",
            ),
        }
    }
}

impl From<HistoryError> for RpcError {
    fn from(error: HistoryError) -> Self {
        match error {
            HistoryError::Git(e) => e.into(),
            HistoryError::Parse(e) => e.into(),
            HistoryError::Io(_) => RpcError::internal("local history could not write its index"),
            HistoryError::NewerFormat => RpcError::new(
                CONFLICT,
                "GIT-R-HISTORY-NEWER",
                "This repository's local history was written by a newer Graft.",
            ),
            HistoryError::Unknown => RpcError::new(
                NOT_FOUND,
                "GIT-R-HISTORY-NOTFOUND",
                "That snapshot is no longer in the local history.",
            ),
            HistoryError::TooLarge => RpcError::new(
                CONFLICT,
                "GIT-R-HISTORY-TOOLARGE",
                "A file is too large to back up, so nothing was discarded.",
            ),
            HistoryError::NotAFile => RpcError::params("only files can be discarded, not folders"),
        }
    }
}

impl From<ChangelistError> for RpcError {
    fn from(error: ChangelistError) -> Self {
        let conflict = |code, text: &str| RpcError::new(CONFLICT, code, text);
        match error {
            ChangelistError::Git(e) => e.into(),
            ChangelistError::Io(_) => RpcError::internal("the changelists could not be written"),
            ChangelistError::NewerFormat => conflict(
                "GIT-R-CHANGELIST-NEWER",
                "This repository's changelists were written by a newer Graft.",
            ),
            ChangelistError::Unknown => RpcError::new(
                NOT_FOUND,
                "GIT-R-CHANGELIST-NOTFOUND",
                "That changelist no longer exists.",
            ),
            ChangelistError::NameTaken => conflict(
                "GIT-R-CHANGELIST-NAME",
                "A changelist needs a name that no other list has.",
            ),
            ChangelistError::DefaultStays => RpcError::params("the Default changelist stays"),
            ChangelistError::Conflicted => conflict(
                "GIT-C-CHANGELIST-CONFLICT",
                "Finish the merge before committing a changelist.",
            ),
        }
    }
}

impl From<BranchError> for RpcError {
    fn from(error: BranchError) -> Self {
        match error {
            BranchError::Git(e) => e.into(),
            BranchError::Parse(e) => e.into(),
            BranchError::InvalidName(name) => RpcError::new(
                INVALID_NAME,
                "GIT-R-REF-INVALID",
                "That is not a name Git accepts for a branch.",
            )
            .with("detail", json!({ "name": name })),
            BranchError::AlreadyExists(name) => RpcError::new(
                CONFLICT,
                "GIT-R-BRANCH-EXISTS",
                format!("A branch named {name} already exists."),
            ),
            BranchError::TagMessage => RpcError::new(
                INVALID_NAME,
                "GIT-R-TAG-NOMESSAGE",
                "A signed tag needs a message.",
            ),
            BranchError::DirtyWorktree => RpcError::new(
                DIRTY_WORKTREE,
                "GIT-R-WORKTREE-DIRTY",
                "Your local changes would be overwritten. Commit, stash or shelve them first.",
            ),
            BranchError::InOtherWorktree { path } => RpcError::new(
                IN_OTHER_WORKTREE,
                "GIT-R-BRANCH-OTHERWT",
                "That branch is checked out in another working tree.",
            )
            .with("detail", json!({ "path": path })),
        }
    }
}

impl From<SyncError> for RpcError {
    fn from(error: SyncError) -> Self {
        match error {
            SyncError::Git(e) => e.into(),
            SyncError::Rejected {
                refs,
                server_messages,
            } => RpcError::new(
                PUSH_REJECTED,
                "GIT-R-PUSH-REJ",
                "The remote refused the push. Show the output for its reason.",
            )
            .with(
                "rejections",
                json!(refs
                    .iter()
                    .map(|r| json!({
                        "localRef": r.local_ref,
                        "remoteRef": r.remote_ref,
                        "kind": match r.kind {
                            RejectionKind::NonFastForward => "nonFastForward",
                            RejectionKind::StaleLease => "staleLease",
                            RejectionKind::RemoteUpdated => "remoteUpdated",
                            RejectionKind::TagExists => "tagExists",
                            RejectionKind::RemoteRejected => "remoteRejected",
                            RejectionKind::Other => "other",
                        },
                        "reason": r.reason,
                    }))
                    .collect::<Vec<_>>()),
            )
            .with(
                "detail",
                json!({ "serverMessages": server_messages.iter().map(|m| redact(m)).collect::<Vec<_>>() }),
            ),
            SyncError::NotFastForward => RpcError::new(
                NOT_FAST_FORWARD,
                "GIT-R-PULL-NOFF",
                "The branches have diverged, so Git cannot fast-forward. Pull with merge or rebase instead.",
            ),
            SyncError::DirtyWorktree => RpcError::new(
                DIRTY_WORKTREE,
                "GIT-R-WORKTREE-DIRTY",
                "Your local changes are in the way. Commit or stash them, or pull with auto-stash.",
            ),
            SyncError::Auth { stderr } => RpcError::new(
                AUTH_FAILED,
                "GIT-R-AUTH-FAIL",
                "Git could not sign in to the remote. Check your credentials or SSH key.",
            )
            .with("detail", json!({ "stderr": redact(&stderr) })),
            SyncError::InvalidName(name) => RpcError::new(
                INVALID_NAME,
                "GIT-R-REF-INVALID",
                "That is not a plain remote or branch name.",
            )
            .with("detail", json!({ "name": name })),
        }
    }
}

impl From<SessionError> for RpcError {
    fn from(error: SessionError) -> Self {
        match error {
            SessionError::Git(e) => e.into(),
            SessionError::Status(e) => e.into(),
            SessionError::Queue(e) => e.into(),
            SessionError::GitTooOld { found } => RpcError::new(
                GIT_UNAVAILABLE,
                "GIT-X-GIT-OLD",
                "Graft needs Git 2.38 or newer.",
            )
            .with("detail", json!({ "found": found })),
            SessionError::NotARead => RpcError::internal("a write was sent as a read"),
        }
    }
}

impl From<QueueError> for RpcError {
    fn from(error: QueueError) -> Self {
        match error {
            QueueError::Cancelled => RpcError::cancelled(),
            QueueError::Panicked => RpcError::internal("a job panicked"),
            QueueError::Closed => RpcError::new(
                NOT_FOUND,
                "GRAFT-S-SESSION-CLOSED",
                "That repository was closed.",
            ),
        }
    }
}

/// The blocking findings, as the view's guard panel shows them.
pub fn guard_blocked(findings: &[Finding]) -> RpcError {
    RpcError::new(
        GUARD_BLOCKED,
        "GIT-C-COMMIT-GUARD",
        "A commit guard stopped this commit. Fix the findings or allow them.",
    )
    .with("findings", findings_json(findings))
}

pub fn findings_json(findings: &[Finding]) -> Value {
    Value::Array(
        findings
            .iter()
            .map(|f| {
                let (path, path_b64) = path_fields(&f.path);
                let mut value = json!({
                    "rule": f.rule,
                    "check": crate::wire::check_name(f.check),
                    "severity": if f.severity == Severity::Block { "block" } else { "warn" },
                    "path": path,
                    "line": f.line,
                    "masked": f.masked,
                    "message": f.message,
                    "fingerprint": f.fingerprint,
                });
                if let Some(b64) = path_b64 {
                    value["pathB64"] = json!(b64);
                }
                value
            })
            .collect(),
    )
}
