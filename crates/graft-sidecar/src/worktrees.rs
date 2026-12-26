// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The worktree panel's methods (Worktrees).

use std::sync::Arc;

use graft_core::session::{Session, Writer};
use graft_core::worktree::{containing, Checkout, WorktreeError, Worktrees};
use serde_json::{json, Value};

use crate::error::{self, RpcError};
use crate::methods::{read, write};
use crate::server::{Context, Server};
use crate::wire::*;

impl From<WorktreeError> for RpcError {
    fn from(failure: WorktreeError) -> Self {
        let text = failure.to_string();
        match failure {
            WorktreeError::Git(e) => e.into(),
            WorktreeError::Parse(e) => e.into(),
            WorktreeError::Invalid(_) => RpcError::params(text),
            WorktreeError::Unknown => RpcError::new(error::NOT_FOUND, "GIT-R-WORKTREE-GONE", text),
            WorktreeError::Dirty => {
                RpcError::new(error::DIRTY_WORKTREE, "GIT-R-WORKTREE-DIRTY", text)
            }
        }
    }
}

fn worktrees<'a>(w: &'a Writer<'_>) -> Worktrees<'a> {
    Worktrees {
        runner: w.runner(),
        cwd: w.cwd(),
        cancel: w.cancel_token(),
    }
}

fn details(w: &Writer<'_>) -> Result<Value, WorktreeError> {
    let trees = worktrees(w);
    let list = trees.list()?;
    let current = containing(&list, w.cwd());
    let rows: Vec<Value> = list
        .iter()
        .enumerate()
        .map(|(i, tree)| {
            let standing = trees.standing(tree);
            json!({
                "path": tree.path,
                "head": tree.head,
                "branch": tree.branch,
                "current": current == Some(i),
                "main": i == 0,
                "bare": tree.bare,
                "detached": tree.detached,
                "locked": tree.locked,
                "prunable": tree.prunable,
                "changes": standing.changes,
                "ahead": standing.ahead_behind.map(|(a, _)| a),
                "behind": standing.ahead_behind.map(|(_, b)| b),
            })
        })
        .collect();
    Ok(json!({ "worktrees": rows }))
}

impl Server {
    async fn worktree_change(
        self: &Arc<Self>,
        session: Arc<Session>,
        ctx: &Context,
        job: impl FnOnce(&Worktrees<'_>) -> Result<(), WorktreeError> + Send + 'static,
    ) -> Result<Value, RpcError> {
        write(session, ctx, move |w| {
            job(&worktrees(w))?;
            Ok(details(w)?)
        })
        .await
    }

    pub(crate) async fn worktree_details(
        self: &Arc<Self>,
        p: RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        read(session, ctx, |r| Ok(details(r)?)).await
    }

    pub(crate) async fn worktree_add(
        self: &Arc<Self>,
        p: WorktreeAddParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let checkout = match p.mode.as_str() {
            "new" => Checkout::NewBranch {
                name: p.name,
                start: p.start.unwrap_or_else(|| "HEAD".to_owned()),
            },
            "existing" => Checkout::Existing(p.name),
            "detached" => Checkout::Detached(p.name),
            _ => return Err(RpcError::params("mode is new, existing or detached")),
        };
        self.worktree_change(session, ctx, move |w| {
            w.add(&checkout, p.path.as_deref()).map(|_| ())
        })
        .await
    }

    pub(crate) async fn worktree_move(
        self: &Arc<Self>,
        p: WorktreeMoveParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        self.worktree_change(session, ctx, move |w| w.move_to(&p.path, &p.to))
            .await
    }

    pub(crate) async fn worktree_lock(
        self: &Arc<Self>,
        p: WorktreeLockParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        self.worktree_change(session, ctx, move |w| w.lock(&p.path, p.reason.as_deref()))
            .await
    }

    pub(crate) async fn worktree_remove(
        self: &Arc<Self>,
        p: WorktreeRemoveParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        self.worktree_change(session, ctx, move |w| w.remove(&p.path, p.force))
            .await
    }

    pub(crate) async fn worktree_prune(
        self: &Arc<Self>,
        p: RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        self.worktree_change(session, ctx, |w| w.prune()).await
    }

    pub(crate) async fn worktree_repair(
        self: &Arc<Self>,
        p: WorktreeRepairParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        self.worktree_change(session, ctx, move |w| w.repair(p.path.as_deref()))
            .await
    }
}
