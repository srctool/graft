// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Pipelines (CI and Actions): runs, their jobs, steps and annotations, and what can be done with one. The
//! types are neutral; the calls below are GitHub Actions'. A job's full log is not read: GitHub serves it from
//! another host, which the sprout has no permission for, so the job's page is linked instead.

use serde::Serialize;
use serde_json::{json, Value};

use crate::error::HostError;
use crate::github_client::{seg, GitHubClient};
use crate::http::HttpClient;
use crate::model::HostedRepo;

const ACCEPT: &str = "application/vnd.github+json";

/// One run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pipeline {
    pub id: u64,
    /// The workflow's name, and the run's own title.
    pub name: String,
    pub title: String,
    pub number: u64,
    pub branch: Option<String>,
    pub sha: String,
    pub event: String,
    pub actor: Option<String>,
    pub state: State,
    pub url: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    Queued,
    Running,
    /// Waiting for someone to approve it.
    Awaiting,
    Success,
    Failure,
    Cancelled,
    Skipped,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Step {
    pub name: String,
    pub state: State,
    pub seconds: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Job {
    pub id: u64,
    pub name: String,
    pub state: State,
    pub seconds: Option<u64>,
    pub url: String,
    pub steps: Vec<Step>,
}

/// An error or warning a job reported on a line.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Annotation {
    pub job: String,
    pub level: String,
    pub path: String,
    pub line: u64,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Workflow {
    pub id: u64,
    pub name: String,
    pub path: String,
}

/// An environment a run waits to deploy to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Deployment {
    pub environment_id: u64,
    pub environment: String,
    pub can_approve: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Filter<'a> {
    pub workflow: Option<u64>,
    pub branch: Option<&'a str>,
    pub status: Option<&'a str>,
    pub actor: Option<&'a str>,
    pub event: Option<&'a str>,
}

/// What can be asked of a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Rerun,
    RerunFailed,
    RerunDebug,
    Cancel,
    /// A run from a fork that waits for a maintainer.
    Approve,
}

fn state(status: Option<&str>, conclusion: Option<&str>) -> State {
    match (status, conclusion) {
        (_, Some("success" | "neutral")) => State::Success,
        (_, Some("cancelled")) => State::Cancelled,
        (_, Some("skipped" | "stale")) => State::Skipped,
        (_, Some("action_required")) | (Some("waiting" | "action_required"), None) => {
            State::Awaiting
        }
        (_, Some(_)) => State::Failure,
        (Some("in_progress"), None) => State::Running,
        _ => State::Queued,
    }
}

fn text(node: &Value, key: &str) -> String {
    node[key].as_str().unwrap_or_default().to_owned()
}

fn pipeline(node: &Value) -> Option<Pipeline> {
    Some(Pipeline {
        id: node["id"].as_u64()?,
        name: text(node, "name"),
        title: text(node, "display_title"),
        number: node["run_number"].as_u64().unwrap_or(0),
        branch: node["head_branch"].as_str().map(str::to_owned),
        sha: text(node, "head_sha"),
        event: text(node, "event"),
        actor: node["actor"]["login"].as_str().map(str::to_owned),
        state: state(node["status"].as_str(), node["conclusion"].as_str()),
        url: text(node, "html_url"),
        created_at: text(node, "created_at"),
        updated_at: text(node, "updated_at"),
    })
}

