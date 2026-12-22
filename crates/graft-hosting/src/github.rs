// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! GitHub, the one place that says so: its JSON mapped to the neutral types of [`crate::model`]. The shapes
//! are GitHub's GraphQL objects (`PullRequest`, `Issue`, `CheckRun`, `StatusContext`) and the REST repository
//! object. Anything the host leaves out is handled (a deleted account is `None`, a missing rollup is `None`),
//! and an object that cannot be a row at all (no number) is an error, not a guess.

use serde::Deserialize;
use serde_json::Value;

use crate::model::{
    ChangeRequest, ChangeState, Check, CheckState, ChecksSummary, HostedRepo, Issue, IssueState,
    Label, Person, ReviewState,
};

/// The host this provider speaks to. GitHub Enterprise Server is not matched in S1b.
pub const HOST: &str = "github.com";

#[derive(Debug, thiserror::Error)]
#[error("could not read what GitHub sent: {0}")]
pub struct MapError(pub String);

impl From<serde_json::Error> for MapError {
    fn from(error: serde_json::Error) -> Self {
        Self(error.to_string())
    }
}

#[derive(Deserialize)]
struct RawPerson {
    login: String,
    #[serde(default, rename = "avatarUrl")]
    avatar_url: Option<String>,
}

fn person(raw: Option<RawPerson>) -> Option<Person> {
    raw.map(|p| Person {
        login: p.login,
        avatar_url: p.avatar_url,
    })
}

#[derive(Deserialize)]
struct RawLabel {
    name: String,
    #[serde(default)]
    color: String,
}

#[derive(Deserialize, Default)]
struct Nodes<T> {
    #[serde(default = "Vec::new")]
    nodes: Vec<T>,
}

#[derive(Deserialize, Default)]
struct Count {
    #[serde(default, rename = "totalCount")]
    total_count: u32,
}

fn labels(raw: Option<Nodes<RawLabel>>) -> Vec<Label> {
    raw.map(|n| n.nodes)
        .unwrap_or_default()
        .into_iter()
        .map(|l| Label {
            name: l.name,
            color: l.color,
        })
        .collect()
}

#[derive(Deserialize)]
struct RawRepoRef {
    #[serde(rename = "nameWithOwner")]
    name_with_owner: String,
}

#[derive(Deserialize)]
struct RawRollup {
    state: String,
}

#[derive(Deserialize)]
struct RawCommit {
    #[serde(default, rename = "statusCheckRollup")]
    status_check_rollup: Option<RawRollup>,
}

#[derive(Deserialize)]
struct RawCommitNode {
    commit: RawCommit,
}

#[derive(Deserialize)]
struct RawPullRequest {
    number: u64,
    title: String,
    state: String,
    #[serde(default, rename = "isDraft")]
    is_draft: bool,
    #[serde(default)]
    author: Option<RawPerson>,
    #[serde(rename = "headRefName")]
    head_ref_name: String,
    #[serde(rename = "baseRefName")]
    base_ref_name: String,
    #[serde(default, rename = "headRefOid")]
    head_ref_oid: Option<String>,
    #[serde(default, rename = "headRepository")]
    head_repository: Option<RawRepoRef>,
    #[serde(default, rename = "isCrossRepository")]
    is_cross_repository: bool,
    #[serde(default)]
    labels: Option<Nodes<RawLabel>>,
    #[serde(default)]
    comments: Count,
    #[serde(default, rename = "reviewDecision")]
    review_decision: Option<String>,
    #[serde(default)]
    commits: Option<Nodes<RawCommitNode>>,
    #[serde(rename = "createdAt")]
    created_at: String,
    #[serde(rename = "updatedAt")]
    updated_at: String,
    url: String,
}

fn repo_from(name_with_owner: &str) -> Option<HostedRepo> {
    let (owner, name) = name_with_owner.split_once('/')?;
    Some(HostedRepo::new(HOST, owner, name))
}

