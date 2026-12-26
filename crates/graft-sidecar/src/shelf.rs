// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The `graft.shelf.*` methods (Shelves).

use std::fs;
use std::io::Write;
use std::sync::Arc;

use graft_core::session::{RepoPaths, Session, Writer};
use graft_core::shelf::{Picked, Restored, Shelf, ShelfError, ShelveOptions, Shelves};
use graft_core::stage::Selection;
use serde_json::{json, Value};

use crate::error::{self, RpcError};
use crate::methods::{backup, ids, read, write};
use crate::server::{Context, Server};
use crate::wire::*;

impl From<ShelfError> for RpcError {
    fn from(failure: ShelfError) -> Self {
        let text = failure.to_string();
        let code = match failure {
            ShelfError::Git(e) => return e.into(),
            ShelfError::Diff(e) => return e.into(),
            ShelfError::Stage(e) => return e.into(),
            ShelfError::Name(_) => return RpcError::params(text),
            ShelfError::Gone => return RpcError::new(error::NOT_FOUND, "GIT-R-SHELF-GONE", text),
            ShelfError::DirtyWorktree => {
                return RpcError::new(error::DIRTY_WORKTREE, "GIT-R-WORKTREE-DIRTY", text)
            }
            ShelfError::Nothing => "GIT-R-SHELF-NOTHING",
            ShelfError::NoCommit => "GIT-R-SHELF-NOCOMMIT",
            ShelfError::Large(_) => "GIT-R-SHELF-LARGE",
            ShelfError::Newer => "GIT-R-SHELF-NEWER",
            ShelfError::Patch => "GIT-R-SHELF-PATCH",
            ShelfError::Clash => "GIT-R-SHELF-CLASH",
            ShelfError::Io(_) => "GIT-R-SHELF-WRITEFAIL",
        };
        RpcError::new(error::CONFLICT, code, text)
    }
}

fn shelves<'a>(w: &'a Writer<'_>, paths: &'a RepoPaths) -> Shelves<'a> {
    Shelves {
        runner: w.runner(),
        cwd: w.cwd(),
        git_dir: &paths.git_dir,
        cancel: w.cancel_token(),
    }
}

fn wire(shelf: &Shelf) -> Value {
    json!({
        "id": shelf.id,
        "commit": shelf.commit,
        "base": shelf.base,
        "time": shelf.time,
        "name": shelf.name,
        "description": shelf.description,
        "branch": shelf.branch,
        "changelist": shelf.changelist,
        "files": shelf.files,
        "newer": shelf.newer,
    })
}

fn picked(items: &[SelectionItem]) -> Result<Vec<Picked>, RpcError> {
    items
        .iter()
        .map(|item| {
            let path = item.path.resolve()?;
            let selection = match (&item.hunks, &item.lines) {
                (None, None) => None,
                (hunks, lines) => Some(Selection {
                    hunks: ids(hunks.as_deref().unwrap_or(&[]))?,
                    lines: ids(lines.as_deref().unwrap_or(&[]))?,
                }),
            };
            Ok((path, selection))
        })
        .collect()
}

fn restored(outcome: Restored) -> Value {
    let result = match outcome {
        Restored::Done => "done",
        Restored::Conflicts => "conflicts",
    };
    json!({ "result": result })
}

/// A change to the shelves; `before` names the snapshot taken first when it touches the working tree.
async fn change(
    session: Arc<Session>,
    ctx: &Context,
    before: Option<&'static str>,
    job: impl FnOnce(&Shelves<'_>) -> Result<Value, ShelfError> + Send + 'static,
) -> Result<Value, RpcError> {
    let paths = session.paths().clone();
    write(session, ctx, move |w| {
        if let Some(before) = before {
            backup(w, &paths, before);
        }
        Ok(job(&shelves(w, &paths))?)
    })
    .await
}

/// A file name for a shelf's patch.
fn slug(name: &str) -> String {
    let slug: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .take(60)
        .collect();
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        "shelf".to_owned()
    } else {
        slug.to_lowercase()
    }
}

impl Server {
    pub(crate) async fn shelf_list(
        self: &Arc<Self>,
        p: RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        read(session, ctx, move |r| {
            let shelves = shelves(r, &paths);
            let list: Vec<Value> = shelves.list()?.iter().map(wire).collect();
            let deleted: Vec<Value> = shelves.deleted()?.iter().map(wire).collect();
            Ok(json!({ "shelves": list, "deleted": deleted }))
        })
        .await
    }