/// Seconds since 1970 of `2026-01-02T03:04:05Z`, the only form these answers use.
fn instant(text: &str) -> Option<u64> {
    let number = |from: usize, to: usize| text.get(from..to)?.parse::<u64>().ok();
    let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
    let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
    if year < 1970 || !(1..=12).contains(&month) {
        return None;
    }
    // Days from the civil date, counting years from March so a leap day is last.
    let year = if month <= 2 { year - 1 } else { year };
    let of_era = year % 400;
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = year / 400 * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

fn seconds(node: &Value) -> Option<u64> {
    let from = instant(node["started_at"].as_str()?)?;
    let to = instant(node["completed_at"].as_str()?)?;
    Some(to.saturating_sub(from))
}

fn job(node: &Value) -> Option<Job> {
    let steps = node["steps"].as_array().map_or_else(Vec::new, |steps| {
        steps
            .iter()
            .map(|s| Step {
                name: text(s, "name"),
                state: state(s["status"].as_str(), s["conclusion"].as_str()),
                seconds: seconds(s),
            })
            .collect()
    });
    Some(Job {
        id: node["id"].as_u64()?,
        name: text(node, "name"),
        state: state(node["status"].as_str(), node["conclusion"].as_str()),
        seconds: seconds(node),
        url: text(node, "html_url"),
        steps,
    })
}

fn root(repo: &HostedRepo) -> String {
    format!("/repos/{}/{}", seg(&repo.owner), seg(&repo.name))
}

fn parse(body: &[u8]) -> Result<Value, HostError> {
    serde_json::from_slice(body).map_err(|_| HostError::Unexpected)
}

fn list<T>(json: &Value, item: impl Fn(&Value) -> Option<T>) -> Result<Vec<T>, HostError> {
    let nodes = json.as_array().ok_or(HostError::Unexpected)?;
    Ok(nodes.iter().filter_map(item).collect())
}

impl<H: HttpClient> GitHubClient<'_, H> {
    async fn read_json(&self, route: &str) -> Result<Value, HostError> {
        parse(&self.rest(route, ACCEPT).await?.body)
    }

    /// The newest 30 runs a filter lets through.
    pub async fn pipelines(
        &self,
        repo: &HostedRepo,
        filter: &Filter<'_>,
    ) -> Result<Vec<Pipeline>, HostError> {
        let mut route = root(repo);
        match filter.workflow {
            Some(id) => route.push_str(&format!("/actions/workflows/{id}/runs?per_page=30")),
            None => route.push_str("/actions/runs?per_page=30"),
        }
        for (key, value) in [
            ("branch", filter.branch),
            ("status", filter.status),
            ("actor", filter.actor),
            ("event", filter.event),
        ] {
            if let Some(value) = value.filter(|v| !v.is_empty()) {
                route.push_str(&format!("&{key}={}", seg(value)));
            }
        }
        list(&self.read_json(&route).await?["workflow_runs"], pipeline)
    }

    pub async fn workflows(&self, repo: &HostedRepo) -> Result<Vec<Workflow>, HostError> {
        let route = format!("{}/actions/workflows?per_page=100", root(repo));
        list(&self.read_json(&route).await?["workflows"], |w| {
            Some(Workflow {
                id: w["id"].as_u64()?,
                name: text(w, "name"),
                path: text(w, "path"),
            })
        })
    }

    pub async fn pipeline(&self, repo: &HostedRepo, id: u64) -> Result<Pipeline, HostError> {
        let route = format!("{}/actions/runs/{id}", root(repo));
        pipeline(&self.read_json(&route).await?).ok_or(HostError::Unexpected)
    }

    pub async fn jobs(&self, repo: &HostedRepo, id: u64) -> Result<Vec<Job>, HostError> {
        let route = format!("{}/actions/runs/{id}/jobs?per_page=100", root(repo));
        list(&self.read_json(&route).await?["jobs"], job)
    }

    /// The annotations of one job, the first 50.
    pub async fn annotations(
        &self,
        repo: &HostedRepo,
        job: &Job,
    ) -> Result<Vec<Annotation>, HostError> {
        let route = format!(
            "{}/check-runs/{}/annotations?per_page=50",
            root(repo),
            job.id
        );
        list(&self.read_json(&route).await?, |a| {
            Some(Annotation {
                job: job.name.clone(),
                level: text(a, "annotation_level"),
                path: text(a, "path"),
                line: a["start_line"].as_u64().unwrap_or(0),
                message: text(a, "message"),
            })
        })
    }

    pub async fn deployments(
        &self,
        repo: &HostedRepo,
        id: u64,
    ) -> Result<Vec<Deployment>, HostError> {
        let route = format!("{}/actions/runs/{id}/pending_deployments", root(repo));
        list(&self.read_json(&route).await?, |d| {
            Some(Deployment {
                environment_id: d["environment"]["id"].as_u64()?,
                environment: text(&d["environment"], "name"),
                can_approve: d["current_user_can_approve"].as_bool().unwrap_or(false),
            })
        })
    }

    pub async fn act(&self, repo: &HostedRepo, id: u64, act: Act) -> Result<(), HostError> {
        let what = match act {
            Act::Rerun | Act::RerunDebug => "rerun",
            Act::RerunFailed => "rerun-failed-jobs",
            Act::Cancel => "cancel",
            Act::Approve => "approve",
        };
        let body = if act == Act::RerunDebug {
            json!({ "enable_debug_logging": true })
        } else {
            json!({})
        };
        let route = format!("{}/actions/runs/{id}/{what}", root(repo));
        self.write("POST", &route, &body).await?;
        Ok(())
    }

    pub async fn approve_deployment(
        &self,
        repo: &HostedRepo,
        id: u64,
        environment: u64,
    ) -> Result<(), HostError> {
        let route = format!("{}/actions/runs/{id}/pending_deployments", root(repo));
        let body = json!({ "environment_ids": [environment], "state": "approved", "comment": "" });
        self.write("POST", &route, &body).await?;
        Ok(())
    }

    /// Starts a workflow by hand on `reference`.
    pub async fn dispatch(
        &self,
        repo: &HostedRepo,
        workflow: u64,
        reference: &str,
        inputs: &Value,
    ) -> Result<(), HostError> {
        let route = format!("{}/actions/workflows/{workflow}/dispatches", root(repo));
        self.write(
            "POST",
            &route,
            &json!({ "ref": reference, "inputs": inputs }),
        )
        .await?;
        Ok(())
    }

    /// The check rollup of the tip of each of the first 100 branches, by commit.
    pub async fn branch_states(
        &self,
        repo: &HostedRepo,
    ) -> Result<Vec<(String, State)>, HostError> {
        let query =
            "query($owner: String!, $name: String!) { repository(owner: $owner, name: $name) { \
             refs(refPrefix: \"refs/heads/\", first: 100) { nodes { target { ... on Commit { oid \
             statusCheckRollup { state } } } } } } }";
        let data = self
            .graphql(query, json!({ "owner": repo.owner, "name": repo.name }))
            .await?;
        list(&data["repository"]["refs"]["nodes"], |n| {
            let commit = &n["target"];
            let state = match commit["statusCheckRollup"]["state"].as_str()? {
                "SUCCESS" => State::Success,
                "FAILURE" | "ERROR" => State::Failure,
                _ => State::Running,
            };
            Some((commit["oid"].as_str()?.to_owned(), state))
        })
    }
}