/// One `PullRequest` node of a list or a detail query. The checks come from the head commit's
/// `statusCheckRollup`, when the query asked for it.
pub fn change_request(node: &Value) -> Result<ChangeRequest, MapError> {
    let raw: RawPullRequest = serde_json::from_value(node.clone())?;
    let state = match raw.state.as_str() {
        "OPEN" => ChangeState::Open,
        "CLOSED" => ChangeState::Closed,
        "MERGED" => ChangeState::Merged,
        other => return Err(MapError(format!("a pull request in the state {other}"))),
    };
    let review = match raw.review_decision.as_deref() {
        Some("APPROVED") => ReviewState::Approved,
        Some("CHANGES_REQUESTED") => ReviewState::ChangesRequested,
        Some("REVIEW_REQUIRED") => ReviewState::ReviewRequired,
        _ => ReviewState::None,
    };
    let checks = raw
        .commits
        .and_then(|c| c.nodes.into_iter().next())
        .and_then(|c| c.commit.status_check_rollup)
        .and_then(|r| rollup_state(&r.state))
        .map(|state| ChecksSummary { state });
    // Only a branch in another repository has a head repository worth naming.
    let head_repo = if raw.is_cross_repository {
        raw.head_repository
            .and_then(|r| repo_from(&r.name_with_owner))
    } else {
        None
    };
    Ok(ChangeRequest {
        number: raw.number,
        title: raw.title,
        state,
        draft: raw.is_draft,
        author: person(raw.author),
        head_ref: raw.head_ref_name,
        base_ref: raw.base_ref_name,
        head_sha: raw.head_ref_oid,
        head_repo,
        labels: labels(raw.labels),
        comments: raw.comments.total_count,
        review,
        checks,
        created_at: raw.created_at,
        updated_at: raw.updated_at,
        url: raw.url,
    })
}

/// The `statusCheckRollup` object of a head commit as a summary of its checks (`None` when its state is one
/// this code does not know).
pub fn change_request_checks(rollup: &Value) -> Result<Option<ChecksSummary>, MapError> {
    let state = rollup
        .get("state")
        .and_then(Value::as_str)
        .ok_or_else(|| MapError("a rollup with no state".to_owned()))?;
    Ok(rollup_state(state).map(|state| ChecksSummary { state }))
}

/// A commit's overall state (`StatusState`): `SUCCESS`, `FAILURE`, `ERROR`, `PENDING`, `EXPECTED`.
fn rollup_state(state: &str) -> Option<CheckState> {
    match state {
        "SUCCESS" => Some(CheckState::Success),
        "FAILURE" | "ERROR" => Some(CheckState::Failure),
        "PENDING" | "EXPECTED" => Some(CheckState::Running),
        _ => None,
    }
}

#[derive(Deserialize)]
struct RawIssue {
    number: u64,
    title: String,
    state: String,
    #[serde(default)]
    author: Option<RawPerson>,
    #[serde(default)]
    labels: Option<Nodes<RawLabel>>,
    #[serde(default)]
    assignees: Option<Nodes<RawPerson>>,
    #[serde(default)]
    comments: Count,
    #[serde(rename = "createdAt")]
    created_at: String,
    #[serde(rename = "updatedAt")]
    updated_at: String,
    url: String,
}

/// One `Issue` node of a list or a detail query.
pub fn issue(node: &Value) -> Result<Issue, MapError> {
    let raw: RawIssue = serde_json::from_value(node.clone())?;
    let state = match raw.state.as_str() {
        "OPEN" => IssueState::Open,
        "CLOSED" => IssueState::Closed,
        other => return Err(MapError(format!("an issue in the state {other}"))),
    };
    Ok(Issue {
        number: raw.number,
        title: raw.title,
        state,
        author: person(raw.author),
        labels: labels(raw.labels),
        assignees: raw
            .assignees
            .map(|a| a.nodes)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|p| person(Some(p)))
            .collect(),
        comments: raw.comments.total_count,
        created_at: raw.created_at,
        updated_at: raw.updated_at,
        url: raw.url,
    })
}

#[derive(Deserialize)]
struct RawContext {
    #[serde(rename = "__typename")]
    typename: String,
    // CheckRun
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default, rename = "detailsUrl")]
    details_url: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default, rename = "startedAt")]
    started_at: Option<String>,
    #[serde(default, rename = "completedAt")]
    completed_at: Option<String>,
    // StatusContext
    #[serde(default)]
    context: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default, rename = "targetUrl")]
    target_url: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default, rename = "createdAt")]
    created_at: Option<String>,
    #[serde(default, rename = "isRequired")]
    is_required: bool,
}

