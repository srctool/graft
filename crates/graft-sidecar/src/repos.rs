// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! **Graft: Repositories**: many projects looked at, fetched or pulled at once. One that fails doesn't stop the
//! rest, and each goes through its own write queue.

use std::sync::Arc;
use std::time::Duration;

use graft_core::git::CancelToken;
use graft_core::many::{fetch_one, pull_one, repo_state, Pulled, RepoState};
use graft_core::session::Session;
use serde_json::{json, Value};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::error::RpcError;
use crate::server::{Context, Server};
use crate::wire::{operation_name, ReposParams};

/// Repositories worked on at the same time.
const AT_ONCE: usize = 4;

#[derive(Clone, Copy)]
pub(crate) enum ReposAction {
    Overview,
    Fetch,
    Pull,
}

impl Server {
    pub(crate) async fn repos(
        self: &Arc<Self>,
        p: ReposParams,
        action: ReposAction,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        if p.roots.iter().any(|r| !r.starts_with("croft://")) {
            return Err(RpcError::params("a root is a croft:// address"));
        }
        let stop = CancelToken::new();
        let watch = {
            let (request, stop) = (ctx.cancel.clone(), stop.clone());
            tokio::spawn(async move {
                while !request.is_cancelled() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                stop.cancel();
            })
        };
        let total = p.roots.len();
        let title = match action {
            ReposAction::Overview => None,
            ReposAction::Fetch => Some(format!("Fetching {total} repositories")),
            ReposAction::Pull => Some(format!("Pulling {total} repositories")),
        };
        let job = match title {
            Some(title) => self.start_job(&title).await,
            None => None,
        };
        if let Some(job) = &job {
            self.running().insert(format!("job:{job}"), stop.clone());
        }

        let limit = Arc::new(Semaphore::new(AT_ONCE));
        let mut tasks = JoinSet::new();
        for (at, root) in p.roots.into_iter().enumerate() {
            let (server, stop, limit) = (Arc::clone(self), stop.clone(), limit.clone());
            tasks.spawn(async move {
                let _turn = limit.acquire_owned().await;
                (at, server.one_repo(root, action, stop).await)
            });
        }
        let mut rows = vec![Value::Null; total];
        let mut done = 0;
        while let Some(finished) = tasks.join_next().await {
            let (at, row) = finished.map_err(|_| RpcError::internal("a repository task failed"))?;
            rows[at] = row;
            done += 1;
            if let Some(job) = &job {
                let fraction = f64::from(done) / total.max(1) as f64;
                ctx.notify_request(
                    "jobs.update",
                    json!({ "token": job, "fraction": fraction, "message": format!("{done} of {total}") }),
                );
            }
        }
        watch.abort();
        if let Some(job) = job {
            self.running().remove(&format!("job:{job}"));
            ctx.notify_request("jobs.finish", json!({ "token": job }));
        }
        Ok(json!({ "repos": rows }))
    }

    async fn one_repo(
        self: Arc<Self>,
        root: String,
        action: ReposAction,
        stop: CancelToken,
    ) -> Value {
        let mut row = json!({ "root": root, "isRepo": true });
        match self.act_on(&root, action, stop.clone()).await {
            Ok(None) => row["isRepo"] = json!(false),
            Ok(Some((state, outcome, reason))) => {
                row["state"] = state_json(&state);
                if let Some(outcome) = outcome {
                    row["outcome"] = json!(outcome);
                }
                if let Some(reason) = reason {
                    row["reason"] = json!(reason);
                }
            }
            Err(error) => {
                let stopped = stop.is_cancelled();
                row["outcome"] = json!(if stopped { "skipped" } else { "failed" });
                row["reason"] = json!(if stopped {
                    "Stopped.".to_owned()
                } else {
                    reason_of(&error)
                });
            }
        }
        row
    }

    async fn act_on(
        self: &Arc<Self>,
        root: &str,
        action: ReposAction,
        stop: CancelToken,
    ) -> Result<Option<(RepoState, Option<&'static str>, Option<&'static str>)>, RpcError> {
        if stop.is_cancelled() {
            return Err(RpcError::cancelled());
        }
        let path = self.resolve_root(root).await?;
        let server = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            let Some(session) = server.sessions.open(&path)?.session else {
                return Ok(None);
            };
            let (outcome, reason) = run(&session, action, &stop)?;
            let paths = session.paths();
            let state = repo_state(
                server.sessions.runner(),
                &paths.top_level,
                &paths.git_dir,
                &stop,
            )?;
            Ok(Some((state, outcome, reason)))
        })
        .await
        .map_err(|_| RpcError::internal("a blocking task failed"))?
    }
}

type Outcome = (Option<&'static str>, Option<&'static str>);

fn run(session: &Session, action: ReposAction, stop: &CancelToken) -> Result<Outcome, RpcError> {
    let git_dir = session.paths().git_dir.clone();
    match action {
        ReposAction::Overview => Ok((None, None)),
        ReposAction::Fetch => session
            .write_as("graft.repos.fetch", stop, |w| {
                fetch_one(w.runner(), w.cwd(), w.cancel_token())
                    .map(|()| (Some("fetched"), None))
                    .map_err(RpcError::from)
            })
            .wait()?,
        ReposAction::Pull => session
            .write_as("graft.repos.pull", stop, move |w| {
                pull_one(w.runner(), w.cwd(), &git_dir, w.cancel_token())
                    .map(|pulled| match pulled {
                        Pulled::Pulled => (Some("pulled"), None),
                        Pulled::UpToDate => (Some("upToDate"), None),
                        Pulled::Skipped(why) => (Some("skipped"), Some(why)),
                    })
                    .map_err(RpcError::from)
            })
            .wait()?,
    }
}

/// The error's sentence, with git's own last word about it (already redacted).
fn reason_of(error: &RpcError) -> String {
    let said = error.data["detail"]["stderr"].as_str().and_then(|text| {
        text.lines()
            .find(|line| line.starts_with("fatal:") || line.starts_with("error:"))
    });
    match said {
        Some(said) => format!("{} {said}", error.message),
        None => error.message.clone(),
    }
}

fn state_json(state: &RepoState) -> Value {
    json!({
        "branch": state.branch,
        "upstream": state.upstream,
        "ahead": state.ahead,
        "behind": state.behind,
        "upstreamGone": state.upstream_gone,
        "changes": state.changes,
        "operation": state.operation.map(operation_name),
    })
}
