// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! `graft.merge`, `graft.rebase`, `graft.cherryPick`, `graft.revert`, `graft.reset*` and `graft.operation.*`.

use std::path::PathBuf;
use std::sync::Arc;

use graft_core::integrate::{Integrate, IntegrateError, MergeOptions, Outcome, ResetMode, Resume};
use graft_core::session::{RepoPaths, Session, Writer};
use serde_json::{json, Value};

use crate::error::{self, RpcError};
use crate::methods::{backup, read, write};
use crate::server::{Context, Server};
use crate::wire::*;

impl From<IntegrateError> for RpcError {
    fn from(error: IntegrateError) -> Self {
        let text = error.to_string();
        match error {
            IntegrateError::Git(e) => e.into(),
            IntegrateError::Name(_) => RpcError::params(text),
            IntegrateError::DirtyWorktree => RpcError::new(
                error::DIRTY_WORKTREE,
                "GIT-R-WORKTREE-DIRTY",
                "Your local changes would be overwritten. Commit, stash or shelve them first.",
            ),
            IntegrateError::Busy => RpcError::new(
                error::CONFLICT,
                "GIT-R-OPERATION-BUSY",
                "A merge, rebase, cherry-pick or revert is waiting. Continue or abort it first.",
            ),
            IntegrateError::Idle => RpcError::new(
                error::CONFLICT,
                "GIT-R-OPERATION-NONE",
                "There is no operation to continue, skip or abort.",
            ),
        }
    }
}

fn integrate<'a>(w: &'a Writer<'_>, git_dir: &'a PathBuf) -> Integrate<'a> {
    Integrate {
        runner: w.runner(),
        cwd: w.cwd(),
        git_dir,
        cancel: w.cancel_token(),
    }
}

fn answer(outcome: Outcome) -> Value {
    let result = match outcome {
        Outcome::Done => "done",
        Outcome::UpToDate => "upToDate",
        Outcome::Staged => "staged",
        Outcome::Conflicts => "conflicts",
    };
    json!({ "result": result })
}

/// A mutation that runs after a snapshot of the working tree, so what it overwrites can be had back.
async fn change(
    session: Arc<Session>,
    ctx: &Context,
    before: &'static str,
    job: impl FnOnce(&Integrate<'_>) -> Result<Value, IntegrateError> + Send + 'static,
) -> Result<Value, RpcError> {
    let paths: RepoPaths = session.paths().clone();
    write(session, ctx, move |w| {
        backup(w, &paths, before);
        Ok(job(&integrate(w, &paths.git_dir))?)
    })
    .await
}

impl Server {
    pub(crate) async fn merge(
        self: &Arc<Self>,
        p: MergeParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let options = MergeOptions {
            no_ff: p.no_ff,
            squash: p.squash,
        };
        let session = self.session(&p.root)?;
        change(session, ctx, "before merge", move |i| {
            Ok(answer(i.merge(&p.reference, options)?))
        })
        .await
    }

    pub(crate) async fn rebase(
        self: &Arc<Self>,
        p: RebaseParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        change(session, ctx, "before rebase", move |i| {
            Ok(answer(i.rebase(&p.onto)?))
        })
        .await
    }

    pub(crate) async fn cherry_pick(
        self: &Arc<Self>,
        p: CommitsParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        change(session, ctx, "before cherry-pick", move |i| {
            Ok(answer(i.cherry_pick(&p.commits)?))
        })
        .await
    }

    pub(crate) async fn revert(
        self: &Arc<Self>,
        p: CommitsParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        change(session, ctx, "before revert", move |i| {
            Ok(answer(i.revert(&p.commits)?))
        })
        .await
    }

    pub(crate) async fn reset(
        self: &Arc<Self>,
        p: ResetParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let mode = match p.mode.as_str() {
            "soft" => ResetMode::Soft,
            "mixed" => ResetMode::Mixed,
            "hard" => ResetMode::Hard,
            _ => return Err(RpcError::params("mode is soft, mixed or hard")),
        };
        let session = self.session(&p.root)?;
        change(session, ctx, "before reset", move |i| {
            i.reset(&p.target, mode)?;
            Ok(json!({}))
        })
        .await
    }

    pub(crate) async fn reset_preview(
        self: &Arc<Self>,
        p: ResetPreviewParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let git_dir = session.paths().git_dir.clone();
        read(session, ctx, move |r| {
            let leaving = integrate(r, &git_dir).leaving(&p.target)?;
            let commits: Vec<Value> = leaving
                .commits
                .iter()
                .map(|c| json!({ "id": c.id, "subject": c.subject }))
                .collect();
            Ok(json!({
                "commits": commits,
                "total": leaving.total,
                "pushed": leaving.pushed,
                "changed": leaving.changed,
            }))
        })
        .await
    }

    pub(crate) async fn operation_status(
        self: &Arc<Self>,
        p: RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let git_dir = session.paths().git_dir.clone();
        read(session, ctx, move |r| {
            let progress = integrate(r, &git_dir).progress()?.map(|p| {
                json!({
                    "operation": operation_name(p.operation),
                    "step": p.step.map(|(at, _)| at),
                    "steps": p.step.map(|(_, of)| of),
                    "conflicts": p.conflicts,
                })
            });
            Ok(json!({ "progress": progress }))
        })
        .await
    }

    pub(crate) async fn operation_resume(
        self: &Arc<Self>,
        p: OperationParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let how = match p.action.as_str() {
            "continue" => Resume::Continue,
            "skip" => Resume::Skip,
            "abort" => Resume::Abort,
            _ => return Err(RpcError::params("action is continue, skip or abort")),
        };
        let session = self.session(&p.root)?;
        change(session, ctx, "before resuming", move |i| {
            Ok(answer(i.resume(how)?))
        })
        .await
    }
}
