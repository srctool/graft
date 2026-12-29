// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! `graft.blame` and `graft.fileHistory` (Working Copy and Commit: "File history and blame").

use std::sync::Arc;

use graft_core::blame::{self as core, BlameError};
use serde_json::{json, Value};

use crate::error::{self, RpcError};
use crate::methods::read;
use crate::server::{Context, Server};
use crate::wire::*;

/// How much history is handed back when the request names no limit, and the most it may name.
const HISTORY_DEFAULT: usize = 500;
const HISTORY_MOST: usize = 5000;

impl From<BlameError> for RpcError {
    fn from(error: BlameError) -> Self {
        let text = error.to_string();
        match error {
            BlameError::Git(e) => e.into(),
            BlameError::File(e) => e.into(),
            BlameError::Binary => RpcError::new(error::FILE_NOT_TEXT, "GRAFT-S-FILE-BINARY", text),
            BlameError::NoCommit(_) => RpcError::new(error::NOT_FOUND, "GIT-R-REF-NOTFOUND", text),
            BlameError::Output(_) => RpcError::new(error::GIT_FAILED, "GIT-X-PARSE-FAIL", text),
        }
    }
}

impl Server {
    pub(crate) async fn blame(
        self: &Arc<Self>,
        p: BlameParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let path = p.path.resolve()?;
        read(session, ctx, move |r| {
            let found = core::blame(
                r.runner(),
                r.cwd(),
                &path,
                p.rev.as_deref(),
                r.cancel_token(),
            )?;
            let commits: Vec<Value> = found
                .commits
                .iter()
                .map(|c| {
                    json!({
                        "hash": c.id,
                        "author": c.author,
                        "email": c.email,
                        "time": c.time,
                        "subject": c.subject,
                    })
                })
                .collect();
            let lines: Vec<Value> = found
                .lines
                .iter()
                .map(|l| {
                    let mut line = json!({
                        "commit": l.commit,
                        "originalLine": l.original_line,
                        "finalLine": l.final_line,
                        "previous": Value::Null,
                        "text": l.text,
                    });
                    put_path(&mut line, "path", &l.path);
                    if let Some(previous) = &l.previous {
                        let mut before = json!({ "hash": previous.id });
                        put_path(&mut before, "path", &previous.path);
                        line["previous"] = before;
                    }
                    line
                })
                .collect();
            Ok(json!({ "commits": commits, "lines": lines }))
        })
        .await
    }

    pub(crate) async fn file_history(
        self: &Arc<Self>,
        p: FileHistoryParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let path = p.path.resolve()?;
        let limit = p.limit.unwrap_or(HISTORY_DEFAULT).min(HISTORY_MOST);
        read(session, ctx, move |r| {
            let found = core::file_history(
                r.runner(),
                r.cwd(),
                &path,
                p.rev.as_deref(),
                limit,
                r.cancel_token(),
            )?;
            let commits: Vec<Value> = found
                .iter()
                .map(|c| {
                    let mut commit = json!({
                        "hash": c.id,
                        "author": c.author,
                        "email": c.email,
                        "time": c.time,
                        "subject": c.subject,
                        "status": c.status.to_string(),
                        "previousPath": Value::Null,
                    });
                    put_path(&mut commit, "path", &c.path);
                    if let Some(previous) = &c.previous_path {
                        put_path(&mut commit, "previousPath", previous);
                    }
                    commit
                })
                .collect();
            Ok(json!({ "commits": commits }))
        })
        .await
    }
}
