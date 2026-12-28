// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The CI page's methods (CI and Actions).

use std::sync::Arc;

use graft_hosting::error::HostError;
use graft_hosting::github_client::GitHubClient;
use graft_hosting::pipelines::{dispatch_inputs, Act, Filter, State};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::error::{RpcError, CONFLICT};
use crate::hosting::{host_error, HostHttp, RepoParam};
use crate::server::{Context, Server};

/// Jobs whose annotations are read with a run.
const ANNOTATED: usize = 10;

#[derive(Debug, Deserialize)]
pub(crate) struct ListParams {
    repo: RepoParam,
    workflow: Option<u64>,
    branch: Option<String>,
    status: Option<String>,
    actor: Option<String>,
    event: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RunParams {
    repo: RepoParam,
    id: u64,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ActParams {
    repo: RepoParam,
    id: u64,
    action: String,
    environment: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct InputsParams {
    repo: RepoParam,
    path: String,
    #[serde(rename = "ref")]
    reference: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct DispatchParams {
    repo: RepoParam,
    workflow: u64,
    #[serde(rename = "ref")]
    reference: String,
    #[serde(default)]
    inputs: Map<String, Value>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct StatesParams {
    repo: RepoParam,
}

fn refused(error: &HostError) -> RpcError {
    match error {
        HostError::Status(403 | 409 | 422) | HostError::Forbidden { sso: false } => RpcError::new(
            CONFLICT,
            "GIT-R-HOSTING-REFUSED",
            "GitHub turned this down. The run may not allow it now, or the token may not have write access to Actions.",
        ),
        _ => host_error(error),
    }
}

fn plain(text: &str) -> Result<&str, RpcError> {
    let fine = !text.is_empty() && !text.starts_with('/') && !text.contains(['\0', '\n']);
    fine.then_some(text)
        .filter(|t| !t.split('/').any(|s| s == ".."))
        .ok_or_else(|| RpcError::params("not a name"))
}

impl Server {
    pub(crate) async fn pipelines_list(
        self: &Arc<Self>,
        p: ListParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let repo = p.repo.resolve()?;
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
        let filter = Filter {
            workflow: p.workflow,
            branch: p.branch.as_deref(),
            status: p.status.as_deref(),
            actor: p.actor.as_deref(),
            event: p.event.as_deref(),
        };
        let pipelines = client
            .pipelines(&repo, &filter)
            .await
            .map_err(|e| self.read_failed(&e, ctx))?;
        let workflows = client
            .workflows(&repo)
            .await
            .map_err(|e| self.read_failed(&e, ctx))?;
        self.with_rate(&json!({ "pipelines": pipelines, "workflows": workflows }))
    }

    pub(crate) async fn pipelines_get(
        self: &Arc<Self>,
        p: RunParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let repo = p.repo.resolve()?;
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
        let failed = |e: HostError| self.read_failed(&e, ctx);
        let pipeline = client.pipeline(&repo, p.id).await.map_err(failed)?;
        let jobs = client.jobs(&repo, p.id).await.map_err(failed)?;
        let mut annotations = Vec::new();
        let done = jobs
            .iter()
            .filter(|j| matches!(j.state, State::Failure | State::Success));
        for job in done.take(ANNOTATED) {
            // A token that may not read them still shows the run.
            annotations.extend(client.annotations(&repo, job).await.unwrap_or_default());
        }
        let deployments = if pipeline.state == State::Awaiting {
            client.deployments(&repo, p.id).await.unwrap_or_default()
        } else {
            Vec::new()
        };
        self.with_rate(&json!({
            "pipeline": pipeline,
            "jobs": jobs,
            "annotations": annotations,
            "deployments": deployments,
        }))
    }

    pub(crate) async fn pipelines_act(
        self: &Arc<Self>,
        p: ActParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let _ = ctx;
        let repo = p.repo.resolve()?;
        let act = match (p.action.as_str(), p.environment) {
            ("rerun", None) => Some(Act::Rerun),
            ("rerunFailed", None) => Some(Act::RerunFailed),
            ("rerunDebug", None) => Some(Act::RerunDebug),
            ("cancel", None) => Some(Act::Cancel),
            ("approve", None) => Some(Act::Approve),
            ("approveDeployment", Some(_)) => None,
            _ => {
                return Err(RpcError::params(
                    "action is rerun, rerunFailed, rerunDebug, cancel, approve or approveDeployment (with environment)",
                ))
            }
        };
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
        match act {
            Some(act) => client.act(&repo, p.id, act).await,
            None => {
                let environment = p.environment.unwrap_or_default();
                client.approve_deployment(&repo, p.id, environment).await
            }
        }
        .map_err(|e| refused(&e))?;
        Ok(json!({}))
    }

    pub(crate) async fn pipelines_inputs(
        self: &Arc<Self>,
        p: InputsParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let repo = p.repo.resolve()?;
        let (path, reference) = (plain(&p.path)?, plain(&p.reference)?);
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
        let file = client
            .file_at(&repo, path, reference)
            .await
            .map_err(|e| self.read_failed(&e, ctx))?;
        self.with_rate(&json!({ "inputs": dispatch_inputs(&file) }))
    }

    pub(crate) async fn pipelines_dispatch(
        self: &Arc<Self>,
        p: DispatchParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let _ = ctx;
        let repo = p.repo.resolve()?;
        let reference = plain(&p.reference)?;
        if p.inputs.values().any(|v| !v.is_string()) {
            return Err(RpcError::params("each input is text"));
        }
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
        client
            .dispatch(&repo, p.workflow, reference, &Value::Object(p.inputs))
            .await
            .map_err(|e| refused(&e))?;
        Ok(json!({}))
    }

    pub(crate) async fn pipelines_states(
        self: &Arc<Self>,
        p: StatesParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let repo = p.repo.resolve()?;
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
        let states = client
            .branch_states(&repo)
            .await
            .map_err(|e| self.read_failed(&e, ctx))?;
        let commits: Map<String, Value> = states
            .into_iter()
            .map(|(sha, state)| (sha, json!(state)))
            .collect();
        self.with_rate(&json!({ "commits": commits }))
    }
}
