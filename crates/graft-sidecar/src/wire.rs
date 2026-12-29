// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The shapes on the wire (`protocol/schema/s1.json` is their definition): request parameters, and the JSON of
//! snapshots, status, diffs, branches, graph windows and commit details.
//!
//! **Paths** are relative to the root with `/` separators. A path that is valid UTF-8 travels as `path`. One that
//! is not (a Latin-1 file name on Linux) travels as `pathB64`, its exact bytes in base64, and `path` then holds
//! a readable stand-in (Windows-1252) that must not be sent back. Requests give either field; `pathB64` wins.

use std::path::{Path, PathBuf};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use graft_core::branch::{Branch, BranchKind};
use graft_core::changelists::Changelists;
use graft_core::diff::{ChangedFile, FileDiff, FileStatus, Hunk, LineKind};
use graft_core::guard::Check;
use graft_core::history::{Entry, Since};
use graft_core::log::{AuthorType, CommitDetails, Signature, SignatureStatus};
use graft_core::session::{Operation, Snapshot};
use graft_core::status::{ChangeKind, ConflictKind, Head, StatusTree};
use graft_core::text::GitPath;
use graft_core::worktree::Worktree;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::RpcError;

// ------------------------------------------------------------------ paths

/// `path` and, only when the bytes are not valid UTF-8, `pathB64`.
pub fn path_fields(path: &GitPath) -> (String, Option<String>) {
    let bytes = path.as_bytes();
    match std::str::from_utf8(bytes) {
        Ok(text) => (text.to_owned(), None),
        Err(_) => (path.display().into_owned(), Some(STANDARD.encode(bytes))),
    }
}

/// Adds `<key>` and `<key>B64` to `object` for `path`.
pub fn put_path(object: &mut Value, key: &str, path: &GitPath) {
    let (text, b64) = path_fields(path);
    object[key] = json!(text);
    if let Some(b64) = b64 {
        object[format!("{key}B64")] = json!(b64);
    }
}

/// A path in a request: `path`, or `pathB64` for bytes that are not UTF-8.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PathRef {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub path_b64: Option<String>,
}

impl PathRef {
    pub fn resolve(&self) -> Result<GitPath, RpcError> {
        let path = if let Some(b64) = &self.path_b64 {
            let bytes = STANDARD
                .decode(b64)
                .map_err(|_| RpcError::params("pathB64 is not base64"))?;
            GitPath::from_bytes(bytes)
        } else if let Some(text) = &self.path {
            GitPath::from(text.as_str())
        } else {
            return Err(RpcError::params("a path or a pathB64 is needed"));
        };
        let bytes = path.as_bytes();
        if bytes.is_empty()
            || bytes.contains(&0)
            || bytes.starts_with(b"/")
            || bytes.split(|b| *b == b'/').any(|part| part == b"..")
        {
            return Err(RpcError::params(
                "a path must be relative to the root, with no `..`",
            ));
        }
        Ok(path)
    }
}

/// The folder a `root` names: a `file://` URI (percent-decoded) or a plain path.
pub fn root_to_path(root: &str) -> Result<PathBuf, RpcError> {
    let Some(rest) = root.strip_prefix("file://") else {
        if root.is_empty() {
            return Err(RpcError::params("root is empty"));
        }
        return Ok(PathBuf::from(root));
    };
    // `file://host/path`: only an empty or `localhost` host is ours.
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return Err(RpcError::params("root is a file URI for another host"));
    }
    Ok(percent_decode(rest))
}

/// `%20` and the like decoded; a stray `%` stays as it is. The bytes become a path as the platform reads them.
pub fn percent_decode(rest: &str) -> PathBuf {
    let mut bytes = Vec::with_capacity(rest.len());
    let raw = rest.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' && i + 2 < raw.len() {
            let hex = std::str::from_utf8(&raw[i + 1..i + 3]).unwrap_or("");
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                bytes.push(byte);
                i += 3;
                continue;
            }
        }
        bytes.push(raw[i]);
        i += 1;
    }
    bytes_to_path(bytes)
}

