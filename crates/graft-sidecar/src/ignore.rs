// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! `graft.ignore.*` and `graft.clean.*` (Ignore and Clean).

use std::sync::Arc;

use graft_core::ignore::{Ignore, IgnoreError, Ignored, Target};
use graft_core::session::{RepoPaths, Writer};
use serde_json::{json, Value};

use crate::error::{self, RpcError};
use crate::methods::{history, read, write};
use crate::server::{Context, Server};
use crate::wire::*;

/// The most matches of a pattern handed back; `total` says how many there are.
const MATCH_LIMIT: usize = 200;

impl From<IgnoreError> for RpcError {
    fn from(error: IgnoreError) -> Self {
        let text = error.to_string();
        match error {
            IgnoreError::Git(e) => e.into(),
            IgnoreError::Pattern => RpcError::params(text),
            IgnoreError::Changed => {
                RpcError::new(error::GIT_FAILED, "GRAFT-S-IGNORE-CHANGED", text)
            }
            IgnoreError::NotText => {
                RpcError::new(error::FILE_NOT_TEXT, "GRAFT-S-FILE-NOTTEXT", text)
            }
            IgnoreError::Link(_) | IgnoreError::NoGlobalFile | IgnoreError::Io(_) => {
                RpcError::new(error::GIT_FAILED, "GRAFT-S-IGNORE-WRITEFAIL", text)
            }
        }
    }
}

fn ignore<'a>(w: &'a Writer<'_>, paths: &'a RepoPaths) -> Ignore<'a> {
    Ignore {
        runner: w.runner(),
        paths,
        cancel: w.cancel_token(),
    }
}

fn target(name: &str) -> Result<Target, RpcError> {
    match name {
        "repository" => Ok(Target::Repository),
        "exclude" => Ok(Target::Exclude),
        "global" => Ok(Target::Global),
        _ => Err(RpcError::params("target is repository, exclude or global")),
    }
}

fn ignored(name: &str) -> Result<Ignored, RpcError> {
    match name {
        "no" => Ok(Ignored::No),
        "also" => Ok(Ignored::Also),
        "only" => Ok(Ignored::Only),
        _ => Err(RpcError::params("ignored is no, also or only")),
    }
}

fn path_json(path: &graft_core::text::GitPath) -> Value {
    let mut value = json!({});
    put_path(&mut value, "path", path);
    value
}

impl Server {
    pub(crate) async fn ignore_preview(
        self: &Arc<Self>,
        p: IgnorePreviewParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        read(session, ctx, move |r| {
            let found = ignore(r, &paths).matching(&p.pattern)?;
            let shown: Vec<Value> = found.iter().take(MATCH_LIMIT).map(path_json).collect();
            Ok(json!({ "files": shown, "total": found.len() }))
        })
        .await
    }

    pub(crate) async fn ignore_add(
        self: &Arc<Self>,
        p: IgnoreAddParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let target = target(&p.target)?;
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        write(session, ctx, move |w| {
            let file = ignore(w, &paths).add(&p.pattern, target)?;
            Ok(json!({ "file": file.to_string_lossy() }))
        })
        .await
    }

    pub(crate) async fn ignore_template(
        self: &Arc<Self>,
        p: IgnoreTemplateParams,
    ) -> Result<Value, RpcError> {
        let content = graft_core::ignore::template(&p.name)
            .ok_or_else(|| RpcError::params("there is no template of that name"))?;
        Ok(json!({ "content": content }))
    }

    pub(crate) async fn ignore_read(
        self: &Arc<Self>,
        p: IgnoreReadParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let target = target(&p.target)?;
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        read(session, ctx, move |r| {
            let (file, content) = ignore(r, &paths).read(target)?;
            Ok(json!({ "file": file.to_string_lossy(), "content": content }))
        })
        .await
    }

    pub(crate) async fn ignore_save(
        self: &Arc<Self>,
        p: IgnoreSaveParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let target = target(&p.target)?;
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        write(session, ctx, move |w| {
            ignore(w, &paths).save(target, &p.content, &p.before)?;
            Ok(json!({}))
        })
        .await
    }

    pub(crate) async fn ignore_untrack(
        self: &Arc<Self>,
        p: IgnorePathParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        let path = p.file.resolve()?;
        write(session, ctx, move |w| {
            ignore(w, &paths).untrack(&path)?;
            Ok(json!({}))
        })
        .await
    }

    pub(crate) async fn ignore_why(
        self: &Arc<Self>,
        p: IgnorePathParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        let path = p.file.resolve()?;
        read(session, ctx, move |r| {
            let reason = ignore(r, &paths)
                .why(&path)?
                .map(|r| json!({ "source": r.source, "line": r.line, "pattern": r.pattern }));
            Ok(json!({ "reason": reason }))
        })
        .await
    }

    pub(crate) async fn clean_list(
        self: &Arc<Self>,
        p: CleanListParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let kind = ignored(&p.ignored)?;
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        read(session, ctx, move |r| {
            let entries: Vec<Value> = ignore(r, &paths)
                .removable(kind)?
                .iter()
                .map(|e| {
                    let mut value = path_json(&e.path);
                    value["size"] = json!(e.size);
                    value["folder"] = json!(e.folder);
                    value["repository"] = json!(e.repository);
                    value["ignored"] = json!(e.ignored);
                    value
                })
                .collect();
            Ok(json!({ "entries": entries }))
        })
        .await
    }

    pub(crate) async fn clean_run(
        self: &Arc<Self>,
        p: CleanRunParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let kind = ignored(&p.ignored)?;
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        let files = p
            .files
            .iter()
            .map(PathRef::resolve)
            .collect::<Result<Vec<_>, _>>()?;
        write(session, ctx, move |w| {
            // Removing is for good: without the snapshot nothing is removed.
            history(w, &paths).take("before clean", None)?;
            ignore(w, &paths).clean(kind, &files)?;
            Ok(json!({}))
        })
        .await
    }
}
