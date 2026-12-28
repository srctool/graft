// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The git config editor's methods (Git Config Editor). Changes are queued with the repository's writes and left
//! out of the operation log, since a value can be a secret.

use std::path::PathBuf;
use std::sync::Arc;

use graft_core::config::{known, Config, ConfigError, Scope};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{self, RpcError};
use crate::methods::write;
use crate::server::{Context, Server};
use crate::wire::RootParams;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SetParams {
    root: String,
    scope: String,
    key: String,
    value: String,
    #[serde(default)]
    add: bool,
    replaces: Option<String>,
    #[serde(default)]
    enable_worktree: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct UnsetParams {
    root: String,
    scope: String,
    key: String,
    value: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct AttributesParams {
    root: String,
    path: String,
}

impl From<ConfigError> for RpcError {
    fn from(failure: ConfigError) -> Self {
        let text = failure.to_string();
        let code = match failure {
            ConfigError::Git(e) => return e.into(),
            ConfigError::Invalid(_) => return RpcError::params(text),
            ConfigError::Managed => "GIT-R-CONFIG-MANAGED",
            ConfigError::NoWorktreeConfig => "GIT-R-CONFIG-WORKTREE",
            ConfigError::Io(_) => "GIT-R-CONFIG-IO",
        };
        RpcError::new(error::CONFLICT, code, text)
    }
}

fn scope(name: &str) -> Result<Scope, RpcError> {
    Scope::parse(name).ok_or_else(|| RpcError::params("scope is global, local or worktree"))
}

fn listing(config: &Config<'_>) -> Result<Value, ConfigError> {
    let entries: Vec<Value> = config
        .entries()?
        .iter()
        .map(|e| {
            let about = known(&e.key);
            json!({
                "scope": e.scope.name(),
                "origin": e.origin,
                "key": e.key,
                "value": e.value,
                "masked": e.masked,
                "overridden": e.overridden,
                "editable": e.editable,
                "type": about.map(|a| a.0),
                "doc": about.map(|a| a.1),
            })
        })
        .collect();
    let includes: Vec<Value> = config
        .includes()?
        .iter()
        .map(|i| {
            json!({
                "condition": i.condition,
                "path": i.path,
                "origin": i.origin,
                "applies": i.applies,
            })
        })
        .collect();
    Ok(json!({ "entries": entries, "includes": includes }))
}

impl Server {
    async fn config_job(
        self: &Arc<Self>,
        root: &str,
        ctx: &Context,
        job: impl FnOnce(&Config<'_>) -> Result<Value, ConfigError> + Send + 'static,
    ) -> Result<Value, RpcError> {
        let session = self.session(root)?;
        write(session, ctx, move |w| {
            let home = std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(PathBuf::from);
            Ok(job(&Config {
                runner: w.runner(),
                cwd: w.cwd(),
                cancel: w.cancel_token(),
                home,
            })?)
        })
        .await
    }

    pub(crate) async fn config_list(
        self: &Arc<Self>,
        p: RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.config_job(&p.root, ctx, listing).await
    }

    pub(crate) async fn config_set(
        self: &Arc<Self>,
        p: SetParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let at = scope(&p.scope)?;
        self.config_job(&p.root, ctx, move |c| {
            c.set(
                at,
                &p.key,
                &p.value,
                p.add,
                p.replaces.as_deref(),
                p.enable_worktree,
            )?;
            listing(c)
        })
        .await
    }

    pub(crate) async fn config_unset(
        self: &Arc<Self>,
        p: UnsetParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let at = scope(&p.scope)?;
        self.config_job(&p.root, ctx, move |c| {
            c.unset(at, &p.key, p.value.as_deref())?;
            listing(c)
        })
        .await
    }

    pub(crate) async fn config_attributes(
        self: &Arc<Self>,
        p: AttributesParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.config_job(&p.root, ctx, move |c| {
            let attributes: Vec<Value> = c
                .attributes(&p.path)?
                .into_iter()
                .map(|(name, value)| json!({ "name": name, "value": value }))
                .collect();
            Ok(json!({ "attributes": attributes }))
        })
        .await
    }

    pub(crate) async fn config_hooks(
        self: &Arc<Self>,
        p: RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.config_job(&p.root, ctx, |c| {
            let (folder, hooks) = c.hooks()?;
            let hooks: Vec<Value> = hooks
                .iter()
                .map(|h| json!({ "name": h.name, "runs": h.runs, "manager": h.manager }))
                .collect();
            Ok(json!({ "folder": folder, "hooks": hooks }))
        })
        .await
    }
}
