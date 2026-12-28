// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The Agents panel's methods (Agent Worktrees and Review).

use std::sync::Arc;

use graft_core::agents::{Agent, Agents};
use graft_core::git::{CancelToken, GitRunner};
use graft_core::review::{Comments, ReviewError};
use graft_core::worktree::WorktreeError;
use serde_json::{json, Value};

use crate::error::{self, RpcError};
use crate::methods::{read, write};
use crate::server::{Context, Server};
use crate::wire::*;

impl From<ReviewError> for RpcError {
    fn from(failure: ReviewError) -> Self {
        let text = failure.to_string();
        match failure {
            ReviewError::Empty => RpcError::params(text),
            ReviewError::Unknown => {
                RpcError::new(error::NOT_FOUND, "GRAFT-S-REVIEW-NOTFOUND", text)
            }
            ReviewError::Io(_) | ReviewError::Unreadable => {
                RpcError::new(error::INTERNAL_ERROR, "GRAFT-S-REVIEW-FAILED", text)
            }
        }
    }
}

fn comments_json(comments: &Comments) -> Result<Value, ReviewError> {
    Ok(json!({ "comments": comments.list()? }))
}

fn listed(
    runner: &GitRunner,
    cwd: &std::path::Path,
    cancel: &CancelToken,
) -> Result<Value, WorktreeError> {
    let agents = Agents {
        runner,
        cwd,
        cancel,
    };
    let rows: Vec<Value> = agents.list()?.iter().map(agent_json).collect();
    Ok(json!({ "agents": rows }))
}

fn agent_json(agent: &Agent) -> Value {
    let files: Vec<Value> = agent
        .files
        .iter()
        .map(|file| {
            json!({
                "path": file.path,
                "additions": file.additions,
                "deletions": file.deletions,
                "untracked": file.untracked,
                "overlaps": file.overlaps,
            })
        })
        .collect();
    json!({
        "path": agent.path,
        "branch": agent.branch,
        "base": agent.base,
        "mergeBase": agent.merge_base,
        "commits": agent.commits,
        "files": files,
        "changedAt": agent.changed_at,
    })
}

impl Server {
    pub(crate) async fn agents_list(
        self: &Arc<Self>,
        p: RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        read(session, ctx, |r| {
            Ok(listed(r.runner(), r.cwd(), r.cancel_token())?)
        })
        .await
    }

    pub(crate) async fn review_list(
        self: &Arc<Self>,
        p: RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let comments = Comments::new(&session.paths().common_dir);
        read(session, ctx, move |_| Ok(comments_json(&comments)?)).await
    }

    pub(crate) async fn review_add(
        self: &Arc<Self>,
        p: ReviewAddParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let comments = Comments::new(&session.paths().common_dir);
        write(session, ctx, move |_| {
            comments.add(&p.branch, &p.path, p.line, &p.text)?;
            Ok(comments_json(&comments)?)
        })
        .await
    }

    pub(crate) async fn review_resolve(
        self: &Arc<Self>,
        p: ReviewResolveParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let comments = Comments::new(&session.paths().common_dir);
        write(session, ctx, move |_| {
            comments.resolve(p.id)?;
            Ok(comments_json(&comments)?)
        })
        .await
    }

    pub(crate) async fn agents_new(
        self: &Arc<Self>,
        p: AgentNewParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        write(session, ctx, move |w| {
            let agents = Agents {
                runner: w.runner(),
                cwd: w.cwd(),
                cancel: w.cancel_token(),
            };
            let folder = agents.create(&p.base, &p.branch)?;
            let mut result = listed(w.runner(), w.cwd(), w.cancel_token())?;
            result["path"] = json!(folder.to_string_lossy());
            Ok(result)
        })
        .await
    }
}