#[cfg(unix)]
fn bytes_to_path(bytes: Vec<u8>) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    PathBuf::from(std::ffi::OsString::from_vec(bytes))
}

#[cfg(not(unix))]
fn bytes_to_path(bytes: Vec<u8>) -> PathBuf {
    let text = String::from_utf8_lossy(&bytes).into_owned();
    // `/C:/Users/x` is `C:\Users\x`.
    let trimmed = match text.as_bytes() {
        [b'/', drive, b':', ..] if drive.is_ascii_alphabetic() => &text[1..],
        _ => &text[..],
    };
    PathBuf::from(trimmed.replace('/', "\\"))
}

/// A changed path from the host's `fs.changed`: absolute, a `file://` URI, or relative to the root.
pub fn changed_path(raw: &str) -> PathBuf {
    if raw.starts_with("file://") {
        root_to_path(raw).unwrap_or_else(|_| PathBuf::from(raw))
    } else {
        Path::new(raw).to_path_buf()
    }
}

// --------------------------------------------------------------- requests

/// The host's `providers.call`: another sprout's call to an interface this sprout provides.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProvideParams {
    pub interface: String,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RootParams {
    pub root: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusParams {
    pub root: String,
    #[serde(default)]
    pub include_submodules: bool,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum Side {
    Name(String),
    Commit {
        commit: String,
    },
    /// What was committed after `since`, up to `HEAD`.
    Since {
        since: String,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffParams {
    pub root: String,
    #[serde(flatten)]
    pub path: PathRef,
    pub side: Side,
    #[serde(default = "default_context")]
    pub context: u32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileParams {
    pub root: String,
    #[serde(flatten)]
    pub path: PathRef,
    pub side: Side,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlameParams {
    pub root: String,
    #[serde(flatten)]
    pub path: PathRef,
    /// The commit to blame; the file on disk when absent.
    #[serde(default)]
    pub rev: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileHistoryParams {
    pub root: String,
    #[serde(flatten)]
    pub path: PathRef,
    /// Where the history starts; `HEAD` when absent.
    #[serde(default)]
    pub rev: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

fn default_context() -> u32 {
    3
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectionItem {
    #[serde(flatten)]
    pub path: PathRef,
    #[serde(default)]
    pub hunks: Option<Vec<String>>,
    #[serde(default)]
    pub lines: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryListParams {
    pub root: String,
    #[serde(default = "default_history_limit")]
    pub limit: usize,
}

fn default_history_limit() -> usize {
    100
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotNowParams {
    pub root: String,
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetModeParams {
    pub root: String,
    pub enabled: bool,
    /// Turning changelists off: stage the active list's files.
    #[serde(default)]
    pub stage_active: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateListParams {
    pub root: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditListParams {
    pub root: String,
    pub id: u32,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub draft: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListIdParams {
    pub root: String,
    pub id: u32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveFilesParams {
    pub root: String,
    pub files: Vec<PathRef>,
    pub to: u32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitListParams {
    pub root: String,
    pub id: u32,
    /// Only these of the list's files; all of them when absent.
    #[serde(default)]
    pub files: Option<Vec<PathRef>>,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub amend: bool,
    #[serde(default)]
    pub signoff: bool,
    #[serde(default)]
    pub no_verify: bool,
    #[serde(default)]
    pub allow: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryFilesParams {
    pub root: String,
    pub id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreParams {
    pub root: String,
    pub id: String,
    /// Empty: the whole tree.
    #[serde(default)]
    pub files: Vec<PathRef>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscardParams {
    pub root: String,
    pub files: Vec<PathRef>,
    /// Back to the last commit, staged changes too.
    #[serde(default)]
    pub to_head: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StageParams {
    pub root: String,
    pub selection: Vec<SelectionItem>,
    /// The context the hunk and line ids were read with (the `context` of `graft.diff`).
    #[serde(default = "default_context")]
    pub context: u32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitParams {
    pub root: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub amend: bool,
    #[serde(default)]
    pub signoff: bool,
    #[serde(default)]
    pub no_verify: bool,
    /// Fingerprints of guard findings the user allowed.
    #[serde(default)]
    pub allow: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardParams {
    pub root: String,
    #[serde(default = "default_scope")]
    pub scope: String,
    /// With `scope: "range"`: `A..B`.
    #[serde(default)]
    pub range: Option<String>,
    #[serde(default)]
    pub allow: Vec<String>,
}

fn default_scope() -> String {
    "staged".to_owned()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchParams {
    pub root: String,
    #[serde(default)]
    pub remote: Option<String>,
    #[serde(default)]
    pub submodules: bool,
    #[serde(default)]
    pub progress_token: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullParams {
    pub root: String,
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(default)]
    pub auto_stash: bool,
    #[serde(default)]
    pub progress_token: Option<Value>,
}

fn default_mode() -> String {
    "ffOnly".to_owned()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushParams {
    pub root: String,
    #[serde(default)]
    pub remote: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub set_upstream: bool,
    #[serde(default)]
    pub force_with_lease: bool,
    #[serde(default)]
    pub progress_token: Option<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchCreateParams {
    pub root: String,
    pub name: String,
    #[serde(default)]
    pub start: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchRenameParams {
    pub root: String,
    pub name: String,
    pub to: String,
    pub on_remote: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchDeleteParams {
    pub root: String,
    pub name: String,
    pub force: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchUpstreamParams {
    pub root: String,
    pub name: String,
    #[serde(default)]
    pub upstream: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteBranchParams {
    pub root: String,
    pub remote: String,
    pub name: String,
    pub expected: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagCreateParams {
    pub root: String,
    pub name: String,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    pub sign: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagParams {
    pub root: String,
    pub name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagPushParams {
    pub root: String,
    pub remote: String,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagRemoteParams {
    pub root: String,
    pub remote: String,
    pub name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeParams {
    pub root: String,
    #[serde(rename = "ref")]
    pub reference: String,
    pub no_ff: bool,
    pub squash: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RebaseParams {
    pub root: String,
    pub onto: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitsParams {
    pub root: String,
    pub commits: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetParams {
    pub root: String,
    pub target: String,
    pub mode: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetPreviewParams {
    pub root: String,
    pub target: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationParams {
    pub root: String,
    pub action: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RebasePlanParams {
    pub root: String,
    pub from: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RebaseStep {
    pub id: String,
    pub action: String,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RebaseInteractiveParams {
    pub root: String,
    pub from: String,
    pub head: String,
    pub steps: Vec<RebaseStep>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictParams {
    pub root: String,
    pub file: PathRef,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictTakeParams {
    pub root: String,
    pub file: PathRef,
    pub side: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictResolveParams {
    pub root: String,
    pub file: PathRef,
    pub content: String,
    /// The result as the editor was opened.
    pub before: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StashParams {
    pub root: String,
    pub id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StashPushParams {
    pub root: String,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub include_untracked: bool,
    #[serde(default)]
    pub keep_index: bool,
    #[serde(default)]
    pub files: Vec<PathRef>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StashSelectionParams {
    pub root: String,
    pub selection: Vec<SelectionItem>,
    #[serde(default = "default_context")]
    pub context: u32,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StashApplyParams {
    pub root: String,
    pub id: String,
    #[serde(default)]
    pub pop: bool,
    #[serde(default)]
    pub index: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StashBranchParams {
    pub root: String,
    pub id: String,
    pub name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StashRenameParams {
    pub root: String,
    pub id: String,
    pub message: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShelfParams {
    pub root: String,
    pub id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShelveParams {
    pub root: String,
    pub selection: Vec<SelectionItem>,
    #[serde(default = "default_context")]
    pub context: u32,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub changelist: Option<String>,
    #[serde(default)]
    pub keep: bool,
    #[serde(default)]
    pub allow_large: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShelfRestoreParams {
    pub root: String,
    pub id: String,
    #[serde(default)]
    pub selection: Vec<SelectionItem>,
    #[serde(default = "default_context")]
    pub context: u32,
    #[serde(default)]
    pub remove: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShelfNameParams {
    pub root: String,
    pub id: String,
    pub name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShelfRenameParams {
    pub root: String,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShelfMergeParams {
    pub root: String,
    pub id: String,
    pub other: String,
    pub name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShelfImportParams {
    pub root: String,
    pub name: String,
    pub patch: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    pub user_name: String,
    pub user_email: String,
    #[serde(default)]
    pub signing: graft_core::profile::SigningFormat,
    #[serde(default)]
    pub signing_key: String,
    #[serde(default)]
    pub ssh_key: String,
    #[serde(default)]
    pub clone_folder: String,
    #[serde(default)]
    pub rules: Vec<graft_core::profile::Rule>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileSaveParams {
    pub root: String,
    pub profile: ProfileInput,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileParams {
    pub root: String,
    pub id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileApplyParams {
    pub root: String,
    pub before: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfilePinParams {
    pub root: String,
    #[serde(default)]
    pub id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshGenerateParams {
    pub name: String,
    pub comment: String,
    pub passphrase: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshAddParams {
    pub path: String,
    pub passphrase: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshTestParams {
    pub host: String,
    #[serde(default)]
    pub key: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshHostParams {
    pub host: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SshTrustParams {
    pub host: String,
    pub line: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HunkRevertParams {
    pub root: String,
    #[serde(flatten)]
    pub path: PathRef,
    pub hunk: String,
    /// The hunk is of what was committed after this commit; without it, of what is not staged.
    #[serde(default)]
    pub since: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewAddParams {
    pub root: String,
    pub branch: String,
    pub path: String,
    pub line: u32,
    pub text: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewResolveParams {
    pub root: String,
    pub id: u32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentNewParams {
    pub root: String,
    pub base: String,
    pub branch: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeAddParams {
    pub root: String,
    pub mode: String,
    pub name: String,
    #[serde(default)]
    pub start: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeMoveParams {
    pub root: String,
    pub path: String,
    pub to: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeLockParams {
    pub root: String,
    pub path: String,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeRemoveParams {
    pub root: String,
    pub path: String,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeRepairParams {
    pub root: String,
    #[serde(default)]
    pub path: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmoduleUpdateParams {
    pub root: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub remote: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmoduleAddParams {
    pub root: String,
    pub url: String,
    pub path: String,
    #[serde(default)]
    pub branch: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmodulePathParams {
    pub root: String,
    pub path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmoduleSetParams {
    pub root: String,
    pub path: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutParams {
    pub root: String,
    #[serde(rename = "ref")]
    pub reference: String,
    #[serde(default)]
    pub create_from: Option<String>,
}

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct GraphFilter {
    /// Only what these refs reach (solo); when empty, every ref except `hidden`.
    #[serde(default)]
    pub refs: Vec<String>,
    #[serde(default)]
    pub hidden: Vec<String>,
    /// Follow only the first parent of each merge.
    #[serde(default)]
    pub first_parent: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphParams {
    pub root: String,
    #[serde(default)]
    pub from: usize,
    pub count: usize,
    #[serde(default)]
    pub filter: Option<GraphFilter>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphFindParams {
    pub root: String,
    /// `message`, `author`, `path`, `content`, `hash` or `authorType`.
    pub kind: String,
    pub query: String,
    #[serde(default)]
    pub filter: Option<GraphFilter>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReflogListParams {
    pub root: String,
    /// `HEAD` or `refs/heads/…`; every one of them when absent.
    #[serde(default, rename = "ref")]
    pub reference: Option<String>,
    #[serde(default)]
    pub from: usize,
    pub count: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReflogBranchParams {
    pub root: String,
    pub name: String,
    pub commit: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReflogCheckoutParams {
    pub root: String,
    pub commit: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReflogRestoreParams {
    pub root: String,
    pub branch: String,
    pub commit: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReflogDismissParams {
    pub root: String,
    pub branch: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareParams {
    pub root: String,
    pub base: String,
    pub target: String,
    /// The trees as they are now, rather than what the target changed since the merge base.
    #[serde(default)]
    pub direct: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComparePatchParams {
    pub root: String,
    pub base: String,
    pub target: String,
    #[serde(default)]
    pub direct: bool,
    pub file: PathRef,
    /// Where the file was before a rename.
    #[serde(default)]
    pub old_file: Option<PathRef>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IgnorePreviewParams {
    pub root: String,
    pub pattern: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IgnoreAddParams {
    pub root: String,
    pub pattern: String,
    /// `repository`, `exclude` or `global`.
    pub target: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IgnoreReadParams {
    pub root: String,
    /// `repository`, `exclude` or `global`.
    pub target: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IgnoreTemplateParams {
    pub name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IgnoreSaveParams {
    pub root: String,
    pub target: String,
    pub content: String,
    /// The text the editor was opened with.
    pub before: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IgnorePathParams {
    pub root: String,
    pub file: PathRef,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanListParams {
    pub root: String,
    /// `no`, `also` or `only`.
    pub ignored: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanRunParams {
    pub root: String,
    pub ignored: String,
    pub files: Vec<PathRef>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpLogListParams {
    pub root: String,
    pub limit: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetailsParams {
    pub root: String,
    pub hash: String,
}

// ---------------------------------------------------------------- results

pub(crate) fn operation_name(operation: Operation) -> &'static str {
    match operation {
        Operation::Merge => "merge",
        Operation::Rebase => "rebase",
        Operation::Am => "am",
        Operation::CherryPick => "cherryPick",
        Operation::Revert => "revert",
        Operation::Bisect => "bisect",
    }
}

pub fn snapshot_json(snapshot: &Snapshot) -> Value {
    json!({
        "head": snapshot.head,
        "branch": snapshot.branch,
        "upstream": snapshot.upstream,
        "ahead": snapshot.ahead,
        "behind": snapshot.behind,
        "upstreamGone": snapshot.upstream_gone,
        "operation": snapshot.operation.map(operation_name),
        "refsVersion": snapshot.refs_version,
        "statusVersion": snapshot.status_version,
    })
}

fn change_name(kind: ChangeKind) -> &'static str {
    match kind {
        ChangeKind::Modified => "modified",
        ChangeKind::TypeChanged => "typeChanged",
        ChangeKind::Added => "added",
        ChangeKind::Deleted => "deleted",
        ChangeKind::Renamed => "renamed",
        ChangeKind::Copied => "copied",
    }
}

fn conflict_name(kind: ConflictKind) -> &'static str {
    match kind {
        ConflictKind::BothModified => "bothModified",
        ConflictKind::BothAdded => "bothAdded",
        ConflictKind::BothDeleted => "bothDeleted",
        ConflictKind::AddedByUs => "addedByUs",
        ConflictKind::AddedByThem => "addedByThem",
        ConflictKind::DeletedByUs => "deletedByUs",
        ConflictKind::DeletedByThem => "deletedByThem",
    }
}

pub fn status_json(tree: &StatusTree, status_version: u64) -> Value {
    let groups: Vec<Value> = tree
        .copies
        .iter()
        .map(|copy| {
            let files: Vec<Value> = copy
                .status
                .entries
                .iter()
                .filter(|e| !e.ignored)
                .map(|e| {
                    let mut file = json!({
                        "index": e.index.map(change_name),
                        "worktree": e.worktree.map(change_name),
                        "untracked": e.untracked,
                        "conflict": e.conflict.map(conflict_name),
                        "submodule": e.submodule.map(|s| json!({
                            "commitChanged": s.commit_changed,
                            "trackedModified": s.tracked_modified,
                            "untracked": s.untracked,
                        })),
                    });
                    put_path(&mut file, "path", &e.path);
                    if let Some(from) = &e.original_path {
                        put_path(&mut file, "renamedFrom", from);
                    }
                    file
                })
                .collect();
            let (branch, head) = match &copy.status.head {
                Some(Head::Branch { name, commit }) => (Some(name.clone()), commit.clone()),
                Some(Head::Detached { commit }) => (None, Some(commit.clone())),
                None => (None, None),
            };
            let upstream = copy.status.upstream.as_ref().filter(|u| !u.gone);
            let mut group = json!({
                "files": files,
                "branch": branch,
                "head": head,
                "ahead": upstream.map(|u| u.ahead),
                "behind": upstream.map(|u| u.behind),
            });
            put_path(&mut group, "root", &copy.root);
            group
        })
        .collect();
    json!({ "groups": groups, "statusVersion": status_version })
}

/// Diffs with more lines than this are not sent; the view offers to open the file instead.
pub const MAX_DIFF_LINES: usize = 20_000;

fn hunk_json(hunk: &Hunk) -> Value {
    let section = if hunk.section.is_empty() {
        String::new()
    } else {
        format!(" {}", hunk.section)
    };
    let header = format!(
        "@@ -{},{} +{},{} @@{section}",
        hunk.old_start, hunk.old_count, hunk.new_start, hunk.new_count
    );
    let lines: Vec<Value> = hunk
        .lines
        .iter()
        .map(|line| {
            json!({
                "id": line.id.map(|id| id.to_hex()),
                "kind": match line.kind {
                    LineKind::Context => "context",
                    LineKind::Added => "added",
                    LineKind::Removed => "removed",
                },
                "oldNo": line.old_number,
                "newNo": line.new_number,
                "text": line.display(),
                "noNewline": line.no_newline_at_end,
            })
        })
        .collect();
    json!({
        "id": hunk.id.to_hex(),
        "header": header,
        "oldStart": hunk.old_start,
        "oldCount": hunk.old_count,
        "newStart": hunk.new_start,
        "newCount": hunk.new_count,
        "section": hunk.section,
        "lines": lines,
    })
}

pub fn diff_json(file: Option<&FileDiff>) -> Value {
    let Some(file) = file else {
        return json!({ "hunks": [], "binary": false, "tooLarge": false });
    };
    let lines: usize = file.hunks.iter().map(|h| h.lines.len()).sum();
    if lines > MAX_DIFF_LINES {
        return json!({ "hunks": [], "binary": false, "tooLarge": true });
    }
    json!({
        "hunks": file.hunks.iter().map(hunk_json).collect::<Vec<_>>(),
        "binary": file.file.is_binary(),
        "tooLarge": false,
    })
}

fn file_status_name(status: FileStatus) -> &'static str {
    match status {
        FileStatus::Added => "added",
        FileStatus::Copied => "copied",
        FileStatus::Deleted => "deleted",
        FileStatus::Modified => "modified",
        FileStatus::Renamed => "renamed",
        FileStatus::TypeChanged => "typeChanged",
        FileStatus::Unmerged => "unmerged",
        FileStatus::Unknown => "unknown",
    }
}

pub fn check_name(check: Check) -> &'static str {
    match check {
        Check::Secrets => "secrets",
        Check::SensitiveFiles => "sensitiveFiles",
        Check::LargeFiles => "largeFiles",
        Check::ConflictMarkers => "conflictMarkers",
        Check::CaseCollisions => "caseCollisions",
    }
}

pub fn branch_json(branch: &Branch) -> Value {
    json!({
        "name": branch.name,
        "fullRef": branch.full_ref,
        "id": branch.id,
        "current": branch.current,
        "upstream": branch.upstream,
        "ahead": branch.ahead,
        "behind": branch.behind,
        "upstreamGone": branch.upstream_gone,
        "tipTime": branch.tip_time,
        "worktree": branch.worktree,
    })
}

pub fn branches_json(branches: &[Branch], recent: &[String]) -> Value {
    let pick = |kind: BranchKind| -> Vec<Value> {
        branches
            .iter()
            .filter(|b| b.kind == kind)
            .map(branch_json)
            .collect()
    };
    json!({ "recent": recent, "local": pick(BranchKind::Local), "remote": pick(BranchKind::Remote) })
}

pub fn worktrees_json(list: &[Worktree], current: Option<usize>) -> Value {
    let items: Vec<Value> = list
        .iter()
        .enumerate()
        .map(|(i, w)| {
            json!({
                "path": w.path,
                "head": w.head,
                "branch": w.branch,
                "current": current == Some(i),
                "main": i == 0,
                "bare": w.bare,
                "detached": w.detached,
                "locked": w.locked,
                "prunable": w.prunable,
            })
        })
        .collect();
    json!({ "worktrees": items })
}

pub fn history_json(entry: &Entry) -> Value {
    json!({
        "id": entry.id,
        "time": entry.time,
        "trigger": entry.trigger,
        "label": entry.label,
        "head": entry.head,
    })
}

pub fn changelists_json(enabled: bool, lists: &Changelists) -> Value {
    let lists_json: Vec<Value> = lists
        .lists
        .iter()
        .map(|list| {
            let files: Vec<Value> = list
                .files()
                .iter()
                .map(|path| {
                    let mut file = json!({});
                    put_path(&mut file, "path", path);
                    file
                })
                .collect();
            json!({
                "id": list.id,
                "name": list.name,
                "description": list.description,
                "draft": list.draft,
                "files": files,
            })
        })
        .collect();
    json!({ "enabled": enabled, "active": lists.active, "lists": lists_json })
}

pub fn history_file_json(since: Since, path: &GitPath) -> Value {
    let change = match since {
        Since::Modified => "modified",
        Since::Deleted => "deleted",
        Since::Added => "added",
    };
    let mut object = json!({ "change": change });
    put_path(&mut object, "path", path);
    object
}

pub fn author_type_name(kind: AuthorType) -> &'static str {
    match kind {
        AuthorType::Person => "person",
        AuthorType::AiAssisted => "aiAssisted",
        AuthorType::Bot => "bot",
    }
}

fn signature_json(signature: &Signature) -> Value {
    json!({
        "name": signature.name,
        "email": signature.email,
        "time": signature.time,
        "offsetMinutes": signature.offset_minutes,
    })
}

fn signature_status_name(status: SignatureStatus) -> &'static str {
    match status {
        SignatureStatus::None => "none",
        SignatureStatus::Good => "good",
        SignatureStatus::GoodUnknownValidity => "goodUnknownValidity",
        SignatureStatus::ExpiredSignature => "expiredSignature",
        SignatureStatus::ExpiredKey => "expiredKey",
        SignatureStatus::RevokedKey => "revokedKey",
        SignatureStatus::Bad => "bad",
        SignatureStatus::CannotCheck => "cannotCheck",
    }
}

pub(crate) fn changed_file_json(file: &ChangedFile) -> Value {
    let mut value = json!({
        "status": file_status_name(file.status),
        "additions": file.additions,
        "deletions": file.deletions,
        "binary": file.is_binary(),
        "submodule": file.is_submodule(),
    });
    put_path(&mut value, "path", &file.path);
    if let Some(old) = &file.old_path {
        put_path(&mut value, "oldPath", old);
    }
    value
}

pub fn details_json(details: &CommitDetails) -> Value {
    let meta = &details.meta;
    json!({
        "id": meta.id,
        "parents": meta.parents,
        "author": signature_json(&meta.author),
        "committer": signature_json(&meta.committer),
        "signature": signature_status_name(meta.signature),
        "trailers": meta.trailers.iter().map(|t| json!({ "key": t.key, "value": t.value })).collect::<Vec<_>>(),
        "subject": meta.subject(),
        "message": meta.message,
        "files": details.files.iter().map(changed_file_json).collect::<Vec<_>>(),
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloneParams {
    pub url: String,
    /// A full path, or one under `~/`.
    pub folder: String,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub options: CloneChoices,
    /// The view's own id for this clone, to cancel it by.
    #[serde(default)]
    pub operation: Option<String>,
    #[serde(default)]
    pub progress_token: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CloneChoices {
    pub depth: Option<u32>,
    pub single_branch: bool,
    pub submodules: bool,
    pub blobless: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitParams {
    /// A full path, one under `~/`, or a `croft://` folder that is open.
    pub folder: String,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub options: InitChoices,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct InitChoices {
    pub branch: Option<String>,
    pub gitignore: Option<String>,
    pub readme: bool,
    pub first_commit: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloneCancelParams {
    pub operation: String,
}

#[derive(Debug, Deserialize)]
pub struct ReposParams {
    pub roots: Vec<String>,
}
