// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! My Work and the notification inbox (My Work and Notifications). Both are the account's, not a repository's: a
//! project only says which profile's account to use.

use std::sync::Arc;

use graft_hosting::github_client::GitHubClient;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::RpcError;
use crate::hosting::HostHttp;
use crate::server::{Context, Server};

#[derive(Debug, Default, Deserialize)]
pub(crate) struct WorkParams {
    #[serde(default)]
    root: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct ReposParams {
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    page: Option<u32>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct MarkReadParams {
    #[serde(default)]
    root: Option<String>,
    id: String,
}

impl Server {
    pub(crate) async fn work_list(
        self: &Arc<Self>,
        p: WorkParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.use_account_of(p.root.as_deref()).await?;
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        GitHubClient::new(&http, Some(&token), &self.hosting.github)
            .my_work()
            .await
            .map_err(|e| self.read_failed(&e, ctx))
    }

    /// The signed-in account's repositories, to pick one to clone.
    pub(crate) async fn hosting_repos(
        self: &Arc<Self>,
        p: ReposParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        let found = GitHubClient::new(&http, Some(&token), &self.hosting.github)
            .user_repos(p.query.as_deref(), p.page.unwrap_or(1))
            .await
            .map_err(|e| self.read_failed(&e, ctx))?;
        serde_json::to_value(found).map_err(|_| RpcError::internal("hosting answer"))
    }

    pub(crate) async fn work_notifications(
        self: &Arc<Self>,
        p: WorkParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.use_account_of(p.root.as_deref()).await?;
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        let items = GitHubClient::new(&http, Some(&token), &self.hosting.github)
            .notifications()
            .await
            .map_err(|e| self.read_failed(&e, ctx))?;
        Ok(json!({ "items": items }))
    }

    pub(crate) async fn work_mark_read(
        self: &Arc<Self>,
        p: MarkReadParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let id =
            p.id.parse()
                .map_err(|_| RpcError::params("a notification id is a number"))?;
        self.use_account_of(p.root.as_deref()).await?;
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        GitHubClient::new(&http, Some(&token), &self.hosting.github)
            .mark_read(id)
            .await
            .map_err(|e| self.write_failed(&e, ctx))?;
        Ok(json!({}))
    }
}
