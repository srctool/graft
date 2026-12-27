// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Acting on issues: open, comment, edit, close, and start work on one (Issues).

use std::sync::Arc;

use graft_core::branch::{create_branch, CreateBranch};
use graft_hosting::github_client::GitHubClient;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::error::RpcError;
use crate::hosting::{HostHttp, RepoParam};
use crate::methods::write;
use crate::server::{Context, Server};

#[derive(Debug, Deserialize)]
pub(crate) struct CreateIssueParams {
    repo: RepoParam,
    title: String,
    #[serde(default)]
    body: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CommentParams {
    repo: RepoParam,
    number: u64,
    body: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct UpdateIssueParams {
    repo: RepoParam,
    number: u64,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    state: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct StartWorkParams {
    root: String,
    repo: RepoParam,
    number: u64,
    title: String,
}

/// `<number>-<slug>`: the title's words in lower case, kept short.
fn branch_name(number: u64, title: &str) -> String {
    let mut slug = String::new();
    for word in title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        if slug.chars().count() + word.chars().count() > 50 {
            break;
        }
        slug.push('-');
        slug.push_str(&word.to_lowercase());
    }
    format!("{number}{slug}")
}

impl Server {
    pub(crate) async fn issues_create(
        self: &Arc<Self>,
        p: CreateIssueParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        if p.title.trim().is_empty() {
            return Err(RpcError::params("an issue needs a title"));
        }
        let repo = p.repo.resolve()?;
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
        let number = client
            .create_issue(&repo, p.title.trim(), &p.body)
            .await
            .map_err(|e| self.write_failed(&e, ctx))?;
        Ok(json!({ "number": number }))
    }

    pub(crate) async fn issues_comment(
        self: &Arc<Self>,
        p: CommentParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        if p.body.trim().is_empty() {
            return Err(RpcError::params("a comment needs some text"));
        }
        let repo = p.repo.resolve()?;
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
        client
            .comment(&repo, p.number, &p.body)
            .await
            .map_err(|e| self.write_failed(&e, ctx))?;
        Ok(json!({}))
    }

    pub(crate) async fn issues_update(
        self: &Arc<Self>,
        p: UpdateIssueParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let mut changes = Map::new();
        if let Some(title) = p.title.filter(|t| !t.trim().is_empty()) {
            changes.insert("title".to_owned(), json!(title.trim()));
        }
        if let Some(body) = p.body {
            changes.insert("body".to_owned(), json!(body));
        }
        match p.state.as_deref() {
            None => {}
            Some(state @ ("open" | "closed")) => {
                changes.insert("state".to_owned(), json!(state));
            }
            Some(_) => return Err(RpcError::params("state is open or closed")),
        }
        if changes.is_empty() {
            return Err(RpcError::params("nothing to change"));
        }
        let repo = p.repo.resolve()?;
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
        client
            .update_issue(&repo, p.number, &Value::Object(changes))
            .await
            .map_err(|e| self.write_failed(&e, ctx))?;
        Ok(json!({}))
    }

    /// Makes and switches to the issue's branch, then assigns the user. The branch stands if assigning fails.
    pub(crate) async fn issues_start_work(
        self: &Arc<Self>,
        p: StartWorkParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let repo = p.repo.resolve()?;
        self.use_account_of(Some(&p.root)).await?;
        let token = self.reading_token().await?;
        let session = self.session(&p.root)?;
        let branch = branch_name(p.number, &p.title);
        let name = branch.clone();
        write(session, ctx, move |w| {
            let mut request = CreateBranch::new(name);
            request.checkout = true;
            create_branch(w.runner(), w.cwd(), &request, w.cancel_token())?;
            Ok(())
        })
        .await?;
        let mut assigned = false;
        if let Some(login) = self.login() {
            let http = HostHttp(self);
            let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
            assigned = client.assign(&repo, p.number, &login).await.is_ok();
        }
        Ok(json!({ "branch": branch, "assigned": assigned }))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_issue_title_makes_a_short_branch_name() {
        assert_eq!(
            super::branch_name(12, "Fix: the `graph` lanes!"),
            "12-fix-the-graph-lanes"
        );
        assert_eq!(super::branch_name(3, "???"), "3");
        assert!(super::branch_name(1, &"word ".repeat(40)).len() <= 60);
    }
}