/// One input of a workflow that can be started by hand.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Input {
    pub name: String,
    pub description: String,
    pub required: bool,
    pub default: String,
    /// `string`, `choice`, `boolean`, `number` or `environment`.
    pub kind: String,
    pub options: Vec<String>,
}

fn unquote(value: &str) -> String {
    let value = value.trim();
    for quote in ['"', '\''] {
        if let Some(inside) = value.strip_prefix(quote) {
            return inside.split(quote).next().unwrap_or_default().to_owned();
        }
    }
    value
        .split(" #")
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// The inputs of `on: workflow_dispatch:` in a workflow file, or `None` when it cannot be started by hand.
/// This reads the block layout workflows are written in, not all of YAML: what it cannot follow is left out,
/// and GitHub still checks what is sent.
pub fn dispatch_inputs(workflow: &str) -> Option<Vec<Input>> {
    let lines: Vec<(usize, &str)> = workflow
        .lines()
        .map(|l| (l.len() - l.trim_start().len(), l.trim()))
        .filter(|(_, l)| !l.is_empty() && !l.starts_with('#'))
        .collect();
    let on = lines.iter().position(|(indent, l)| {
        *indent == 0 && ["on:", "'on':", "\"on\":"].iter().any(|k| l.starts_with(k))
    })?;
    let mentioned = |l: &str| {
        l.split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .any(|word| word == "workflow_dispatch")
    };
    let inline = lines[on].1.split_once(':').map_or("", |(_, rest)| rest);
    let block: Vec<(usize, &str)> = lines[on + 1..]
        .iter()
        .take_while(|(indent, l)| *indent > 0 || l.starts_with('-'))
        .copied()
        .collect();
    let Some(at) = block.iter().position(|(_, l)| mentioned(l)) else {
        return mentioned(inline).then(Vec::new);
    };
    let base = block[at].0;
    let under: Vec<(usize, &str)> = block[at + 1..]
        .iter()
        .take_while(|(indent, _)| *indent > base)
        .copied()
        .collect();
    let Some(start) = under.iter().position(|(_, l)| l.starts_with("inputs:")) else {
        return Some(Vec::new());
    };
    let level = under[start].0;
    let mut inputs: Vec<Input> = Vec::new();
    let mut names = None;
    let mut in_options = false;
    for &(indent, line) in under[start + 1..].iter().take_while(|(i, _)| *i > level) {
        let names = *names.get_or_insert(indent);
        if indent == names {
            inputs.push(Input {
                name: unquote(line.split(':').next().unwrap_or_default()),
                kind: "string".to_owned(),
                ..Input::default()
            });
            in_options = false;
            continue;
        }
        let Some(input) = inputs.last_mut() else {
            continue;
        };
        if let Some(option) = line.strip_prefix("- ") {
            if in_options {
                input.options.push(unquote(option));
            }
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        in_options = key == "options";
        match key {
            "description" => input.description = unquote(value),
            "required" => input.required = unquote(value) == "true",
            "default" => input.default = unquote(value),
            "type" => input.kind = unquote(value),
            "options" => {
                if let Some(flow) = value.trim().strip_prefix('[') {
                    let flow = flow.trim_end_matches(']');
                    input.options = flow.split(',').map(unquote).collect();
                }
            }
            _ => {}
        }
    }
    Some(inputs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_inputs_of_a_workflow_started_by_hand() {
        let file = "name: CD\non:\n  push:\n    branches: [main]\n  workflow_dispatch:\n    inputs:\n      \
                    target:\n        description: 'Where to: \"here\"'\n        required: true\n        type: choice\n        \
                    options:\n          - staging\n          - production # live\n      dry:\n        type: boolean\n        \
                    default: false\njobs:\n  a:\n    runs-on: x\n";
        let inputs = dispatch_inputs(file).unwrap();
        assert_eq!(inputs.len(), 2);
        assert_eq!(inputs[0].name, "target");
        assert_eq!(inputs[0].description, "Where to: \"here\"");
        assert!(inputs[0].required);
        assert_eq!(inputs[0].options, ["staging", "production"]);
        assert_eq!(
            (inputs[1].kind.as_str(), inputs[1].default.as_str()),
            ("boolean", "false")
        );
    }

    #[test]
    fn knows_which_workflows_can_be_started_by_hand() {
        assert_eq!(
            dispatch_inputs("on: [push, workflow_dispatch]\n"),
            Some(vec![])
        );
        assert_eq!(dispatch_inputs("on:\n- workflow_dispatch\n"), Some(vec![]));
        assert_eq!(dispatch_inputs("on:\n  workflow_dispatch:\n"), Some(vec![]));
        assert_eq!(dispatch_inputs("on: push\njobs: {}\n"), None);
        assert_eq!(dispatch_inputs("name: x\n"), None);
    }

    #[test]
    fn a_run_is_told_by_its_status_and_conclusion_and_timed() {
        assert_eq!(state(Some("completed"), Some("timed_out")), State::Failure);
        assert_eq!(state(Some("waiting"), None), State::Awaiting);
        assert_eq!(state(Some("in_progress"), None), State::Running);
        assert_eq!(state(Some("queued"), None), State::Queued);
        assert_eq!(instant("1970-01-02T00:00:01Z"), Some(86_401));
        assert_eq!(instant("2026-03-01T00:00:00Z"), Some(1_772_323_200));
        assert_eq!(instant("never"), None);
    }
}
