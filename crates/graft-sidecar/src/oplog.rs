// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! `graft.oplog.list`, `graft.undo` and `graft.redo`.

use std::sync::Arc;

use graft_core::oplog::{self, Entry, OpLog, OpLogError};
use serde_json::{json, Value};

use crate::error::{self, RpcError};
use crate::methods::{backup, read, write};
use crate::server::{Context, Server};
use crate::wire::*;

impl From<OpLogError> for RpcError {
    fn from(error: OpLogError) -> Self {
        let text = error.to_string();
        let code = match error {
            OpLogError::Git(e) => return e.into(),
            OpLogError::NothingToUndo | OpLogError::NothingToRedo => "GRAFT-S-UNDO-NOTHING",
            OpLogError::Moved(_) | OpLogError::ElsewhereCheckedOut(_) => "GRAFT-S-UNDO-MOVED",
            OpLogError::Io(_) | OpLogError::Newer => "GRAFT-S-UNDO-LOG",
        };
        RpcError::new(error::GIT_FAILED, code, text)
    }
}

/// The entry without where it ran, which is a path of this machine.
fn entry_json(entry: &Entry) -> Value {
    let mut value = serde_json::to_value(entry).unwrap_or_default();
    if let Some(fields) = value.as_object_mut() {
        fields.remove("worktree");
        fields.remove("version");
    }
    value
}

impl Server {
    pub(crate) async fn oplog_list(
        self: &Arc<Self>,
        p: OpLogListParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        read(session, ctx, move |_| {
            let log = OpLog { paths: &paths };
            let entries: Vec<Value> = log
                .entries()?
                .iter()
                .rev()
                .take(p.limit)
                .map(entry_json)
                .collect();
            let (undo, redo) = log.stacks()?;
            Ok(json!({
                "entries": entries,
                "undo": undo.as_ref().map(entry_json),
                "redo": redo.as_ref().map(entry_json),
            }))
        })
        .await
    }

    /// Undo (`redo` false) or Redo the newest action of this worktree that has one to give.
    pub(crate) async fn undo(
        self: &Arc<Self>,
        p: RootParams,
        redo: bool,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        write(session, ctx, move |w| {
            let (undo_entry, redo_entry) = OpLog { paths: &paths }.stacks()?;
            let entry = if redo {
                redo_entry.ok_or(OpLogError::NothingToRedo)?
            } else {
                undo_entry.ok_or(OpLogError::NothingToUndo)?
            };
            backup(w, &paths, if redo { "before redo" } else { "before undo" });
            oplog::apply(&entry, redo, w.runner(), w.cwd(), w.cancel_token())?;
            w.undid(entry.id);
            Ok(json!({ "action": entry.action }))
        })
        .await
    }
}
