// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The S1 methods. Each parses its parameters, finds the session and runs the work in `spawn_blocking`:
//! reads in parallel (`Session::read_with`), mutations through the write queue (`Session::write_with`).

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::sync::Arc;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use graft_core::branch::{
    checkout, create_branch, list_branches, list_tags, recent_branches, BranchKind, CheckoutTarget,
    CreateBranch,
};
use graft_core::commit::{commit, CommitRequest};
use graft_core::diff::{read_diff, DiffId, DiffOptions, DiffTarget};
use graft_core::file::{read_file_bytes, read_file_text, FileSource};
use graft_core::git::{GitCommand, GitError};
use graft_core::graph::{Kind, LaneLayout};
use graft_core::guard::{check_range, check_staged, GuardConfig, Severity};
use graft_core::history::{self, History};
use graft_core::log::{
    lay_out, read_details, read_first_parent_log, read_log, search_log, CommitRow, LogScope,
    People, SearchKind,
};
use graft_core::session::{detect_operation, RepoPaths, Session, Writer};
use graft_core::shelf::Shelves;
use graft_core::stage::{apply_selection, revert_selection, Direction, Selection, StageError};
use graft_core::stash::Stashes;
use graft_core::status::{read_status, StatusOptions};
use graft_core::sync::{
    fetch, pull, push, FetchRequest, Progress, PullMode, PullRequest, PushRequest, PushTarget,
    SyncError,
};
use graft_core::text::GitPath;
use graft_core::worktree::{containing, list_worktrees};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use crate::error::{findings_json, guard_blocked, RpcError};
use crate::repos::ReposAction;
use crate::server::{Context, Server};
use crate::wire::*;

/// The graph as of one `refs_version` and filter: read and laid out once, then served in windows.
/// The most matches `graft.graph.find` hands back; `total` says how many there are.
const FIND_LIMIT: usize = 1000;

fn scope_of(filter: GraphFilter) -> LogScope {
    if filter.refs.is_empty() {
        LogScope::All {
            hidden: filter.hidden,
        }
    } else {
        LogScope::Only { refs: filter.refs }
    }
}

pub struct GraphData {
    key: String,
    rows: Vec<CommitRow>,
    layout: LaneLayout<u32>,
    people: People,
    /// Branch and tag names by the commit they point at.
    labels: HashMap<String, Vec<Value>>,
}

pub(crate) fn parse<T: DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    serde_json::from_value(params).map_err(|e| RpcError::params(e.to_string()))
}

async fn blocking<T: Send + 'static>(
    job: impl FnOnce() -> T + Send + 'static,
) -> Result<T, RpcError> {
    tokio::task::spawn_blocking(job)
        .await
        .map_err(|_| RpcError::internal("a blocking task failed"))
}

/// A read: runs on a blocking thread, beside other reads.
pub(crate) async fn read<T: Send + 'static>(
    session: Arc<Session>,
    ctx: &Context,
    job: impl FnOnce(&Writer<'_>) -> Result<T, RpcError> + Send + 'static,
) -> Result<T, RpcError> {
    let cancel = ctx.cancel.clone();
    blocking(move || session.read_with(&cancel, job)).await?
}

/// A mutation: queued behind the repository's earlier ones; the session refreshes before this returns.
pub(crate) async fn write<T: Send + 'static>(
    session: Arc<Session>,
    ctx: &Context,
    job: impl FnOnce(&Writer<'_>) -> Result<T, RpcError> + Send + 'static,
) -> Result<T, RpcError> {
    let cancel = ctx.cancel.clone();
    let action = ctx.method.clone();
    blocking(move || session.write_as(&action, &cancel, job).wait())
        .await?
        .map_err(RpcError::from)?
}

/// Local history in the writer's working tree.
pub(crate) fn history<'a>(w: &'a Writer<'_>, paths: &'a RepoPaths) -> History<'a> {
    History {
        // Snapshots are not the user's actions.
        runner: w.quiet_runner(),
        paths,
        cancel: w.cancel_token(),
        options: history::Options::default(),
    }
}

/// A snapshot ahead of an operation that changes files. A snapshot that cannot be made never stops the
/// operation (Local History).
pub(crate) fn backup(w: &Writer<'_>, paths: &RepoPaths, trigger: &str) {
    if let Err(error) = history(w, paths).take(trigger, None) {
        eprintln!("graft-sidecar: local history: {error}");
    }
}

fn resolve_all(files: &[PathRef]) -> Result<Vec<GitPath>, RpcError> {
    files.iter().map(PathRef::resolve).collect()
}

fn file_source(side: Side) -> Result<FileSource, RpcError> {
    Ok(match side {
        Side::Name(name) if name == "index" => FileSource::Index,
        Side::Name(name) if name == "worktree" => FileSource::Worktree,
        Side::Name(_) => return Err(RpcError::params("side is index, worktree or { commit }")),
        Side::Commit { commit } => FileSource::Commit(plain_name(&commit)?),
        Side::Since { .. } => {
            return Err(RpcError::params("side is index, worktree or { commit }"))
        }
    })
}

fn image_mime(path: &[u8]) -> Option<&'static str> {
    let dot = path.iter().rposition(|b| *b == b'.')?;
    match path[dot + 1..].to_ascii_lowercase().as_slice() {
        b"png" => Some("image/png"),
        b"jpg" | b"jpeg" => Some("image/jpeg"),
        b"gif" => Some("image/gif"),
        b"webp" => Some("image/webp"),
        b"svg" => Some("image/svg+xml"),
        _ => None,
    }
}

/// A commit name or ref from a request: never something git could read as an option.
fn plain_name(name: &str) -> Result<String, RpcError> {
    if name.is_empty() || name.starts_with('-') || name.contains(['\0', '\n', ' ']) {
        return Err(RpcError::params("not a commit or ref name"));
    }
    Ok(name.to_owned())
}

fn literal_pathspec(path: &GitPath) -> OsString {
    let mut spec = OsString::from(":(literal)");
    spec.push(path.to_os_string());
    spec
}

pub(crate) fn ids(list: &[String]) -> Result<HashSet<DiffId>, RpcError> {
    list.iter()
        .map(|hex| DiffId::from_hex(hex).ok_or_else(|| RpcError::params("not a hunk or line id")))
        .collect()
}

pub(crate) fn progress_json(p: &Progress) -> Value {
    json!({
        "phase": p.phase,
        "remote": p.remote,
        "percent": p.percent,
        "done": p.done,
        "total": p.total,
        "detail": p.detail,
        "finished": p.finished,
    })
}

fn refs_listing(w: &Writer<'_>) -> Result<HashMap<String, String>, GitError> {
    let out = w.run(&GitCommand::read([
        "for-each-ref",
        "--format=%(refname)%00%(objectname)",
    ]))?;
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.split_once('\0'))
        .map(|(name, id)| (name.to_owned(), id.to_owned()))
        .collect())
}

