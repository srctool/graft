// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The `graft.stash.*` methods (Stash).

use std::sync::Arc;

use graft_core::session::{RepoPaths, Session, Writer};
use graft_core::stage::Selection;
use graft_core::stash::{Applied, PushOptions, Stash, StashError, Stashes};
use serde_json::{json, Value};

use crate::error::{self, RpcError};
use crate::methods::{backup, ids, read, write};
use crate::server::{Context, Server};
use crate::wire::*;

impl From<StashError> for RpcError {
    fn from(failure: StashError) -> Self {
        let text = failure.to_string();
        match failure {
            StashError::Git(e) => e.into(),
            StashError::Diff(e) => e.into(),
            StashError::Stage(e) => e.into(),
            StashError::Gone => RpcError::new(error::NOT_FOUND, "GIT-R-STASH-GONE", text),
            StashError::Nothing => RpcError::new(error::CONFLICT, "GIT-R-STASH-NOTHING", text),
            StashError::DirtyWorktree => RpcError::new(
                error::DIRTY_WORKTREE,
                "GIT-R-WORKTREE-DIRTY",
                "Your local changes would be overwritten. Commit, stash or shelve them first.",
            ),
            StashError::Name(_) => RpcError::params(text),
            StashError::NoCommit => RpcError::new(error::CONFLICT, "GIT-R-STASH-NOCOMMIT", text),
            StashError::Io(_) => RpcError::new(error::GIT_FAILED, "GIT-R-STASH-WRITEFAIL", text),
        }
    }
}

fn stashes<'a>(w: &'a Writer<'_>, paths: &'a RepoPaths) -> Stashes<'a> {
    Stashes {
        runner: w.runner(),
        cwd: w.cwd(),
        git_dir: &paths.git_dir,
        cancel: w.cancel_token(),
    }
}

fn wire(stash: &Stash) -> Value {
    json!({
        "id": stash.id,
        "base": stash.base,
        "time": stash.time,
        "message": stash.message,
        "branch": stash.branch,
    })
}

/// A change to the stashes; `before` names the snapshot taken first when it touches the working tree.
async fn change(
    session: Arc<Session>,
    ctx: &Context,
    before: Option<&'static str>,
    job: impl FnOnce(&Stashes<'_>) -> Result<Value, StashError> + Send + 'static,
) -> Result<Value, RpcError> {
    let paths = session.paths().clone();
    write(session, ctx, move |w| {
        if let Some(before) = before {
            backup(w, &paths, before);
        }
        Ok(job(&stashes(w, &paths))?)
    })
    .await
}

impl Server {
    pub(crate) async fn stash_list(
        self: &Arc<Self>,
        p: RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        read(session, ctx, move |r| {
            let stashes = stashes(r, &paths);
            let list: Vec<Value> = stashes.list()?.iter().map(wire).collect();
            let dropped: Vec<Value> = stashes.dropped()?.iter().map(wire).collect();
            Ok(json!({ "stashes": list, "dropped": dropped }))
        })
        .await
    }

    pub(crate) async fn stash_files(
        self: &Arc<Self>,
        p: StashParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        read(session, ctx, move |r| {
            let files: Vec<Value> = stashes(r, &paths)
                .files(&p.id)?
                .iter()
                .map(|file| {
                    let mut value =
                        json!({ "status": file.status.to_string(), "commit": file.commit });
                    put_path(&mut value, "path", &file.path);
                    value
                })
                .collect();
            Ok(json!({ "files": files }))
        })
        .await
    }

    pub(crate) async fn stash_push(
        self: &Arc<Self>,
        p: StashPushParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let options = PushOptions {
            message: p.message,
            include_untracked: p.include_untracked,
            keep_index: p.keep_index,
            paths: p
                .files
                .iter()
                .map(PathRef::resolve)
                .collect::<Result<_, _>>()?,
        };
        change(
            self.session(&p.root)?,
            ctx,
            Some("before stash"),
            move |s| {
                s.push(&options)?;
                Ok(json!({}))
            },
        )
        .await
    }

    pub(crate) async fn stash_push_selection(
        self: &Arc<Self>,
        p: StashSelectionParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let mut items = Vec::new();
        for item in &p.selection {
            let path = item.path.resolve()?;
            let selection = match (&item.hunks, &item.lines) {
                (None, None) => None,
                (hunks, lines) => Some(Selection {
                    hunks: ids(hunks.as_deref().unwrap_or(&[]))?,
                    lines: ids(lines.as_deref().unwrap_or(&[]))?,
                }),
            };
            items.push((path, selection));
        }
        change(
            self.session(&p.root)?,
            ctx,
            Some("before stash"),
            move |s| {
                s.push_selection(&items, p.context, p.message.as_deref())?;
                Ok(json!({}))
            },
        )
        .await
    }

    pub(crate) async fn stash_apply(
        self: &Arc<Self>,
        p: StashApplyParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        change(
            self.session(&p.root)?,
            ctx,
            Some("before unstash"),
            move |s| {
                let result = match s.apply(&p.id, p.pop, p.index)? {
                    Applied::Done => "done",
                    Applied::Conflicts => "conflicts",
                };
                Ok(json!({ "result": result }))
            },
        )
        .await
    }

    pub(crate) async fn stash_drop(
        self: &Arc<Self>,
        p: StashParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        change(self.session(&p.root)?, ctx, None, move |s| {
            s.drop(&p.id)?;
            Ok(json!({}))
        })
        .await
    }

    pub(crate) async fn stash_clear(
        self: &Arc<Self>,
        p: RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        change(self.session(&p.root)?, ctx, None, move |s| {
            s.clear()?;
            Ok(json!({}))
        })
        .await
    }

    pub(crate) async fn stash_restore(
        self: &Arc<Self>,
        p: StashParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        change(self.session(&p.root)?, ctx, None, move |s| {
            s.restore(&p.id)?;
            Ok(json!({}))
        })
        .await
    }

    pub(crate) async fn stash_branch(
        self: &Arc<Self>,
        p: StashBranchParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        change(
            self.session(&p.root)?,
            ctx,
            Some("before unstash"),
            move |s| {
                s.branch(&p.id, &p.name)?;
                Ok(json!({}))
            },
        )
        .await
    }

    pub(crate) async fn stash_rename(
        self: &Arc<Self>,
        p: StashRenameParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        change(self.session(&p.root)?, ctx, None, move |s| {
            s.rename(&p.id, &p.message)?;
            Ok(json!({}))
        })
        .await
    }
}