    pub(crate) async fn shelf_files(
        self: &Arc<Self>,
        p: ShelfParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        read(session, ctx, move |r| {
            let files: Vec<Value> = shelves(r, &paths)
                .files(&p.id)?
                .iter()
                .map(|file| {
                    let mut value = json!({ "status": file.status.to_string() });
                    put_path(&mut value, "path", &file.path);
                    value
                })
                .collect();
            Ok(json!({ "files": files }))
        })
        .await
    }

    pub(crate) async fn shelf_shelve(
        self: &Arc<Self>,
        p: ShelveParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let items = picked(&p.selection)?;
        let options = ShelveOptions {
            name: p.name,
            description: p.description,
            changelist: p.changelist,
            keep: p.keep,
            allow_large: p.allow_large,
        };
        change(
            self.session(&p.root)?,
            ctx,
            Some("before shelve"),
            move |s| Ok(json!({ "id": s.shelve(&items, p.context, &options)? })),
        )
        .await
    }

    pub(crate) async fn shelf_restore(
        self: &Arc<Self>,
        p: ShelfRestoreParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let items = picked(&p.selection)?;
        change(
            self.session(&p.root)?,
            ctx,
            Some("before unshelve"),
            move |s| Ok(restored(s.restore(&p.id, &items, p.context, p.remove)?)),
        )
        .await
    }

    pub(crate) async fn shelf_to_branch(
        self: &Arc<Self>,
        p: ShelfNameParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        change(
            self.session(&p.root)?,
            ctx,
            Some("before unshelve"),
            move |s| Ok(restored(s.restore_to_branch(&p.id, &p.name)?)),
        )
        .await
    }

    pub(crate) async fn shelf_rename(
        self: &Arc<Self>,
        p: ShelfRenameParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        change(self.session(&p.root)?, ctx, None, move |s| {
            s.rename(&p.id, &p.name, &p.description)?;
            Ok(json!({}))
        })
        .await
    }

    pub(crate) async fn shelf_merge(
        self: &Arc<Self>,
        p: ShelfMergeParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        change(self.session(&p.root)?, ctx, None, move |s| {
            Ok(json!({ "id": s.merge(&p.id, &p.other, &p.name)? }))
        })
        .await
    }

    pub(crate) async fn shelf_delete(
        self: &Arc<Self>,
        p: ShelfParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        change(self.session(&p.root)?, ctx, None, move |s| {
            s.delete(&p.id)?;
            Ok(json!({}))
        })
        .await
    }

    pub(crate) async fn shelf_undelete(
        self: &Arc<Self>,
        p: ShelfParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        change(self.session(&p.root)?, ctx, None, move |s| {
            s.undelete(&p.id)?;
            Ok(json!({}))
        })
        .await
    }

    /// Writes the patch to the top of the working tree, never over a file that is there.
    pub(crate) async fn shelf_export(
        self: &Arc<Self>,
        p: ShelfParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        write(session, ctx, move |w| {
            let shelves = shelves(w, &paths);
            let patch = shelves.export(&p.id)?;
            let name = shelves
                .list()?
                .into_iter()
                .find(|s| s.id == p.id)
                .map_or_else(|| "shelf".to_owned(), |s| slug(&s.name));
            for at in 1..100 {
                let file = if at == 1 {
                    format!("{name}.patch")
                } else {
                    format!("{name}-{at}.patch")
                };
                let made = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(w.cwd().join(&file));
                match made {
                    Ok(mut out) => {
                        out.write_all(&patch).map_err(ShelfError::Io)?;
                        return Ok(json!({ "file": file }));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => return Err(ShelfError::Io(e).into()),
                }
            }
            Err(RpcError::params("too many patches of that name"))
        })
        .await
    }

    pub(crate) async fn shelf_import(
        self: &Arc<Self>,
        p: ShelfImportParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        change(self.session(&p.root)?, ctx, None, move |s| {
            Ok(json!({ "id": s.import(&p.name, p.patch.as_bytes())? }))
        })
        .await
    }
}
