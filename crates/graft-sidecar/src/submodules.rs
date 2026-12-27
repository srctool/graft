// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The `graft.submodule.*` methods (Submodules).

use std::path::PathBuf;
use std::sync::Arc;

use graft_core::session::{Session, Writer};
use graft_core::submodule::{SubmoduleError, Submodules};
use serde_json::{json, Value};

use crate::error::{self, RpcError};
use crate::methods::{backup, read, write};
use crate::server::{Context, Server};
use crate::wire::*;

impl From<SubmoduleError> for RpcError {
    fn from(failure: SubmoduleError) -> Self {
        let text = failure.to_string();
        match failure {
            SubmoduleError::Git(e) => e.into(),
            SubmoduleError::Invalid(_) => RpcError::params(text),
            SubmoduleError::Unknown => {
                RpcError::new(error::NOT_FOUND, "GIT-R-SUBMODULE-GONE", text)
            }
            SubmoduleError::Dirty => {
                RpcError::new(error::DIRTY_WORKTREE, "GIT-R-SUBMODULE-DIRTY", text)
            }
        }
    }
}

fn submodules<'a>(w: &'a Writer<'_>, top: &'a PathBuf) -> Submodules<'a> {
    Submodules {
        runner: w.runner(),
        top,
        cancel: w.cancel_token(),
    }
}

fn listing(subs: &Submodules<'_>) -> Value {
    let rows: Vec<Value> = subs
        .list()
        .iter()
        .map(|s| {
            json!({
                "path": s.path,
                "url": s.url,
                "branch": s.branch,
                "depth": s.depth,
                "initialized": s.initialized,
                "recorded": s.recorded,
                "head": s.head,
                "ahead": s.ahead_behind.map(|(a, _)| a),
                "behind": s.ahead_behind.map(|(_, b)| b),
                "dirty": s.dirty,
                "conflict": s.conflict,
                "urlDiffers": s.url_differs,
            })
        })
        .collect();
    json!({ "submodules": rows })
}

impl Server {
    pub(crate) async fn submodule_list(
        self: &Arc<Self>,
        p: RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let top = session.paths().top_level.clone();
        read(session, ctx, move |r| Ok(listing(&submodules(r, &top)))).await
    }

    /// An action on the submodules, after a Local History snapshot, answering with the new list.
    async fn submodule_change(
        self: &Arc<Self>,
        session: Arc<Session>,
        ctx: &Context,
        job: impl FnOnce(&Submodules<'_>) -> Result<(), SubmoduleError> + Send + 'static,
    ) -> Result<Value, RpcError> {
        let paths = session.paths().clone();
        write(session, ctx, move |w| {
            backup(w, &paths, "before submodule change");
            let subs = submodules(w, &paths.top_level);
            job(&subs)?;
            Ok(listing(&subs))
        })
        .await
    }

    pub(crate) async fn submodule_update(
        self: &Arc<Self>,
        p: SubmoduleUpdateParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        self.submodule_change(session, ctx, move |s| s.update(p.path.as_deref(), p.remote))
            .await
    }

    pub(crate) async fn submodule_sync(
        self: &Arc<Self>,
        p: RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        self.submodule_change(session, ctx, |s| s.sync()).await
    }

    pub(crate) async fn submodule_add(
        self: &Arc<Self>,
        p: SubmoduleAddParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        self.submodule_change(session, ctx, move |s| {
            s.add(&p.url, &p.path, p.branch.as_deref())
        })
        .await
    }

    pub(crate) async fn submodule_remove(
        self: &Arc<Self>,
        p: SubmodulePathParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        self.submodule_change(session, ctx, move |s| s.remove(&p.path))
            .await
    }

    pub(crate) async fn submodule_set(
        self: &Arc<Self>,
        p: SubmoduleSetParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        self.submodule_change(session, ctx, move |s| {
            s.set(&p.path, p.url.as_deref(), p.branch.as_deref())
        })
        .await
    }

    pub(crate) async fn submodule_stage(
        self: &Arc<Self>,
        p: SubmodulePathParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        self.submodule_change(session, ctx, move |s| s.stage(&p.path))
            .await
    }
}
