// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Acting on pull requests: review, merge, open one, and check one out (Pull Requests).

use std::sync::Arc;

use graft_core::git::GitCommand;
use graft_core::sync::{push, PushRequest, PushTarget};
use graft_hosting::error::HostError;
use graft_hosting::github;
use graft_hosting::github_client::GitHubClient;
use graft_hosting::model::HostedRepo;
use graft_hosting::remote::choose_remote;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{RpcError, CONFLICT};
use crate::hosting::{host_error, HostHttp, RepoParam};
use crate::methods::{backup, write};
use crate::server::{Context, Server};

#[derive(Debug, Deserialize)]
pub(crate) struct ReviewParams {
    repo: RepoParam,
    number: u64,
    event: String,
    #[serde(default)]
    body: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MergeParams {
    repo: RepoParam,
    number: u64,
    method: String,
    sha: String,
    #[serde(default)]
    delete_branch: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CreatePullParams {
    root: String,
    repo: RepoParam,
    title: String,
    base: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    draft: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CheckoutPullParams {
    root: String,
    repo: RepoParam,
    number: u64,
}

/// A refused write in words: a read's sentences don't say why a change was turned down.
pub(crate) fn refused(error: &HostError) -> RpcError {
    let message = match error {
        HostError::Status(405) => {
            "GitHub won't merge this pull request now. Checks, reviews or conflicts are in the way."
        }
        HostError::Status(409) => "The pull request changed since it was read. Refresh and look again.",
        HostError::Status(422) => {
            "GitHub turned this down. It may be your own pull request, or what you asked for is there already."
        }
        HostError::Forbidden { sso: false } | HostError::NotFound => {
            "GitHub did not allow this. The token may not have write access to the repository."
        }
        _ => return host_error(error),
    };
    RpcError::new(CONFLICT, "GIT-R-HOSTING-REFUSED", message)
}

/// The remote whose address is `repo`'s, and every remote as `(name, url)`.
fn remotes(out: &str) -> Vec<(String, String)> {
    out.split('\0')
        .filter_map(|entry| {
            let (key, url) = entry.split_once('\n')?;
            let name = key.strip_prefix("remote.")?.strip_suffix(".url")?;
            Some((name.to_owned(), url.to_owned()))
        })
        .collect()
}

pub(crate) fn hosted(url: &str) -> Option<HostedRepo> {
    choose_remote(std::iter::once(("origin", url)), github::HOST)
}

fn list_remotes() -> GitCommand {
    GitCommand::read(["config", "-z", "--get-regexp", r"^remote\..*\.url$"])
}

fn same(a: &HostedRepo, b: &HostedRepo) -> bool {
    a.owner.eq_ignore_ascii_case(&b.owner) && a.name.eq_ignore_ascii_case(&b.name)
}

impl Server {
    pub(crate) async fn pulls_review(
        self: &Arc<Self>,
        p: ReviewParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let event = match p.event.as_str() {
            "approve" => "APPROVE",
            "requestChanges" => "REQUEST_CHANGES",
            "comment" => "COMMENT",
            _ => {
                return Err(RpcError::params(
                    "event is approve, requestChanges or comment",
                ))
            }
        };
        if event != "APPROVE" && p.body.trim().is_empty() {
            return Err(RpcError::params("say something with the review"));
        }
        let repo = p.repo.resolve()?;
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
        client
            .submit_review(&repo, p.number, event, &p.body)
            .await
            .map_err(|e| self.write_failed(&e, ctx))?;
        Ok(json!({}))
    }

    pub(crate) fn write_failed(&self, error: &HostError, ctx: &Context) -> RpcError {
        match error {
            HostError::SignedOut => self.read_failed(error, ctx),
            _ => refused(error),
        }
    }

    pub(crate) async fn pulls_merge(
        self: &Arc<Self>,
        p: MergeParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        if !matches!(p.method.as_str(), "merge" | "squash" | "rebase") {
            return Err(RpcError::params("method is merge, squash or rebase"));
        }
        let repo = p.repo.resolve()?;
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
        client
            .merge_pull(&repo, p.number, &p.method, &p.sha)
            .await
            .map_err(|e| self.write_failed(&e, ctx))?;
        // Merged either way: a branch that stays is only said.
        let mut deleted = false;
        if let Some(branch) = &p.delete_branch {
            deleted = client.delete_branch(&repo, branch).await.is_ok();
        }
        Ok(json!({ "branchDeleted": deleted }))
    }

    /// Pushes the current branch and opens a pull request for it.
    pub(crate) async fn pulls_create(
        self: &Arc<Self>,
        p: CreatePullParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        if p.title.trim().is_empty() || p.base.trim().is_empty() {
            return Err(RpcError::params(
                "a pull request needs a title and a base branch",
            ));
        }
        let repo = p.repo.resolve()?;
        self.use_account_of(Some(&p.root)).await?;
        let token = self.reading_token().await?;
        let session = self.session(&p.root)?;
        let base = p.base.clone();
        let (branch, from) = write(session, ctx, move |w| {
            let text = |command: GitCommand| {
                w.runner()
                    .run(&command, w.cwd(), w.cancel_token())
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            };
            let branch = text(GitCommand::read([
                "symbolic-ref",
                "--quiet",
                "--short",
                "HEAD",
            ]))
            .map_err(|_| RpcError::params("check out a branch first"))?;
            if branch == base {
                return Err(RpcError::params("this is the base branch itself"));
            }
            let key = format!("branch.{branch}.remote");
            let remote = text(GitCommand::read(["config", "--get", &key]))
                .ok()
                .filter(|r| !r.is_empty() && r != ".")
                .unwrap_or_else(|| "origin".to_owned());
            // The address as written, not as an `insteadOf` rewrites it.
            let config = |name: &str| {
                let key = format!("remote.{remote}.{name}");
                text(GitCommand::read(["config", "--get", &key])).ok()
            };
            let url = config("pushurl")
                .or_else(|| config("url"))
                .unwrap_or_default();
            let mut request = PushRequest::branch(remote);
            request.target = PushTarget::Branch(Some(branch.clone()));
            request.set_upstream = true;
            push(w.runner(), w.cwd(), &request, w.cancel_token(), None)?;
            Ok((branch, hosted(&url)))
        })
        .await?;
        let head = match from {
            Some(from) if !same(&from, &repo) => format!("{}:{branch}", from.owner),
            _ => branch,
        };
        let http = HostHttp(self);
        let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
        let number = client
            .create_pull(&repo, p.title.trim(), &head, &p.base, &p.body, p.draft)
            .await
            .map_err(|e| self.write_failed(&e, ctx))?;
        Ok(json!({ "number": number }))
    }

    /// Fetches the pull request's commits into `pr/<n>` and switches to it. Local commits on it are never lost.
    pub(crate) async fn pulls_checkout(
        self: &Arc<Self>,
        p: CheckoutPullParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let repo = p.repo.resolve()?;
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        let number = p.number;
        write(session, ctx, move |w| {
            backup(w, &paths, "before checking out a pull request");
            let run = |command: GitCommand| w.runner().run(&command, w.cwd(), w.cancel_token());
            let listed = run(list_remotes())
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                .unwrap_or_default();
            let remote = remotes(&listed)
                .into_iter()
                .find(|(_, url)| hosted(url).is_some_and(|r| same(&r, &repo)))
                .map(|(name, _)| name)
                .filter(|name| !name.starts_with('-'))
                .ok_or_else(|| RpcError::params("no remote points at this repository"))?;
            let branch = format!("pr/{number}");
            let head = format!("refs/pull/{number}/head");
            let current = run(GitCommand::read([
                "symbolic-ref",
                "--quiet",
                "--short",
                "HEAD",
            ]))
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .unwrap_or_default();
            if current == branch {
                run(GitCommand::write(["fetch", "--", &remote, &head]))?;
                run(GitCommand::write(["merge", "--ff-only", "FETCH_HEAD"]))?;
            } else {
                // No `+`: git refuses to move a `pr/<n>` that has commits of its own.
                let spec = format!("{head}:refs/heads/{branch}");
                run(GitCommand::write(["fetch", "--", &remote, &spec]))?;
                run(GitCommand::write(["switch", &branch]))?;
            }
            Ok(json!({ "branch": branch }))
        })
        .await
    }
}
