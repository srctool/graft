// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! History rewriting's methods (History Rewriting). Not offered to agents, and left out of the operation log: the
//! backup refs are how a rewrite is undone.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use graft_core::rewrite::{Operation, Rewrite, RewriteError};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{self, RpcError};
use crate::methods::{backup, write};
use crate::server::{Context, Server};
use crate::wire::RootParams;

#[derive(Debug, Deserialize)]
pub(crate) struct OperationParams {
    root: String,
    kind: String,
    path: Option<String>,
    text: Option<String>,
    size: Option<String>,
    from: Option<String>,
    name: Option<String>,
    email: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct BackupParams {
    root: String,
    backup: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ExtractParams {
    root: String,
    folder: String,
    name: String,
}

impl From<RewriteError> for RpcError {
    fn from(failure: RewriteError) -> Self {
        let text = failure.to_string();
        let code = match failure {
            RewriteError::Git(e) => return e.into(),
            RewriteError::Invalid(_) => return RpcError::params(text),
            RewriteError::NotInstalled => "GIT-R-REWRITE-TOOL",
            RewriteError::Dirty => "GIT-R-REWRITE-DIRTY",
            RewriteError::Busy => "GIT-R-REWRITE-BUSY",
            RewriteError::Worktrees => "GIT-R-REWRITE-WORKTREES",
            RewriteError::NoBackup => "GIT-R-REWRITE-NOBACKUP",
            RewriteError::Io(_) => "GIT-R-REWRITE-IO",
        };
        RpcError::new(error::CONFLICT, code, text)
    }
}

fn operation(p: &OperationParams) -> Result<Operation, RpcError> {
    let of = |v: &Option<String>| v.clone().unwrap_or_default();
    Ok(match p.kind.as_str() {
        "author" => Operation::Author {
            from: of(&p.from),
            name: of(&p.name),
            email: of(&p.email),
        },
        "removePath" => Operation::RemovePath { path: of(&p.path) },
        "replaceText" => Operation::ReplaceText { text: of(&p.text) },
        "stripLarge" => Operation::StripLarge { size: of(&p.size) },
        _ => return Err(RpcError::params("there is no such rewrite")),
    })
}

fn state(rewrite: &Rewrite<'_>) -> Result<Value, RewriteError> {
    let backups: Vec<Value> = rewrite
        .backups()?
        .iter()
        .map(|b| {
            let time = b.id.split('-').next().and_then(|t| t.parse::<u64>().ok());
            json!({ "id": b.id, "time": time.unwrap_or(0), "refs": b.refs })
        })
        .collect();
    Ok(json!({ "installed": rewrite.installed(), "backups": backups }))
}

/// Runs `$job` with a `Rewrite` for `$root`, in the repository's write queue.
macro_rules! queued {
    ($server:ident, $root:expr, $ctx:ident, $rewrite:ident, $w:ident, $paths:ident, $job:block) => {{
        let session = $server.session($root)?;
        let $paths = session.paths().clone();
        write(session, $ctx, move |$w| {
            let $rewrite = Rewrite {
                runner: $w.runner(),
                cwd: $w.cwd(),
                git_dir: &$paths.git_dir,
                cancel: $w.cancel_token(),
            };
            $job
        })
        .await
    }};
}

impl Server {
    pub(crate) async fn rewrite_state(
        self: &Arc<Self>,
        p: RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        queued!(self, &p.root, ctx, r, w, paths, { Ok(state(&r)?) })
    }

    pub(crate) async fn rewrite_preview(
        self: &Arc<Self>,
        p: OperationParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let op = operation(&p)?;
        queued!(self, &p.root, ctx, r, w, paths, {
            let preview = r.preview(&op)?;
            Ok(json!({ "commits": preview.commits, "pushed": preview.pushed }))
        })
    }

    pub(crate) async fn rewrite_run(
        self: &Arc<Self>,
        p: OperationParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let op = operation(&p)?;
        queued!(self, &p.root, ctx, r, w, paths, {
            let time = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            backup(w, &paths, "rewrite");
            let id = r.run(&op, time)?;
            Ok(json!({ "backup": id }))
        })
    }

    pub(crate) async fn rewrite_restore(
        self: &Arc<Self>,
        p: BackupParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        queued!(self, &p.root, ctx, r, w, paths, {
            backup(w, &paths, "restore backup");
            r.restore(&p.backup)?;
            Ok(state(&r)?)
        })
    }

    pub(crate) async fn rewrite_forget(
        self: &Arc<Self>,
        p: BackupParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        queued!(self, &p.root, ctx, r, w, paths, {
            r.forget(&p.backup)?;
            Ok(state(&r)?)
        })
    }

    pub(crate) async fn rewrite_extract(
        self: &Arc<Self>,
        p: ExtractParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        if p.name.is_empty() || p.name.starts_with(['.', '-']) || p.name.contains(['/', '\\', ':'])
        {
            return Err(RpcError::params("give the new folder a plain name"));
        }
        queued!(self, &p.root, ctx, r, w, paths, {
            let into = w
                .cwd()
                .parent()
                .ok_or_else(|| RpcError::params("there is no folder beside this one"))?
                .join(&p.name);
            r.extract(&p.folder, &into)?;
            Ok(json!({ "path": into.to_string_lossy() }))
        })
    }
}