fn head_id(w: &Writer<'_>) -> Option<String> {
    let out = w
        .run(&GitCommand::read([
            "rev-parse",
            "--verify",
            "--quiet",
            "HEAD",
        ]))
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

impl Server {
    pub(crate) async fn dispatch(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        ctx: Context,
    ) -> Result<Value, RpcError> {
        // The host stops an idle sidecar and starts a new one on the next call, which has nothing open, while the
        // views still hold the roots they opened. A root that was closed stays closed, and `graft.activate` only
        // chooses between what is open. `providers.call` and `mcp.call` open their own.
        let root = params.get("root").and_then(Value::as_str);
        if !matches!(method, "graft.open" | "graft.close" | "graft.activate")
            && !root.is_some_and(|r| self.closed.lock().unwrap().contains(r))
        {
            self.open_for_caller(&params).await?;
        }
        match method {
            "initialize" => {
                Ok(json!({ "capabilities": { "graft": "s1", "methods": crate::METHODS } }))
            }
            "graft.open" => self.open(parse(params)?).await,
            "graft.close" => self.close(parse(params)?).await,
            "graft.activate" => {
                let p: RootParams = parse(params)?;
                self.activate(&p.root);
                Ok(json!({}))
            }
            "graft.snapshot" => {
                let p: RootParams = parse(params)?;
                Ok(snapshot_json(&self.session(&p.root)?.snapshot()))
            }
            "graft.status" => self.status(parse(params)?, &ctx).await,
            "graft.diff" => self.diff(parse(params)?, &ctx).await,
            "graft.file" => self.file(parse(params)?, &ctx).await,
            "graft.file.image" => self.file_image(parse(params)?, &ctx).await,
            "graft.blame" => self.blame(parse(params)?, &ctx).await,
            "graft.fileHistory" => self.file_history(parse(params)?, &ctx).await,
            "graft.stage" => self.stage(parse(params)?, Direction::Stage, &ctx).await,
            "graft.unstage" => self.stage(parse(params)?, Direction::Unstage, &ctx).await,
            "graft.commit" => self.commit(parse(params)?, &ctx).await,
            "graft.guardCheck" => self.guard_check(parse(params)?, &ctx).await,
            "graft.fetch" => self.fetch(parse(params)?, &ctx).await,
            "graft.pull" => self.pull(parse(params)?, &ctx).await,
            "graft.push" => self.push(parse(params)?, &ctx).await,
            "graft.branches" => self.branches(parse(params)?, &ctx).await,
            "graft.worktree.list" => self.worktrees(parse(params)?, &ctx).await,
            "graft.tags" => self.tags(parse(params)?, &ctx).await,
            "graft.branch.create" => self.branch_create(parse(params)?, &ctx).await,
            "graft.branch.rename" => self.branch_rename(parse(params)?, &ctx).await,
            "graft.branch.delete" => self.branch_delete(parse(params)?, &ctx).await,
            "graft.branch.upstream" => self.branch_upstream(parse(params)?, &ctx).await,
            "graft.branch.deleteRemote" => self.branch_delete_remote(parse(params)?, &ctx).await,
            "graft.tag.create" => self.tag_create(parse(params)?, &ctx).await,
            "graft.tag.delete" => self.tag_delete(parse(params)?, &ctx).await,
            "graft.tag.checkout" => self.tag_checkout(parse(params)?, &ctx).await,
            "graft.tag.push" => self.tag_push(parse(params)?, &ctx).await,
            "graft.tag.deleteRemote" => self.tag_delete_remote(parse(params)?, &ctx).await,
            "graft.merge" => self.merge(parse(params)?, &ctx).await,
            "graft.rebase" => self.rebase(parse(params)?, &ctx).await,
            "graft.cherryPick" => self.cherry_pick(parse(params)?, &ctx).await,
            "graft.revert" => self.revert(parse(params)?, &ctx).await,
            "graft.reset" => self.reset(parse(params)?, &ctx).await,
            "graft.reset.preview" => self.reset_preview(parse(params)?, &ctx).await,
            "graft.operation.status" => self.operation_status(parse(params)?, &ctx).await,
            "graft.operation.resume" => self.operation_resume(parse(params)?, &ctx).await,
            "graft.rebase.plan" => self.rebase_plan(parse(params)?, &ctx).await,
            "graft.rebase.interactive" => self.rebase_interactive(parse(params)?, &ctx).await,
            "graft.conflict.read" => self.conflict_read(parse(params)?, &ctx).await,
            "graft.conflict.take" => self.conflict_take(parse(params)?, &ctx).await,
            "graft.conflict.resolve" => self.conflict_resolve(parse(params)?, &ctx).await,
            "graft.conflict.mergetool" => self.conflict_mergetool(parse(params)?, &ctx).await,
            "graft.stash.list" => self.stash_list(parse(params)?, &ctx).await,
            "graft.stash.files" => self.stash_files(parse(params)?, &ctx).await,
            "graft.stash.push" => self.stash_push(parse(params)?, &ctx).await,
            "graft.stash.pushSelection" => self.stash_push_selection(parse(params)?, &ctx).await,
            "graft.stash.apply" => self.stash_apply(parse(params)?, &ctx).await,
            "graft.stash.drop" => self.stash_drop(parse(params)?, &ctx).await,
            "graft.stash.clear" => self.stash_clear(parse(params)?, &ctx).await,
            "graft.stash.restore" => self.stash_restore(parse(params)?, &ctx).await,
            "graft.stash.branch" => self.stash_branch(parse(params)?, &ctx).await,
            "graft.stash.rename" => self.stash_rename(parse(params)?, &ctx).await,
            "graft.clone" => self.clone_repository(parse(params)?, &ctx).await,
            "graft.clone.cancel" => Ok(self.clone_cancel(parse(params)?)),
            "graft.clone.defaults" => self.clone_defaults().await,
            "graft.init" => self.init_repository(parse(params)?, &ctx).await,
            "graft.profile.list" => self.profile_list(parse(params)?, &ctx).await,
            "graft.profile.save" => self.profile_save(parse(params)?, &ctx).await,
            "graft.profile.delete" => self.profile_delete(parse(params)?, &ctx).await,
            "graft.profile.apply" => self.profile_apply(parse(params)?, &ctx).await,
            "graft.profile.pin" => self.profile_pin(parse(params)?, &ctx).await,
            "graft.profile.dropLocal" => self.profile_drop_local(parse(params)?, &ctx).await,
            "graft.ssh.keys" => self.ssh_keys().await,
            "graft.ssh.generate" => self.ssh_generate(parse(params)?).await,
            "graft.ssh.add" => self.ssh_add(parse(params)?).await,
            "graft.ssh.test" => self.ssh_test(parse(params)?).await,
            "graft.ssh.scan" => self.ssh_scan(parse(params)?).await,
            "graft.ssh.trust" => self.ssh_trust(parse(params)?).await,
            "graft.agents.list" => self.agents_list(parse(params)?, &ctx).await,
            "graft.hunk.revert" => self.hunk_revert(parse(params)?, &ctx).await,
            "graft.review.list" => self.review_list(parse(params)?, &ctx).await,
            "graft.review.add" => self.review_add(parse(params)?, &ctx).await,
            "graft.review.resolve" => self.review_resolve(parse(params)?, &ctx).await,
            "graft.agents.new" => self.agents_new(parse(params)?, &ctx).await,
            "graft.worktree.details" => self.worktree_details(parse(params)?, &ctx).await,
            "graft.worktree.add" => self.worktree_add(parse(params)?, &ctx).await,
            "graft.worktree.move" => self.worktree_move(parse(params)?, &ctx).await,
            "graft.worktree.lock" => self.worktree_lock(parse(params)?, &ctx).await,
            "graft.worktree.remove" => self.worktree_remove(parse(params)?, &ctx).await,
            "graft.worktree.prune" => self.worktree_prune(parse(params)?, &ctx).await,
            "graft.worktree.repair" => self.worktree_repair(parse(params)?, &ctx).await,
            "graft.submodule.list" => self.submodule_list(parse(params)?, &ctx).await,
            "graft.submodule.update" => self.submodule_update(parse(params)?, &ctx).await,
            "graft.submodule.sync" => self.submodule_sync(parse(params)?, &ctx).await,
            "graft.submodule.add" => self.submodule_add(parse(params)?, &ctx).await,
            "graft.submodule.remove" => self.submodule_remove(parse(params)?, &ctx).await,
            "graft.submodule.set" => self.submodule_set(parse(params)?, &ctx).await,
            "graft.submodule.stage" => self.submodule_stage(parse(params)?, &ctx).await,
            "graft.pulls.review" => self.pulls_review(parse(params)?, &ctx).await,
            "graft.pulls.merge" => self.pulls_merge(parse(params)?, &ctx).await,
            "graft.pulls.create" => self.pulls_create(parse(params)?, &ctx).await,
            "graft.pulls.checkout" => self.pulls_checkout(parse(params)?, &ctx).await,
            "graft.issues.create" => self.issues_create(parse(params)?, &ctx).await,
            "graft.issues.comment" => self.issues_comment(parse(params)?, &ctx).await,
            "graft.issues.update" => self.issues_update(parse(params)?, &ctx).await,
            "graft.issues.startWork" => self.issues_start_work(parse(params)?, &ctx).await,
            "graft.work.list" => self.work_list(parse(params)?, &ctx).await,
            "graft.work.notifications" => self.work_notifications(parse(params)?, &ctx).await,
            "graft.work.markRead" => self.work_mark_read(parse(params)?, &ctx).await,
            "graft.shelf.list" => self.shelf_list(parse(params)?, &ctx).await,
            "graft.shelf.files" => self.shelf_files(parse(params)?, &ctx).await,
            "graft.shelf.shelve" => self.shelf_shelve(parse(params)?, &ctx).await,
            "graft.shelf.restore" => self.shelf_restore(parse(params)?, &ctx).await,
            "graft.shelf.toBranch" => self.shelf_to_branch(parse(params)?, &ctx).await,
            "graft.shelf.rename" => self.shelf_rename(parse(params)?, &ctx).await,
            "graft.shelf.merge" => self.shelf_merge(parse(params)?, &ctx).await,
            "graft.shelf.delete" => self.shelf_delete(parse(params)?, &ctx).await,
            "graft.shelf.undelete" => self.shelf_undelete(parse(params)?, &ctx).await,
            "graft.shelf.export" => self.shelf_export(parse(params)?, &ctx).await,
            "graft.shelf.import" => self.shelf_import(parse(params)?, &ctx).await,
            "graft.checkout" => self.checkout(parse(params)?, &ctx).await,
            "graft.reflog.list" => self.reflog_list(parse(params)?, &ctx).await,
            "graft.reflog.lost" => self.reflog_lost(parse(params)?, &ctx).await,
            "graft.reflog.rewrites" => self.reflog_rewrites(parse(params)?),
            "graft.reflog.dismiss" => self.reflog_dismiss(parse(params)?),
            "graft.reflog.branch" => self.reflog_branch(parse(params)?, &ctx).await,
            "graft.reflog.checkout" => self.reflog_checkout(parse(params)?, &ctx).await,
            "graft.reflog.restore" => self.reflog_restore(parse(params)?, &ctx).await,
            "graft.compare" => self.compare(parse(params)?, &ctx).await,
            "graft.compare.patch" => self.compare_patch(parse(params)?, &ctx).await,
            "graft.ignore.preview" => self.ignore_preview(parse(params)?, &ctx).await,
            "graft.ignore.add" => self.ignore_add(parse(params)?, &ctx).await,
            "graft.ignore.untrack" => self.ignore_untrack(parse(params)?, &ctx).await,
            "graft.ignore.read" => self.ignore_read(parse(params)?, &ctx).await,
            "graft.ignore.save" => self.ignore_save(parse(params)?, &ctx).await,
            "graft.ignore.templates" => {
                Ok(json!({ "names": graft_core::ignore::template_names() }))
            }
            "graft.ignore.template" => self.ignore_template(parse(params)?).await,
            "graft.ignore.why" => self.ignore_why(parse(params)?, &ctx).await,
            "graft.clean.list" => self.clean_list(parse(params)?, &ctx).await,
            "graft.clean.run" => self.clean_run(parse(params)?, &ctx).await,
            "graft.oplog.list" => self.oplog_list(parse(params)?, &ctx).await,
            "graft.undo" => self.undo(parse(params)?, false, &ctx).await,
            "graft.redo" => self.undo(parse(params)?, true, &ctx).await,
            "graft.graph.find" => self.graph_find(parse(params)?, &ctx).await,
            "graft.graph" => self.graph(parse(params)?, &ctx).await,
            "graft.commit.details" => self.commit_details(parse(params)?, &ctx).await,
            "graft.changelists.get" => self.lists_get(parse(params)?, &ctx).await,
            "graft.changelists.setMode" => self.lists_set_mode(parse(params)?, &ctx).await,
            "graft.changelists.create" => self.lists_create(parse(params)?, &ctx).await,
            "graft.changelists.edit" => self.lists_edit(parse(params)?, &ctx).await,
            "graft.changelists.delete" => self.lists_delete(parse(params)?, &ctx).await,
            "graft.changelists.activate" => self.lists_activate(parse(params)?, &ctx).await,
            "graft.changelists.move" => self.lists_move(parse(params)?, &ctx).await,
            "graft.changelists.commit" => self.lists_commit(parse(params)?, &ctx).await,
            "graft.history.list" => self.history_list(parse(params)?, &ctx).await,
            "graft.history.files" => self.history_files(parse(params)?, &ctx).await,
            "graft.history.snapshot" => self.history_snapshot(parse(params)?, &ctx).await,
            "graft.history.restore" => self.history_restore(parse(params)?, &ctx).await,
            "graft.discard" => self.discard(parse(params)?, &ctx).await,
            "graft.hosting.account" => self.hosting_account(parse(params)?).await,
            "graft.hosting.signIn" => self.hosting_sign_in(parse(params)?, &ctx).await,
            "graft.hosting.signOut" => self.hosting_sign_out(parse(params)?, &ctx).await,
            "graft.hosting.repos" => self.hosting_repos(parse(params)?, &ctx).await,
            "graft.hosting.repo" => self.hosting_repo(parse(params)?, &ctx).await,
            "graft.pulls.list" => self.pulls_list(parse(params)?, &ctx).await,
            "graft.pulls.get" => self.pulls_get(parse(params)?, &ctx).await,
            "graft.pulls.commits" => self.pulls_commits(parse(params)?, &ctx).await,
            "graft.pulls.files" => self.pulls_files(parse(params)?, &ctx).await,
            "graft.pulls.checks" => self.pulls_checks(parse(params)?, &ctx).await,
            "graft.issues.list" => self.issues_list(parse(params)?, &ctx).await,
            "graft.issues.get" => self.issues_get(parse(params)?, &ctx).await,
            "graft.pipelines.list" => self.pipelines_list(parse(params)?, &ctx).await,
            "graft.pipelines.get" => self.pipelines_get(parse(params)?, &ctx).await,
            "graft.pipelines.act" => self.pipelines_act(parse(params)?, &ctx).await,
            "graft.pipelines.inputs" => self.pipelines_inputs(parse(params)?, &ctx).await,
            "graft.pipelines.dispatch" => self.pipelines_dispatch(parse(params)?, &ctx).await,
            "graft.pipelines.states" => self.pipelines_states(parse(params)?, &ctx).await,
            "graft.stack.list" => self.stack_list(parse(params)?, &ctx).await,
            "graft.stack.new" => self.stack_new(parse(params)?, &ctx).await,
            "graft.stack.parent" => self.stack_parent(parse(params)?, &ctx).await,
            "graft.stack.restack" => self.stack_restack(parse(params)?, &ctx).await,
            "graft.stack.sync" => self.stack_sync(parse(params)?, &ctx).await,
            "graft.stack.push" => self.stack_push(parse(params)?, &ctx).await,
            "graft.stack.remove" => self.stack_remove(parse(params)?, &ctx).await,
            "graft.stack.pulls" => self.stack_pulls(parse(params)?, &ctx).await,
            "graft.stack.submit" => self.stack_submit(parse(params)?, &ctx).await,
            "graft.fixup.commits" => self.fixup_commits(parse(params)?, &ctx).await,
            "graft.fixup.commit" => self.fixup_commit(parse(params)?, &ctx).await,
            "graft.fixup.squash" => self.fixup_squash(parse(params)?, &ctx).await,
            "graft.absorb.plan" => self.absorb_plan(parse(params)?, &ctx).await,
            "graft.absorb.run" => self.absorb_run(parse(params)?, &ctx).await,
            "graft.bisect.state" => self.bisect_state(parse(params)?, &ctx).await,
            "graft.bisect.start" => self.bisect_start(parse(params)?, &ctx).await,
            "graft.bisect.mark" => self.bisect_mark(parse(params)?, &ctx).await,
            "graft.bisect.reset" => self.bisect_reset(parse(params)?, &ctx).await,
            "graft.bisect.replay" => self.bisect_replay(parse(params)?, &ctx).await,
            "graft.patch.create" => self.patch_create(parse(params)?, &ctx).await,
            "graft.patch.preview" => self.patch_preview(parse(params)?, &ctx).await,
            "graft.patch.apply" => self.patch_apply(parse(params)?, &ctx).await,
            "graft.patch.fetch" => self.patch_fetch(parse(params)?, &ctx).await,
            "graft.config.list" => self.config_list(parse(params)?, &ctx).await,
            "graft.config.set" => self.config_set(parse(params)?, &ctx).await,
            "graft.config.unset" => self.config_unset(parse(params)?, &ctx).await,
            "graft.config.attributes" => self.config_attributes(parse(params)?, &ctx).await,
            "graft.config.hooks" => self.config_hooks(parse(params)?, &ctx).await,
            "graft.rewrite.state" => self.rewrite_state(parse(params)?, &ctx).await,
            "graft.rewrite.preview" => self.rewrite_preview(parse(params)?, &ctx).await,
            "graft.rewrite.run" => self.rewrite_run(parse(params)?, &ctx).await,
            "graft.rewrite.restore" => self.rewrite_restore(parse(params)?, &ctx).await,
            "graft.rewrite.forget" => self.rewrite_forget(parse(params)?, &ctx).await,
            "graft.rewrite.extract" => self.rewrite_extract(parse(params)?, &ctx).await,
            "graft.repos.overview" => {
                self.repos(parse(params)?, ReposAction::Overview, &ctx)
                    .await
            }
            "graft.repos.fetch" => self.repos(parse(params)?, ReposAction::Fetch, &ctx).await,
            "graft.repos.pull" => self.repos(parse(params)?, ReposAction::Pull, &ctx).await,
            "graft.projects.list" => self.projects_list(parse(params)?, &ctx).await,
            "graft.projects.board" => self.projects_board(parse(params)?, &ctx).await,
            "graft.hosting.file" => self.hosting_file(parse(params)?, &ctx).await,
            "providers.call" => self.provide(parse(params)?, &ctx).await,
            "mcp.call" => self.mcp_call(parse(params)?, &ctx).await,
            other => Err(RpcError::method_not_found(other)),
        }
    }

    // ---------------------------------------------------------- providers

    /// `providers.call`: the host forwards another sprout's call to an interface Graft provides. Only `scm`,
    /// with `status`, `diff`, `branch` and `worktrees`, which answer as `graft.status`, `graft.diff`,
    /// `graft.snapshot` and `graft.worktree.list` do (the same parameters, `root` included, and the same results).
    /// Croft has no schema for `scm` yet, so the shape is Graft's own until it does.
    async fn provide(self: &Arc<Self>, p: ProvideParams, ctx: &Context) -> Result<Value, RpcError> {
        if p.interface != "scm" {
            return Err(RpcError::method_not_found(&format!(
                "{}/{}",
                p.interface, p.method
            )));
        }
        if !["status", "diff", "branch", "worktrees"].contains(&p.method.as_str()) {
            return Err(RpcError::method_not_found(&format!("scm/{}", p.method)));
        }
        self.open_for_caller(&p.params).await?;
        match p.method.as_str() {
            "status" => self.status(parse(p.params)?, ctx).await,
            "diff" => self.diff(parse(p.params)?, ctx).await,
            "branch" => {
                let q: RootParams = parse(p.params)?;
                Ok(snapshot_json(&self.session(&q.root)?.snapshot()))
            }
            _ => self.worktrees(parse(p.params)?, ctx).await,
        }
    }

    /// Opens the root a request names when it isn't open: another sprout can't send `graft.open`, and a view
    /// doesn't know the sidecar was restarted. Only a `croft://` root, which the host places under Graft's permissions: a bare path would let
    /// any caller have git run in a folder of its choosing (Threat Model).
    async fn open_for_caller(self: &Arc<Self>, params: &Value) -> Result<(), RpcError> {
        let Some(root) = params.get("root").and_then(Value::as_str) else {
            return Ok(());
        };
        if root.starts_with("croft://") && self.session(root).is_err() {
            self.open(RootParams {
                root: root.to_owned(),
            })
            .await?;
        }
        Ok(())
    }

    // ---------------------------------------------------------- session

    async fn open(self: &Arc<Self>, p: RootParams) -> Result<Value, RpcError> {
        self.closed.lock().unwrap().remove(&p.root);
        let path = self.resolve_root(&p.root).await?;
        let this = Arc::clone(self);
        let opened = blocking(move || this.sessions.open(&path)).await??;
        if p.root.starts_with("croft://") {
            if let Some(session) = &opened.session {
                self.watch_root(&p.root).await;
                self.contribute_open(&p.root, &session.snapshot()).await;
            }
        }
        let snapshot = opened
            .session
            .as_ref()
            .map(|s| snapshot_json(&s.snapshot()));
        Ok(json!({
            "sessionId": p.root,
            "isRepo": opened.session.is_some(),
            "gitVersion": opened.git_version,
            "snapshot": snapshot,
        }))
    }

    async fn close(self: &Arc<Self>, p: RootParams) -> Result<Value, RpcError> {
        self.closed.lock().unwrap().insert(p.root.clone());
        // A root the host never placed has nothing to close.
        let Ok(path) = self.path_of(&p.root) else {
            return Ok(json!({}));
        };
        self.unwatch_root(&p.root).await;
        self.hide_root(&p.root);
        self.forget_root(&p.root);
        let this = Arc::clone(self);
        blocking(move || {
            this.graphs.lock().unwrap().remove(&path);
            this.sessions.close(&path);
        })
        .await?;
        Ok(json!({}))
    }

    // ---------------------------------------------------------- changes

    async fn status(self: &Arc<Self>, p: StatusParams, ctx: &Context) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let version = session.snapshot().status_version;
        let tree = read(session, ctx, move |r| {
            Ok(read_status(
                r.runner(),
                r.cwd(),
                StatusOptions::default(),
                p.include_submodules,
                r.cancel_token(),
            )?)
        })
        .await?;
        Ok(status_json(&tree, version))
    }

    async fn diff(self: &Arc<Self>, p: DiffParams, ctx: &Context) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let path = p.path.resolve()?;
        let target = match p.side {
            Side::Name(name) if name == "index" => DiffTarget::Staged,
            Side::Name(name) if name == "worktree" => DiffTarget::Unstaged,
            Side::Name(_) => return Err(RpcError::params("side is index, worktree or { commit }")),
            Side::Commit { commit } => DiffTarget::Commit(plain_name(&commit)?),
            Side::Since { since } => DiffTarget::Between {
                from: plain_name(&since)?,
                to: "HEAD".to_owned(),
            },
        };
        let options = DiffOptions {
            context_lines: p.context,
            ..DiffOptions::default()
        };
        read(session, ctx, move |r| {
            let diff = read_diff(
                r.runner(),
                r.cwd(),
                &target,
                options,
                std::slice::from_ref(&path),
                r.cancel_token(),
            )?;
            let file = diff.files.iter().find(|f| f.file.path == path);
            Ok(diff_json(file))
        })
        .await
    }

    async fn file(self: &Arc<Self>, p: FileParams, ctx: &Context) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let path = p.path.resolve()?;
        let source = file_source(p.side)?;
        read(session, ctx, move |r| {
            let file = read_file_text(r.runner(), r.cwd(), &source, &path, r.cancel_token())?;
            Ok(json!({ "text": file.text, "size": file.size }))
        })
        .await
    }

    /// An image of the repository, for a rendered Markdown file. Only names that say they are images.
    async fn file_image(self: &Arc<Self>, p: FileParams, ctx: &Context) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let path = p.path.resolve()?;
        let mime = image_mime(path.as_bytes()).ok_or_else(|| {
            RpcError::new(
                crate::error::FILE_NOT_TEXT,
                "GRAFT-S-FILE-NOTIMAGE",
                "That file is not an image Graft shows.",
            )
        })?;
        let source = file_source(p.side)?;
        read(session, ctx, move |r| {
            let bytes = read_file_bytes(r.runner(), r.cwd(), &source, &path, r.cancel_token())?;
            Ok(json!({ "base64": STANDARD.encode(&bytes), "mime": mime, "size": bytes.len() }))
        })
        .await
    }

    async fn stage(
        self: &Arc<Self>,
        p: StageParams,
        direction: Direction,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        // Resolve everything first, so a bad request changes nothing.
        let mut items = Vec::new();
        for item in &p.selection {
            let path = item.path.resolve()?;
            let selection = match (&item.hunks, &item.lines) {
                (None, None) => None,
                (hunks, lines) => Some(Selection {
                    hunks: ids(hunks.as_deref().unwrap_or(&[]))?,
                    lines: ids(lines.as_deref().unwrap_or(&[]))?,
                }),
            };
            items.push((path, selection));
        }
        let context = p.context;
        let observed = Arc::clone(&session);
        write(session, ctx, move |w| {
            let has_head = head_id(w).is_some();
            for (path, selection) in items {
                match selection {
                    Some(selection) => {
                        let target = match direction {
                            Direction::Stage => DiffTarget::Unstaged,
                            Direction::Unstage => DiffTarget::Staged,
                        };
                        let options = DiffOptions {
                            context_lines: context,
                            ..DiffOptions::default()
                        };
                        let diff = read_diff(
                            w.runner(),
                            w.cwd(),
                            &target,
                            options,
                            std::slice::from_ref(&path),
                            w.cancel_token(),
                        )?;
                        let Some(file) = diff.files.iter().find(|f| f.file.path == path) else {
                            return Err(RpcError::params("that file has no such change"));
                        };
                        apply_selection(
                            w.runner(),
                            w.cwd(),
                            file,
                            &selection,
                            direction,
                            w.cancel_token(),
                        )?;
                    }
                    None => {
                        let spec = literal_pathspec(&path);
                        let args: Vec<OsString> = match (direction, has_head) {
                            (Direction::Stage, _) => ["add", "-A", "--"].map(OsString::from).into(),
                            (Direction::Unstage, true) => {
                                ["restore", "--staged", "--"].map(OsString::from).into()
                            }
                            // Before the first commit there is no HEAD to restore from.
                            (Direction::Unstage, false) => {
                                ["rm", "--cached", "-r", "--quiet", "--ignore-unmatch", "--"]
                                    .map(OsString::from)
                                    .into()
                            }
                        };
                        let mut args = args;
                        args.push(spec);
                        w.run(&GitCommand::write(args))?;
                    }
                }
            }
            Ok(())
        })
        .await?;
        Ok(json!({ "statusVersion": observed.snapshot().status_version }))
    }

    async fn commit(self: &Arc<Self>, p: CommitParams, ctx: &Context) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let allowed: HashSet<String> = p.allow.into_iter().collect();
        let request = CommitRequest {
            message: if p.message.is_empty() {
                None
            } else {
                Some(p.message)
            },
            amend: p.amend,
            sign_off: p.signoff,
            no_verify: p.no_verify,
        };
        let id = write(session, ctx, move |w| {
            let report = check_staged(
                w.runner(),
                w.cwd(),
                &GuardConfig::default(),
                &allowed,
                w.cancel_token(),
            )?;
            if report.blocks() {
                let blocking: Vec<_> = report
                    .findings
                    .iter()
                    .filter(|f| f.severity == Severity::Block)
                    .cloned()
                    .collect();
                return Err(guard_blocked(&blocking));
            }
            Ok(commit(w.runner(), w.cwd(), &request, w.cancel_token())?)
        })
        .await?;
        Ok(json!({ "commit": id }))
    }

    async fn guard_check(
        self: &Arc<Self>,
        p: GuardParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let range = match (p.scope.as_str(), p.range) {
            ("staged", None) => None,
            ("range", Some(range)) => {
                let (from, to) = range
                    .split_once("..")
                    .map(|(from, to)| (from.to_owned(), to.trim_start_matches('.').to_owned()))
                    .filter(|(from, to)| {
                        [from, to]
                            .iter()
                            .all(|rev| !rev.is_empty() && !rev.starts_with('-'))
                    })
                    .ok_or_else(|| RpcError::params("`range` is two revisions: A..B."))?;
                Some((from, to))
            }
            _ => {
                return Err(RpcError::params(
                    "scope is staged, or range with `range` (push waits for the sync guards)",
                ))
            }
        };
        let session = self.session(&p.root)?;
        let allowed: HashSet<String> = p.allow.into_iter().collect();
        read(session, ctx, move |r| {
            let config = GuardConfig::default();
            let report = match range {
                None => check_staged(r.runner(), r.cwd(), &config, &allowed, r.cancel_token())?,
                Some((from, to)) => check_range(
                    r.runner(),
                    r.cwd(),
                    &from,
                    &to,
                    &config,
                    &allowed,
                    r.cancel_token(),
                )?,
            };
            Ok(json!({ "findings": findings_json(&report.findings), "blocks": report.blocks() }))
        })
        .await
    }

    // ------------------------------------------------------ sync, branches

    async fn fetch(self: &Arc<Self>, p: FetchParams, ctx: &Context) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let request = FetchRequest {
            remote: p.remote,
            submodules: p.submodules,
        };
        let (token, notifier) = (p.progress_token, ctx.clone());
        write(session, ctx, move |w| {
            let before = refs_listing(w)?;
            let on_progress: Arc<dyn Fn(Progress) + Send + Sync> = {
                let (token, notifier) = (token.clone(), notifier.clone());
                Arc::new(move |p| notifier.progress(&token, progress_json(&p)))
            };
            fetch(
                w.runner(),
                w.cwd(),
                &request,
                w.cancel_token(),
                Some(on_progress),
            )?;
            let after = refs_listing(w)?;
            let mut updated: Vec<&String> = after
                .iter()
                .filter(|(name, id)| before.get(*name) != Some(id))
                .map(|(name, _)| name)
                .chain(before.keys().filter(|name| !after.contains_key(*name)))
                .collect();
            updated.sort();
            Ok(json!({ "updated": updated }))
        })
        .await
    }

    async fn pull(self: &Arc<Self>, p: PullParams, ctx: &Context) -> Result<Value, RpcError> {
        let mode = match p.mode.as_str() {
            "ffOnly" => PullMode::FastForwardOnly,
            "rebase" => PullMode::Rebase,
            "merge" => PullMode::Merge,
            _ => return Err(RpcError::params("mode is merge, rebase or ffOnly")),
        };
        let session = self.session(&p.root)?;
        let git_dir = session.paths().git_dir.clone();
        let mut request = PullRequest::new(mode);
        request.auto_stash = p.auto_stash;
        let (token, notifier) = (p.progress_token, ctx.clone());
        let paths = session.paths().clone();
        write(session, ctx, move |w| {
            backup(w, &paths, "before pull");
            let before = head_id(w);
            let on_progress: Arc<dyn Fn(Progress) + Send + Sync> =
                Arc::new(move |p| notifier.progress(&token, progress_json(&p)));
            if let Err(error) = pull(
                w.runner(),
                w.cwd(),
                &request,
                w.cancel_token(),
                Some(on_progress),
            ) {
                // A merge or rebase that stops on conflicts is a result, not a failure: the banner shows it.
                if matches!(error, SyncError::Git(GitError::Failed { .. }))
                    && detect_operation(&git_dir).is_some()
                {
                    return Ok(json!({ "result": "conflicts" }));
                }
                return Err(error.into());
            }
            let after = head_id(w);
            let result = match (&before, &after) {
                (a, b) if a == b => "upToDate",
                (Some(old), Some(new)) => {
                    let ancestor = w
                        .run(&GitCommand::read(["merge-base", "--is-ancestor", old, new]))
                        .is_ok();
                    // A merge commit made now has the old head as its first parent, so "the old head is an
                    // ancestor" alone does not tell a fast-forward from a merge.
                    let made_merge = w
                        .run(&GitCommand::read(["rev-list", "--parents", "-n", "1", new]))
                        .map(|out| {
                            String::from_utf8_lossy(&out.stdout)
                                .split_whitespace()
                                .count()
                                > 2
                        })
                        .unwrap_or(false);
                    if ancestor && !made_merge {
                        "fastForward"
                    } else if mode == PullMode::Rebase {
                        "rebased"
                    } else {
                        "merged"
                    }
                }
                _ => "fastForward",
            };
            Ok(json!({ "result": result }))
        })
        .await
    }

    async fn push(self: &Arc<Self>, p: PushParams, ctx: &Context) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let current = session.snapshot().branch;
        let (token, notifier) = (p.progress_token.clone(), ctx.clone());
        write(session, ctx, move |w| {
            let remote = match p.remote {
                Some(remote) => remote,
                None => {
                    // The branch's own remote, else `origin`.
                    let configured = current.as_ref().and_then(|branch| {
                        let key = format!("branch.{branch}.remote");
                        let out = w.run(&GitCommand::read(["config", "--get", &key])).ok()?;
                        let value = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                        (!value.is_empty() && value != ".").then_some(value)
                    });
                    configured.unwrap_or_else(|| "origin".to_owned())
                }
            };
            let mut request = PushRequest::branch(remote.clone());
            // `git push -u <remote>` with no branch is refused by git ("the current branch has no upstream"), so a
            // first push names the current branch.
            let branch = p
                .branch
                .or_else(|| p.set_upstream.then(|| current.clone()).flatten());
            request.target = PushTarget::Branch(branch);
            request.set_upstream = p.set_upstream;
            request.force_with_lease = p.force_with_lease;
            let on_progress: Arc<dyn Fn(Progress) + Send + Sync> =
                Arc::new(move |p| notifier.progress(&token, progress_json(&p)));
            push(
                w.runner(),
                w.cwd(),
                &request,
                w.cancel_token(),
                Some(on_progress),
            )?;
            Ok(json!({ "pushed": true, "remote": remote }))
        })
        .await
    }

    async fn branches(self: &Arc<Self>, p: RootParams, ctx: &Context) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        read(session, ctx, |r| {
            let branches = list_branches(r.runner(), r.cwd(), r.cancel_token())?;
            let recent = recent_branches(r.runner(), r.cwd(), 10, r.cancel_token())?;
            Ok(branches_json(&branches, &recent))
        })
        .await
    }

    async fn worktrees(self: &Arc<Self>, p: RootParams, ctx: &Context) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        read(session, ctx, |r| {
            let list = list_worktrees(r.runner(), r.cwd(), r.cancel_token())?;
            Ok(worktrees_json(&list, containing(&list, r.cwd())))
        })
        .await
    }

    async fn checkout(
        self: &Arc<Self>,
        p: CheckoutParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let observed = Arc::clone(&session);
        let paths = session.paths().clone();
        write(session, ctx, move |w| {
            backup(w, &paths, "before checkout");
            if let Some(start) = &p.create_from {
                let mut request = CreateBranch::new(p.reference.clone());
                request.start = Some(start.clone());
                request.checkout = true;
                create_branch(w.runner(), w.cwd(), &request, w.cancel_token())?;
                return Ok(());
            }
            let branches = list_branches(w.runner(), w.cwd(), w.cancel_token())?;
            let target = if branches
                .iter()
                .any(|b| b.kind == BranchKind::Local && b.name == p.reference)
            {
                CheckoutTarget::Local(p.reference.clone())
            } else if branches
                .iter()
                .any(|b| b.kind == BranchKind::Remote && b.name == p.reference)
            {
                CheckoutTarget::Remote(p.reference.clone())
            } else {
                return Err(RpcError::new(
                    crate::error::NOT_FOUND,
                    "GIT-R-REF-NOTFOUND",
                    format!("There is no branch named {}.", p.reference),
                ));
            };
            Ok(checkout(w.runner(), w.cwd(), &target, w.cancel_token())?)
        })
        .await?;
        Ok(json!({ "snapshot": snapshot_json(&observed.snapshot()) }))
    }

    // ---------------------------------------------------- local history

    async fn history_list(
        self: &Arc<Self>,
        p: HistoryListParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        read(session, ctx, move |r| {
            let entries = history(r, &paths).list(Some(p.limit))?;
            Ok(json!({ "entries": entries.iter().map(history_json).collect::<Vec<_>>() }))
        })
        .await
    }

    /// A write: the working tree is stored as git objects to compare it.
    async fn history_files(
        self: &Arc<Self>,
        p: HistoryFilesParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        let id = plain_name(&p.id)?;
        write(session, ctx, move |w| {
            let changes = history(w, &paths).changes(&id)?;
            Ok(json!({
                "files": changes
                    .iter()
                    .map(|(since, path)| history_file_json(*since, path))
                    .collect::<Vec<_>>()
            }))
        })
        .await
    }

    async fn history_snapshot(
        self: &Arc<Self>,
        p: SnapshotNowParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        write(session, ctx, move |w| {
            let entry = history(w, &paths).take("manual", p.label.as_deref())?;
            Ok(json!({ "entry": entry.as_ref().map(history_json) }))
        })
        .await
    }

    async fn history_restore(
        self: &Arc<Self>,
        p: RestoreParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        let files = resolve_all(&p.files)?;
        let id = plain_name(&p.id)?;
        write(session, ctx, move |w| {
            let history = history(w, &paths);
            history.take("before restore", None)?;
            history.restore(&id, &files)?;
            Ok(json!({}))
        })
        .await
    }

    /// Rejects one hunk of a review: it leaves the files, after a snapshot.
    async fn hunk_revert(
        self: &Arc<Self>,
        p: HunkRevertParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        let path = p.path.resolve()?;
        let hunk = DiffId::from_hex(&p.hunk).ok_or_else(|| RpcError::params("not a hunk id"))?;
        let target = match p.since {
            Some(since) => DiffTarget::Between {
                from: plain_name(&since)?,
                to: "HEAD".to_owned(),
            },
            None => DiffTarget::Unstaged,
        };
        write(session, ctx, move |w| {
            let diff = read_diff(
                w.runner(),
                w.cwd(),
                &target,
                DiffOptions::default(),
                std::slice::from_ref(&path),
                w.cancel_token(),
            )?;
            let file = diff
                .files
                .iter()
                .find(|f| f.file.path == path)
                .ok_or(StageError::UnknownId(hunk))?;
            history(w, &paths).take("before reject", None)?;
            revert_selection(
                w.runner(),
                w.cwd(),
                file,
                &Selection::hunks([hunk]),
                w.cancel_token(),
            )?;
            Ok(json!({}))
        })
        .await
    }

    async fn discard(self: &Arc<Self>, p: DiscardParams, ctx: &Context) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        let files = resolve_all(&p.files)?;
        // An empty list must never mean every file.
        if files.is_empty() {
            return Err(RpcError::params("name the files to discard"));
        }
        write(session, ctx, move |w| {
            history(w, &paths).discard(&files, p.to_head)?;
            Ok(json!({}))
        })
        .await
    }

    // ------------------------------------------------------------ graph

    /// The laid-out history for one filter, read once per state of the refs.
    async fn graph_data(
        self: &Arc<Self>,
        root: &str,
        filter: GraphFilter,
        ctx: &Context,
    ) -> Result<Arc<GraphData>, RpcError> {
        let session = self.session(root)?;
        let path = self.path_of(root)?;
        let first_parent = filter.first_parent;
        let scope = scope_of(filter);
        let key = format!(
            "{}|{first_parent}|{scope:?}",
            session.snapshot().refs_version
        );
        let cached = self
            .graphs
            .lock()
            .unwrap()
            .get(&path)
            .filter(|g| g.key == key)
            .cloned();
        let data = match cached {
            Some(data) => data,
            None => {
                let built_key = key.clone();
                let git_dir = session.paths().git_dir.clone();
                let data = Arc::new(
                    read(Arc::clone(&session), ctx, move |r| {
                        let mut people = People::default();
                        let rows = if first_parent {
                            read_first_parent_log(
                                r.runner(),
                                r.cwd(),
                                &scope,
                                &mut people,
                                r.cancel_token(),
                            )?
                        } else {
                            read_log(
                                r.runner(),
                                r.cwd(),
                                &scope,
                                None,
                                &mut people,
                                r.cancel_token(),
                            )?
                        };
                        let layout = lay_out(&rows);
                        let mut labels: HashMap<String, Vec<Value>> = HashMap::new();
                        for b in list_branches(r.runner(), r.cwd(), r.cancel_token())? {
                            let kind = if b.kind == BranchKind::Local {
                                "local"
                            } else {
                                "remote"
                            };
                            labels.entry(b.id.clone()).or_default().push(
                                json!({ "name": b.name, "kind": kind, "current": b.current }),
                            );
                        }
                        for t in list_tags(r.runner(), r.cwd(), r.cancel_token())? {
                            labels
                                .entry(t.commit)
                                .or_default()
                                .push(json!({ "name": t.name, "kind": "tag", "current": false }));
                        }
                        let stashes = Stashes {
                            runner: r.runner(),
                            cwd: r.cwd(),
                            git_dir: &git_dir,
                            cancel: r.cancel_token(),
                        };
                        // A stash shows on the commit it was made on.
                        for (at, stash) in stashes.list()?.into_iter().enumerate() {
                            labels.entry(stash.base).or_default().push(json!({
                                "name": format!("stash@{{{at}}}"), "kind": "stash", "current": false
                            }));
                        }
                        let shelves = Shelves {
                            runner: r.runner(),
                            cwd: r.cwd(),
                            git_dir: &git_dir,
                            cancel: r.cancel_token(),
                        };
                        for shelf in shelves.list()? {
                            labels.entry(shelf.base).or_default().push(json!({
                                "name": format!("shelf: {}", shelf.name), "kind": "shelf", "current": false
                            }));
                        }
                        Ok(GraphData {
                            key: built_key,
                            rows,
                            layout,
                            people,
                            labels,
                        })
                    })
                    .await?,
                );
                self.graphs.lock().unwrap().insert(path, Arc::clone(&data));
                data
            }
        };
        Ok(data)
    }

    /// The rows of the filtered history that match, as positions in it, newest first.
    async fn graph_find(
        self: &Arc<Self>,
        p: GraphFindParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let filter = p.filter.unwrap_or_default();
        let first_parent = filter.first_parent;
        let scope = scope_of(filter.clone());
        let data = self.graph_data(&p.root, filter, ctx).await?;
        let query = p.query.trim().to_owned();
        if query.is_empty() {
            return Ok(json!({ "indices": [], "total": 0 }));
        }
        let kind = match p.kind.as_str() {
            "message" => Some(SearchKind::Message),
            "author" => Some(SearchKind::Author),
            "path" => Some(SearchKind::Path),
            "content" => Some(SearchKind::Content),
            "hash" | "authorType" => None,
            _ => return Err(RpcError::params("kind is not one graft.graph.find knows")),
        };
        let matches: HashSet<String> = match kind {
            Some(kind) => {
                let session = self.session(&p.root)?;
                read(session, ctx, move |r| {
                    Ok(search_log(
                        r.runner(),
                        r.cwd(),
                        &scope,
                        first_parent,
                        kind,
                        &query,
                        r.cancel_token(),
                    )?)
                })
                .await?
                .into_iter()
                .collect()
            }
            // What the rows already hold needs no second log.
            None => {
                let query = query.to_lowercase();
                data.rows
                    .iter()
                    .filter(|c| {
                        if p.kind == "hash" {
                            c.id.starts_with(&query)
                        } else {
                            author_type_name(c.author_type) == query
                        }
                    })
                    .map(|c| c.id.clone())
                    .collect()
            }
        };
        let found: Vec<usize> = data
            .rows
            .iter()
            .enumerate()
            .filter(|(_, c)| matches.contains(&c.id))
            .map(|(i, _)| i)
            .collect();
        let total = found.len();
        Ok(
            json!({ "indices": found.into_iter().take(FIND_LIMIT).collect::<Vec<_>>(), "total": total }),
        )
    }

    async fn graph(self: &Arc<Self>, p: GraphParams, ctx: &Context) -> Result<Value, RpcError> {
        let data = self
            .graph_data(&p.root, p.filter.unwrap_or_default(), ctx)
            .await?;
        let total = data.rows.len();
        if p.from >= total || p.count == 0 {
            return Ok(json!({ "rows": [], "runs": [], "total": total, "complete": true }));
        }
        let last = (p.from + p.count - 1).min(total - 1);
        let window = data.layout.window(p.from, last);
        let rows: Vec<Value> = window
            .rows
            .iter()
            .map(|row| {
                let commit = &data.rows[row.index];
                let author = data.people.get(commit.author);
                let committer = data.people.get(commit.committer);
                json!({
                    "index": row.index,
                    "hash": commit.id,
                    "parents": commit.parents,
                    "lane": row.lane,
                    "color": row.color,
                    "width": row.width,
                    "edges": row.edges.iter().map(|e| json!({
                        "kind": if e.kind() == Kind::Top { "top" } else { "bottom" },
                        "from": e.from(),
                        "to": e.to(),
                        "color": e.color(),
                    })).collect::<Vec<_>>(),
                    "refs": data.labels.get(&commit.id).cloned().unwrap_or_default(),
                    "subject": commit.subject,
                    "author": {
                        "name": author.name,
                        "email": author.email,
                        "type": author_type_name(commit.author_type),
                    },
                    "authorTime": commit.author_time,
                    "committer": committer.name,
                    "committerTime": commit.committer_time,
                })
            })
            .collect();
        let runs: Vec<Value> = window
            .runs
            .iter()
            .map(|r| json!({ "lane": r.lane, "first": r.first, "last": r.last, "color": r.color }))
            .collect();
        Ok(json!({ "rows": rows, "runs": runs, "total": total, "complete": true }))
    }

    async fn commit_details(
        self: &Arc<Self>,
        p: DetailsParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let hash = plain_name(&p.hash)?;
        read(session, ctx, move |r| {
            let details = read_details(r.runner(), r.cwd(), &hash, r.cancel_token())?;
            Ok(details_json(&details))
        })
        .await
    }
}
