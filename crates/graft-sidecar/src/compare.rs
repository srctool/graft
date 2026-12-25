// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! `graft.compare` and `graft.compare.patch` (Compare Branches). Both are reads.

use std::sync::Arc;

use graft_core::compare::{self as core, CompareError};
use serde_json::{json, Value};

use crate::error::{self, RpcError};
use crate::methods::read;
use crate::server::{Context, Server};
use crate::wire::*;

impl From<CompareError> for RpcError {
    fn from(error: CompareError) -> Self {
        let text = error.to_string();
        match error {
            CompareError::Git(e) => e.into(),
            CompareError::Parse(e) => e.into(),
            CompareError::NoCommit(_) => {
                RpcError::new(error::NOT_FOUND, "GIT-R-REF-NOTFOUND", text)
            }
        }
    }
}

fn commits_json(commits: &[core::Commit]) -> Vec<Value> {
    commits
        .iter()
        .map(|c| json!({ "hash": c.id, "time": c.time, "author": c.author, "subject": c.subject }))
        .collect()
}

impl Server {
    pub(crate) async fn compare(
        self: &Arc<Self>,
        p: CompareParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        read(session, ctx, move |r| {
            let found = core::compare(
                r.runner(),
                r.cwd(),
                &p.base,
                &p.target,
                p.direct,
                r.cancel_token(),
            )?;
            let conflicts = found.conflicts.as_ref().map(|files| {
                files
                    .iter()
                    .map(|path| {
                        let mut file = json!({});
                        put_path(&mut file, "path", path);
                        file
                    })
                    .collect::<Vec<_>>()
            });
            Ok(json!({
                "base": found.base,
                "target": found.target,
                "mergeBase": found.merge_base,
                "ahead": found.ahead,
                "behind": found.behind,
                "aheadCommits": commits_json(&found.ahead_commits),
                "behindCommits": commits_json(&found.behind_commits),
                "files": found.files.iter().map(changed_file_json).collect::<Vec<_>>(),
                "conflicts": conflicts,
            }))
        })
        .await
    }

    pub(crate) async fn compare_patch(
        self: &Arc<Self>,
        p: ComparePatchParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let path = p.file.resolve()?;
        let old = p.old_file.as_ref().map(PathRef::resolve).transpose()?;
        read(session, ctx, move |r| {
            let patch = core::file_patch(
                r.runner(),
                r.cwd(),
                &p.base,
                &p.target,
                p.direct,
                &path,
                old.as_ref(),
                r.cancel_token(),
            )?;
            Ok(json!({ "patch": patch }))
        })
        .await
    }
}
