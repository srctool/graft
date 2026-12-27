// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The `graft.conflict.*` methods (Branches and Tags, Conflicts).

use std::sync::Arc;

use graft_core::conflict::{ConflictError, Conflicts, Side, Version};
use graft_core::session::{RepoPaths, Session, Writer};
use serde_json::{json, Value};

use crate::error::{self, RpcError};
use crate::methods::{backup, read, write};
use crate::server::{Context, Server};
use crate::wire::*;

impl From<ConflictError> for RpcError {
    fn from(failure: ConflictError) -> Self {
        let text = failure.to_string();
        match failure {
            ConflictError::Git(e) => e.into(),
            ConflictError::File(e) => e.into(),
            ConflictError::NotInConflict => {
                RpcError::new(error::CONFLICT, "GIT-R-CONFLICT-NONE", text)
            }
            ConflictError::Submodule => {
                RpcError::new(error::CONFLICT, "GIT-R-CONFLICT-SUBMODULE", text)
            }
            ConflictError::Changed => {
                RpcError::new(error::CONFLICT, "GIT-R-CONFLICT-CHANGED", text)
            }
            ConflictError::Outside => {
                RpcError::new(error::CONFLICT, "GIT-R-CONFLICT-OUTSIDE", text)
            }
            ConflictError::NoTool => RpcError::new(error::CONFLICT, "GIT-R-CONFLICT-NOTOOL", text),
            ConflictError::Io(_) => {
                RpcError::new(error::GIT_FAILED, "GIT-R-CONFLICT-WRITEFAIL", text)
            }
        }
    }
}

fn conflicts<'a>(w: &'a Writer<'_>) -> Conflicts<'a> {
    Conflicts {
        runner: w.runner(),
        cwd: w.cwd(),
        cancel: w.cancel_token(),
    }
}

fn wire(version: Version) -> Value {
    match version {
        Version::Absent => json!({ "state": "absent" }),
        Version::Text(text) => json!({ "state": "text", "text": text }),
        Version::Binary => json!({ "state": "binary" }),
    }
}

/// A resolution overwrites the working file, so a snapshot is taken first.
async fn change(
    session: Arc<Session>,
    ctx: &Context,
    job: impl FnOnce(&Conflicts<'_>) -> Result<(), ConflictError> + Send + 'static,
) -> Result<Value, RpcError> {
    let paths: RepoPaths = session.paths().clone();
    write(session, ctx, move |w| {
        backup(w, &paths, "before resolving a conflict");
        job(&conflicts(w))?;
        Ok(json!({}))
    })
    .await
}

impl Server {
    pub(crate) async fn conflict_read(
        self: &Arc<Self>,
        p: ConflictParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let path = p.file.resolve()?;
        read(self.session(&p.root)?, ctx, move |r| {
            let c = conflicts(r).read(&path)?;
            Ok(json!({
                "base": wire(c.base),
                "ours": wire(c.ours),
                "theirs": wire(c.theirs),
                "result": wire(c.result),
                "tool": c.tool,
            }))
        })
        .await
    }

    pub(crate) async fn conflict_take(
        self: &Arc<Self>,
        p: ConflictTakeParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let side = match p.side.as_str() {
            "ours" => Side::Ours,
            "theirs" => Side::Theirs,
            _ => return Err(RpcError::params("side is ours or theirs")),
        };
        let path = p.file.resolve()?;
        change(self.session(&p.root)?, ctx, move |c| c.take(&path, side)).await
    }

    pub(crate) async fn conflict_resolve(
        self: &Arc<Self>,
        p: ConflictResolveParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let path = p.file.resolve()?;
        change(self.session(&p.root)?, ctx, move |c| {
            c.resolve(&path, &p.content, &p.before)
        })
        .await
    }

    pub(crate) async fn conflict_mergetool(
        self: &Arc<Self>,
        p: ConflictParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let path = p.file.resolve()?;
        change(self.session(&p.root)?, ctx, move |c| c.mergetool(&path)).await
    }
}
