// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Bisect's methods (Bisect). Each answers with the state afterwards. None runs a command of the user's: an
//! automatic bisect is `git bisect run` in their terminal, and the state read here follows it.

use std::sync::Arc;

use graft_core::bisect::{BisectError, Bisects, Commit, Mark, Start, State};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{self, RpcError};
use crate::methods::write;
use crate::server::{Context, Server};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StartParams {
    root: String,
    bad: String,
    good: String,
    term_old: Option<String>,
    term_new: Option<String>,
    #[serde(default)]
    first_parent: bool,
    #[serde(default)]
    here: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct MarkParams {
    root: String,
    mark: String,
    rev: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ReplayParams {
    root: String,
    log: String,
    #[serde(default)]
    here: bool,
}

impl From<BisectError> for RpcError {
    fn from(failure: BisectError) -> Self {
        let text = failure.to_string();
        let code = match failure {
            BisectError::Git(e) => return e.into(),
            BisectError::Invalid(_) => return RpcError::params(text),
            BisectError::Idle => "GIT-R-BISECT-IDLE",
            BisectError::Running => "GIT-R-BISECT-RUNNING",
            BisectError::Io(_) => "GIT-R-BISECT-IO",
        };
        RpcError::new(error::CONFLICT, code, text)
    }
}

fn commit_json(commit: &Commit) -> Value {
    json!({ "id": commit.id, "subject": commit.subject })
}

fn state_json(state: Option<State>) -> Value {
    let Some(state) = state else {
        return json!({ "bisect": null });
    };
    json!({ "bisect": {
        "folder": state.folder.to_string_lossy(),
        "temporary": state.temporary,
        "termOld": state.term_old,
        "termNew": state.term_new,
        "current": state.current.as_ref().map(commit_json),
        "left": state.left,
        "steps": state.steps,
        "range": state.range.iter().map(commit_json).collect::<Vec<_>>(),
        "found": state.found.as_ref().map(commit_json),
        "log": state.log,
    } })
}

impl Server {
    /// Runs `job`, then answers with the state. Queued with the repository's writes, even to read: a state read
    /// half-way through a step would be wrong.
    async fn bisect_job(
        self: &Arc<Self>,
        root: &str,
        ctx: &Context,
        job: impl FnOnce(&Bisects<'_>) -> Result<(), BisectError> + Send + 'static,
    ) -> Result<Value, RpcError> {
        let session = self.session(root)?;
        let paths = session.paths().clone();
        write(session, ctx, move |w| {
            let bisects = Bisects {
                runner: w.runner(),
                cwd: w.cwd(),
                common_dir: &paths.common_dir,
                cancel: w.cancel_token(),
            };
            job(&bisects)?;
            Ok(state_json(bisects.state()?))
        })
        .await
    }

    pub(crate) async fn bisect_state(
        self: &Arc<Self>,
        p: crate::wire::RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.bisect_job(&p.root, ctx, |_| Ok(())).await
    }

    pub(crate) async fn bisect_start(
        self: &Arc<Self>,
        p: StartParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let start = Start {
            bad: p.bad,
            good: p.good,
            terms: match (p.term_old, p.term_new) {
                (None, None) => None,
                (old, new) => Some((
                    old.unwrap_or_else(|| "good".to_owned()),
                    new.unwrap_or_else(|| "bad".to_owned()),
                )),
            },
            first_parent: p.first_parent,
            here: p.here,
        };
        self.bisect_job(&p.root, ctx, move |b| b.start(&start))
            .await
    }

    pub(crate) async fn bisect_mark(
        self: &Arc<Self>,
        p: MarkParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let mark = match p.mark.as_str() {
            "good" => Mark::Good,
            "bad" => Mark::Bad,
            "skip" => Mark::Skip,
            _ => return Err(RpcError::params("mark is good, bad or skip")),
        };
        self.bisect_job(&p.root, ctx, move |b| b.mark(mark, p.rev.as_deref()))
            .await
    }

    pub(crate) async fn bisect_reset(
        self: &Arc<Self>,
        p: crate::wire::RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.bisect_job(&p.root, ctx, |b| b.reset()).await
    }

    pub(crate) async fn bisect_replay(
        self: &Arc<Self>,
        p: ReplayParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.bisect_job(&p.root, ctx, move |b| b.replay(&p.log, p.here))
            .await
    }
}
