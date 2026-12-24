// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! `graft.changelists.*` (Changelists, ADR-15). Every answer but `commit`'s is the whole state, so a view never
//! has to work out what an edit changed.

use std::collections::HashSet;
use std::ffi::OsString;
use std::sync::Arc;

use graft_core::changelists::{self as core, ChangelistError, Changelists, ListIndex};
use graft_core::commit::{commit, CommitRequest};
use graft_core::git::GitCommand;
use graft_core::guard::{check_staged, GuardConfig, Severity};
use graft_core::session::{RepoPaths, Writer};
use graft_core::status::{read_status, ChangeEntry, StatusOptions};
use serde_json::{json, Value};

use crate::error::{guard_blocked, RpcError};
use crate::methods::write;
use crate::server::{Context, Server};
use crate::wire::*;

fn changes(w: &Writer<'_>) -> Result<Vec<ChangeEntry>, RpcError> {
    let tree = read_status(
        w.runner(),
        w.cwd(),
        StatusOptions::default(),
        false,
        w.cancel_token(),
    )?;
    Ok(tree
        .copies
        .into_iter()
        .next()
        .map(|c| c.status.entries)
        .unwrap_or_default())
}

/// The lists brought up to date with the working tree, and saved when that moved something.
fn current(w: &Writer<'_>, paths: &RepoPaths) -> Result<(Changelists, Vec<ChangeEntry>), RpcError> {
    let mut lists = core::load(paths)?;
    let now = changes(w)?;
    if lists.reconcile(&now) {
        core::save(paths, &lists)?;
    }
    Ok((lists, now))
}

impl Server {
    /// Runs `job` as a write and answers with the state afterwards.
    async fn lists(
        self: &Arc<Self>,
        root: &str,
        ctx: &Context,
        job: impl FnOnce(&Writer<'_>, &RepoPaths) -> Result<(), RpcError> + Send + 'static,
    ) -> Result<Value, RpcError> {
        let session = self.session(root)?;
        let paths = session.paths().clone();
        write(session, ctx, move |w| {
            job(w, &paths)?;
            let enabled = core::mode(&paths)?;
            // While the mode is off nothing is written for a repository that never used it.
            let lists = if enabled {
                current(w, &paths)?.0
            } else {
                core::load(&paths)?
            };
            Ok(changelists_json(enabled, &lists))
        })
        .await
    }

    /// Reads the lists, applies `change`, and saves them.
    async fn edit_lists(
        self: &Arc<Self>,
        root: &str,
        ctx: &Context,
        change: impl FnOnce(&mut Changelists) -> Result<(), ChangelistError> + Send + 'static,
    ) -> Result<Value, RpcError> {
        self.lists(root, ctx, move |w, paths| {
            let (mut lists, _) = current(w, paths)?;
            change(&mut lists)?;
            Ok(core::save(paths, &lists)?)
        })
        .await
    }

    pub(crate) async fn lists_get(
        self: &Arc<Self>,
        p: RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.lists(&p.root, ctx, |_, _| Ok(())).await
    }

    pub(crate) async fn lists_set_mode(
        self: &Arc<Self>,
        p: SetModeParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.lists(&p.root, ctx, move |w, paths| {
            if core::mode(paths)? == p.enabled {
                return Ok(());
            }
            if p.enabled {
                let mut lists = core::load(paths)?;
                core::adopt_staged(&mut lists, &changes(w)?)?;
                core::save(paths, &lists)?;
            } else if p.stage_active {
                let (lists, _) = current(w, paths)?;
                let files = lists.get(lists.active)?.files();
                if !files.is_empty() {
                    let mut args: Vec<OsString> = ["add", "-A", "--"].map(OsString::from).to_vec();
                    args.extend(files.iter().map(|path| {
                        let mut spec = OsString::from(":(literal)");
                        spec.push(path.to_os_string());
                        spec
                    }));
                    w.run(&GitCommand::write(args))?;
                }
            }
            Ok(core::set_mode(paths, p.enabled)?)
        })
        .await
    }

    pub(crate) async fn lists_create(
        self: &Arc<Self>,
        p: CreateListParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.edit_lists(&p.root, ctx, move |lists| {
            lists.create(&p.name, &p.description).map(|_| ())
        })
        .await
    }

    pub(crate) async fn lists_edit(
        self: &Arc<Self>,
        p: EditListParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.edit_lists(&p.root, ctx, move |lists| {
            lists.edit(
                p.id,
                p.name.as_deref(),
                p.description.as_deref(),
                p.draft.as_deref(),
            )
        })
        .await
    }

    pub(crate) async fn lists_delete(
        self: &Arc<Self>,
        p: ListIdParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.edit_lists(&p.root, ctx, move |lists| lists.delete(p.id))
            .await
    }

    pub(crate) async fn lists_activate(
        self: &Arc<Self>,
        p: ListIdParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.edit_lists(&p.root, ctx, move |lists| lists.set_active(p.id))
            .await
    }

    pub(crate) async fn lists_move(
        self: &Arc<Self>,
        p: MoveFilesParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let files = p
            .files
            .iter()
            .map(PathRef::resolve)
            .collect::<Result<Vec<_>, _>>()?;
        self.edit_lists(&p.root, ctx, move |lists| lists.move_files(&files, p.to))
            .await
    }

    pub(crate) async fn lists_commit(
        self: &Arc<Self>,
        p: CommitListParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        let allowed: HashSet<String> = p.allow.into_iter().collect();
        let request = CommitRequest {
            message: (!p.message.is_empty()).then_some(p.message),
            amend: p.amend,
            sign_off: p.signoff,
            no_verify: p.no_verify,
        };
        let files = p
            .files
            .map(|f| {
                f.iter()
                    .map(PathRef::resolve)
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?;
        write(session, ctx, move |w| {
            let (mut lists, now) = current(w, &paths)?;
            let list = lists.get(p.id)?;
            let list = match &files {
                Some(files) => list.only(files),
                None => list.clone(),
            };
            let index = ListIndex::build(w.runner(), &paths, &list, &now, w.cancel_token())?;
            // The guard looks at exactly what would be committed.
            let report = check_staged(
                index.runner(),
                w.cwd(),
                &GuardConfig::default(),
                &allowed,
                w.cancel_token(),
            )?;
            if report.blocks() {
                let blocking: Vec<_> = report
                    .findings
                    .iter()
                    .filter(|f| f.severity == Severity::Block)
                    .cloned()
                    .collect();
                return Err(guard_blocked(&blocking));
            }
            let id = commit(index.runner(), w.cwd(), &request, w.cancel_token())?;
            index.settle(w.runner(), w.cwd(), w.cancel_token())?;
            // The message was used; the list keeps its name for the next round.
            lists.edit(p.id, None, None, Some(""))?;
            core::save(&paths, &lists)?;
            Ok(json!({ "commit": id }))
        })
        .await
    }
}
