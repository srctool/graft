// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Fixup and absorb's methods (Fixup and Absorb).

use std::sync::Arc;

use graft_core::fixup::{Commit, FixupError, Fixups};
use graft_core::integrate::Outcome;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{self, RpcError};
use crate::methods::{backup, write};
use crate::server::{Context, Server};

#[derive(Debug, Deserialize)]
pub(crate) struct CommitParams {
    root: String,
    target: String,
    mode: String,
    message: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct AbsorbParams {
    root: String,
    token: String,
    targets: Vec<Option<String>>,
}

impl From<FixupError> for RpcError {
    fn from(failure: FixupError) -> Self {
        let text = failure.to_string();
        let code = match failure {
            FixupError::Git(e) => return e.into(),
            FixupError::Integrate(e) => return e.into(),
            FixupError::EmptyMessage => return RpcError::params(text),
            FixupError::NothingStaged => "GIT-R-FIXUP-NOSTAGED",
            FixupError::NotOffered => "GIT-R-FIXUP-TARGET",
            FixupError::NothingToSquash => "GIT-R-FIXUP-NONE",
            FixupError::Moved => "GIT-R-FIXUP-MOVED",
        };
        RpcError::new(error::CONFLICT, code, text)
    }
}

fn commits_json(commits: &[Commit]) -> Vec<Value> {
    commits
        .iter()
        .map(|c| json!({ "id": c.id, "subject": c.subject, "pushed": c.pushed, "fixup": c.fixup }))
        .collect()
}

fn done(outcome: Outcome) -> Value {
    let result = match outcome {
        Outcome::Conflicts => "conflicts",
        _ => "done",
    };
    json!({ "result": result })
}

impl Server {
    /// Runs a fixup action as a write, with a copy of the working tree in Local History first.
    async fn fixup_job<T: Send + 'static>(
        self: &Arc<Self>,
        root: &str,
        ctx: &Context,
        keep: bool,
        job: impl FnOnce(&Fixups<'_>) -> Result<T, FixupError> + Send + 'static,
    ) -> Result<T, RpcError> {
        let session = self.session(root)?;
        let paths = session.paths().clone();
        write(session, ctx, move |w| {
            if keep {
                backup(w, &paths, "fixup");
            }
            let fixups = Fixups {
                runner: w.runner(),
                cwd: w.cwd(),
                git_dir: &paths.git_dir,
                cancel: w.cancel_token(),
            };
            Ok(job(&fixups)?)
        })
        .await
    }

    pub(crate) async fn fixup_commits(
        self: &Arc<Self>,
        p: crate::wire::RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let commits = self.fixup_job(&p.root, ctx, false, |f| f.commits()).await?;
        Ok(json!({ "commits": commits_json(&commits) }))
    }

    pub(crate) async fn fixup_commit(
        self: &Arc<Self>,
        p: CommitParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        if !matches!(p.mode.as_str(), "fixup" | "amend" | "reword") {
            return Err(RpcError::params("mode is fixup, amend or reword"));
        }
        self.fixup_job(&p.root, ctx, true, move |f| {
            match p.mode.as_str() {
                "reword" => f.reword(&p.target, p.message.as_deref().unwrap_or_default())?,
                _ => f.fixup(&p.target)?,
            }
            if p.mode == "fixup" {
                return Ok(done(Outcome::Done));
            }
            Ok(done(f.squash()?))
        })
        .await
    }

    pub(crate) async fn fixup_squash(
        self: &Arc<Self>,
        p: crate::wire::RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.fixup_job(&p.root, ctx, true, |f| Ok(done(f.squash()?)))
            .await
    }

    pub(crate) async fn absorb_plan(
        self: &Arc<Self>,
        p: crate::wire::RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let plan = self.fixup_job(&p.root, ctx, false, |f| f.plan()).await?;
        let hunks: Vec<Value> = plan
            .hunks
            .iter()
            .map(|h| {
                json!({ "path": h.path, "line": h.line, "preview": h.preview, "target": h.target })
            })
            .collect();
        Ok(json!({ "token": plan.token, "hunks": hunks, "commits": commits_json(&plan.commits) }))
    }

    pub(crate) async fn absorb_run(
        self: &Arc<Self>,
        p: AbsorbParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.fixup_job(&p.root, ctx, true, move |f| {
            Ok(done(f.absorb(&p.token, &p.targets)?))
        })
        .await
    }
}