/// The contexts of a commit's `statusCheckRollup`: check runs and commit statuses, as one list of checks.
/// A context of a kind GitHub adds later is left out, not an error.
pub fn checks(contexts: &Value) -> Result<Vec<Check>, MapError> {
    let nodes = contexts
        .get("nodes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for node in nodes {
        let raw: RawContext = serde_json::from_value(node)?;
        match raw.typename.as_str() {
            "CheckRun" => {
                let name = raw.name.unwrap_or_default();
                let state = check_run_state(raw.status.as_deref(), raw.conclusion.as_deref());
                out.push(Check {
                    name,
                    state,
                    summary: raw.title.filter(|t| !t.is_empty()),
                    url: raw.details_url,
                    started_at: raw.started_at,
                    completed_at: raw.completed_at,
                    required: raw.is_required,
                });
            }
            "StatusContext" => {
                let state =
                    rollup_state(raw.state.as_deref().unwrap_or("")).unwrap_or(CheckState::Neutral);
                out.push(Check {
                    name: raw.context.unwrap_or_default(),
                    state,
                    summary: raw.description.filter(|d| !d.is_empty()),
                    url: raw.target_url,
                    started_at: raw.created_at.clone(),
                    completed_at: if state.is_pending() {
                        None
                    } else {
                        raw.created_at
                    },
                    required: raw.is_required,
                });
            }
            _ => {}
        }
    }
    Ok(out)
}

/// A check run's `status` (`QUEUED`, `IN_PROGRESS`, `COMPLETED`, ...) and `conclusion` (`SUCCESS`, `FAILURE`,
/// `NEUTRAL`, `CANCELLED`, `SKIPPED`, `TIMED_OUT`, `ACTION_REQUIRED`, `STALE`, `STARTUP_FAILURE`).
fn check_run_state(status: Option<&str>, conclusion: Option<&str>) -> CheckState {
    match status {
        Some("COMPLETED") => match conclusion {
            Some("SUCCESS") => CheckState::Success,
            Some("NEUTRAL") => CheckState::Neutral,
            Some("SKIPPED") => CheckState::Skipped,
            Some("CANCELLED") => CheckState::Cancelled,
            Some("ACTION_REQUIRED") => CheckState::ActionRequired,
            // FAILURE, TIMED_OUT, STARTUP_FAILURE, STALE and anything new: it did not pass.
            _ => CheckState::Failure,
        },
        Some("IN_PROGRESS") => CheckState::Running,
        // QUEUED, WAITING, PENDING, REQUESTED
        _ => CheckState::Queued,
    }
}

/// What GitHub says about a repository that matters here: its parent, when it is a fork.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoInfo {
    pub repo: HostedRepo,
    pub parent: Option<HostedRepo>,
    pub default_branch: String,
}

impl RepoInfo {
    /// The repository whose change requests and issues are listed: the parent of a fork, else the repository.
    pub fn target(&self) -> &HostedRepo {
        self.parent.as_ref().unwrap_or(&self.repo)
    }
}

/// The REST `GET /repos/{owner}/{repo}` object.
pub fn repo_info(json: &Value) -> Result<RepoInfo, MapError> {
    let name = |v: &Value| {
        v.get("full_name")
            .and_then(Value::as_str)
            .and_then(repo_from)
    };
    let repo = name(json).ok_or_else(|| MapError("a repository with no full_name".to_owned()))?;
    let parent = json.get("parent").and_then(name);
    let default_branch = json
        .get("default_branch")
        .and_then(Value::as_str)
        .unwrap_or("main")
        .to_owned();
    Ok(RepoInfo {
        repo,
        parent,
        default_branch,
    })
}

/// The signed-in account of `GET /user`: its login, and nothing else is kept.
pub fn account(json: &Value) -> Result<Person, MapError> {
    let login = json
        .get("login")
        .and_then(Value::as_str)
        .ok_or_else(|| MapError("an account with no login".to_owned()))?;
    Ok(Person {
        login: login.to_owned(),
        avatar_url: json
            .get("avatar_url")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}
