// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! `graft.reflog.*` (Reflog and Recovery): the timeline, the lost commits and the ways back.

use std::sync::Arc;

use graft_core::branch::{create_branch, CreateBranch};
use graft_core::reflog::{self as core, ReflogError};
use graft_core::session::{RepoPaths, Writer};
use serde_json::{json, Value};

use crate::error::{self, RpcError};
use crate::methods::{backup, read, write};
use crate::server::{Context, Server};
use crate::wire::*;

/// The most lost commits handed back; the newest are the ones looked for.
const LOST_LIMIT: usize = 200;

impl From<ReflogError> for RpcError {
    fn from(error: ReflogError) -> Self {
        let text = error.to_string();
        match error {
            ReflogError::Git(e) => e.into(),
            ReflogError::Branch(e) => e.into(),
            ReflogError::Output(_) => RpcError::new(error::GIT_FAILED, "GIT-X-PARSE-FAIL", text),
            ReflogError::NoBranch(_) | ReflogError::NoCommit(_) => {
                RpcError::new(error::NOT_FOUND, "GIT-R-REF-NOTFOUND", text)
            }
            ReflogError::CheckedOutElsewhere(_) => {
                RpcError::new(error::IN_OTHER_WORKTREE, "GIT-R-BRANCH-OTHERWT", text)
            }
        }
    }
}

impl Server {
    pub(crate) async fn reflog_list(
        self: &Arc<Self>,
        p: ReflogListParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        if let Some(name) = &p.reference {
            if name != "HEAD" && !name.starts_with("refs/heads/") {
                return Err(RpcError::params("ref is HEAD or a local branch"));
            }
        }
        read(session, ctx, move |r| {
            let entries = core::read_reflog(
                r.runner(),
                r.cwd(),
                p.reference.as_deref(),
                r.cancel_token(),
            )?;
            let total = entries.len();
            let page: Vec<Value> = entries
                .iter()
                .skip(p.from)
                .take(p.count)
                .map(|e| {
                    json!({
                        "ref": e.reference,
                        "new": e.new,
                        "old": e.old,
                        "time": e.time,
                        "message": e.message,
                    })
                })
                .collect();
            Ok(json!({ "entries": page, "total": total }))
        })
        .await
    }

    pub(crate) async fn reflog_lost(
        self: &Arc<Self>,
        p: RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        read(session, ctx, move |r| {
            let lost = core::lost_commits(r.runner(), r.cwd(), LOST_LIMIT, r.cancel_token())?;
            let commits: Vec<Value> = lost
                .iter()
                .map(|c| json!({ "hash": c.id, "time": c.time, "author": c.author, "subject": c.subject }))
                .collect();
            Ok(json!({ "commits": commits }))
        })
        .await
    }

    /// The branches moved from outside since the project was opened. It reads nothing: the session found them.
    pub(crate) fn reflog_rewrites(&self, p: RootParams) -> Result<Value, RpcError> {
        let rewrites: Vec<Value> = self
            .session(&p.root)?
            .rewrites()
            .iter()
            .map(
                |r| json!({ "branch": r.branch, "was": r.was, "now": r.now, "dropped": r.dropped }),
            )
            .collect();
        Ok(json!({ "rewrites": rewrites }))
    }

    pub(crate) fn reflog_dismiss(&self, p: ReflogDismissParams) -> Result<Value, RpcError> {
        self.session(&p.root)?.dismiss_rewrite(&p.branch);
        Ok(json!({}))
    }

    /// Runs one of the ways back as a write, and answers with the repository as it is afterwards.
    async fn recover(
        self: &Arc<Self>,
        root: &str,
        ctx: &Context,
        job: impl FnOnce(&Writer<'_>, &RepoPaths) -> Result<(), RpcError> + Send + 'static,
    ) -> Result<Value, RpcError> {
        let session = self.session(root)?;
        let observed = Arc::clone(&session);
        let paths = session.paths().clone();
        write(session, ctx, move |w| job(w, &paths)).await?;
        Ok(json!({ "snapshot": snapshot_json(&observed.snapshot()) }))
    }

    pub(crate) async fn reflog_branch(
        self: &Arc<Self>,
        p: ReflogBranchParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let root = p.root.clone();
        self.recover(&root, ctx, move |w, _| {
            let mut request = CreateBranch::new(p.name.clone());
            request.start = Some(p.commit.clone());
            create_branch(w.runner(), w.cwd(), &request, w.cancel_token())?;
            Ok(())
        })
        .await
    }

    pub(crate) async fn reflog_checkout(
        self: &Arc<Self>,
        p: ReflogCheckoutParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let root = p.root.clone();
        self.recover(&root, ctx, move |w, paths| {
            backup(w, paths, "before checkout");
            core::checkout_detached(w.runner(), w.cwd(), &p.commit, w.cancel_token())?;
            Ok(())
        })
        .await
    }

    pub(crate) async fn reflog_restore(
        self: &Arc<Self>,
        p: ReflogRestoreParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let root = p.root.clone();
        self.recover(&root, ctx, move |w, paths| {
            backup(w, paths, "before restoring a branch");
            core::restore_branch(w.runner(), w.cwd(), &p.branch, &p.commit, w.cancel_token())?;
            Ok(())
        })
        .await
    }
}
