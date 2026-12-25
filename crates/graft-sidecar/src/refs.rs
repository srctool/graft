// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! `graft.branch.*` and `graft.tag.*` (Branches and Tags).

use std::sync::Arc;

use graft_core::branch::{create_branch, list_tags, CreateBranch};
use graft_core::git::GitCommand;
use graft_core::refs::{self, CreateTag, Deleted};
use graft_core::session::Writer;
use graft_core::sync::{push, PushRequest, PushTarget};
use serde_json::{json, Value};

use crate::error::RpcError;
use crate::methods::{read, write};
use crate::server::{Context, Server};
use crate::wire::*;

/// The configured remotes.
fn remotes(w: &Writer<'_>) -> Result<Vec<String>, RpcError> {
    let out = w.run(&GitCommand::read(["remote"]))?;
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_owned)
        .collect())
}

/// Only a configured remote is pushed to: a request cannot name a URL or a path.
fn known(w: &Writer<'_>, remote: &str) -> Result<(), RpcError> {
    if remotes(w)?.iter().any(|r| r == remote) {
        return Ok(());
    }
    Err(RpcError::params("there is no remote of that name"))
}

fn config(w: &Writer<'_>, key: &str) -> Option<String> {
    let out = w.run(&GitCommand::read(["config", "--get", key])).ok()?;
    let value = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    (!value.is_empty()).then_some(value)
}

fn send(w: &Writer<'_>, request: &PushRequest) -> Result<(), RpcError> {
    push(w.runner(), w.cwd(), request, w.cancel_token(), None)?;
    Ok(())
}

fn delete_on_remote(
    w: &Writer<'_>,
    remote: &str,
    branch: &str,
    expected: String,
) -> Result<(), RpcError> {
    let mut request = PushRequest::branch(remote);
    request.target = PushTarget::DeleteBranch(branch.to_owned());
    request.expected = Some(expected);
    send(w, &request)
}

/// Renames a local branch and, when asked, the branch of the same name it follows on a remote.
fn rename(w: &Writer<'_>, name: &str, to: &str, on_remote: bool) -> Result<(), RpcError> {
    let mut followed = None;
    if on_remote {
        let remote = config(w, &format!("branch.{name}.remote")).filter(|r| r != ".");
        let merge = config(w, &format!("branch.{name}.merge"));
        // A topic branch that follows `origin/main` must not take `main` with it.
        let remote = match remote {
            Some(remote) if merge == Some(format!("refs/heads/{name}")) => remote,
            _ => {
                return Err(RpcError::params(
                    "the branch follows no remote branch of its own name",
                ))
            }
        };
        known(w, &remote)?;
        let tracking = format!("refs/remotes/{remote}/{name}");
        let out = w.run(&GitCommand::read(["rev-parse", "--verify", &tracking]))?;
        followed = Some((
            remote,
            String::from_utf8_lossy(&out.stdout).trim().to_owned(),
        ));
    }
    refs::rename_branch(w.runner(), w.cwd(), name, to, w.cancel_token())?;
    if let Some((remote, at)) = followed {
        let mut request = PushRequest::branch(remote.clone());
        request.target = PushTarget::Branch(Some(to.to_owned()));
        request.set_upstream = true;
        send(w, &request)?;
        delete_on_remote(w, &remote, name, at)?;
    }
    Ok(())
}

impl Server {
    pub(crate) async fn tags(
        self: &Arc<Self>,
        p: RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        read(session, ctx, |r| {
            let tags: Vec<Value> = list_tags(r.runner(), r.cwd(), r.cancel_token())?
                .iter()
                .map(|t| json!({ "name": t.name, "commit": t.commit }))
                .collect();
            Ok(json!({ "tags": tags, "remotes": remotes(r)? }))
        })
        .await
    }

    pub(crate) async fn branch_create(
        self: &Arc<Self>,
        p: BranchCreateParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        write(session, ctx, move |w| {
            let mut request = CreateBranch::new(p.name);
            request.start = p.start;
            create_branch(w.runner(), w.cwd(), &request, w.cancel_token())?;
            Ok(json!({}))
        })
        .await
    }

    pub(crate) async fn branch_rename(
        self: &Arc<Self>,
        p: BranchRenameParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        write(session, ctx, move |w| {
            rename(w, &p.name, &p.to, p.on_remote)?;
            Ok(json!({}))
        })
        .await
    }

    pub(crate) async fn branch_delete(
        self: &Arc<Self>,
        p: BranchDeleteParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        write(session, ctx, move |w| {
            // A branch that would lose commits is a result, not a failure: the view shows them and asks.
            Ok(
                match refs::delete_branch(w.runner(), w.cwd(), &p.name, p.force, w.cancel_token())?
                {
                    Deleted::Done => json!({ "deleted": true, "unmerged": [] }),
                    Deleted::Unmerged(commits) => {
                        let commits: Vec<Value> = commits
                            .iter()
                            .map(|c| json!({ "id": c.id, "subject": c.subject }))
                            .collect();
                        json!({ "deleted": false, "unmerged": commits })
                    }
                },
            )
        })
        .await
    }

    pub(crate) async fn branch_upstream(
        self: &Arc<Self>,
        p: BranchUpstreamParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        write(session, ctx, move |w| {
            refs::set_upstream(
                w.runner(),
                w.cwd(),
                &p.name,
                p.upstream.as_deref(),
                w.cancel_token(),
            )?;
            Ok(json!({}))
        })
        .await
    }

    pub(crate) async fn branch_delete_remote(
        self: &Arc<Self>,
        p: RemoteBranchParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        write(session, ctx, move |w| {
            known(w, &p.remote)?;
            delete_on_remote(w, &p.remote, &p.name, p.expected)?;
            Ok(json!({}))
        })
        .await
    }

    pub(crate) async fn tag_create(
        self: &Arc<Self>,
        p: TagCreateParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        write(session, ctx, move |w| {
            let tag = CreateTag {
                name: p.name,
                target: p.target,
                message: p.message,
                sign: p.sign,
            };
            refs::create_tag(w.runner(), w.cwd(), &tag, w.cancel_token())?;
            Ok(json!({}))
        })
        .await
    }

    pub(crate) async fn tag_delete(
        self: &Arc<Self>,
        p: TagParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        write(session, ctx, move |w| {
            refs::delete_tag(w.runner(), w.cwd(), &p.name, w.cancel_token())?;
            Ok(json!({}))
        })
        .await
    }

    pub(crate) async fn tag_checkout(
        self: &Arc<Self>,
        p: TagParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let observed = Arc::clone(&session);
        let paths = session.paths().clone();
        write(session, ctx, move |w| {
            crate::methods::backup(w, &paths, "before checkout");
            Ok(refs::checkout_tag(
                w.runner(),
                w.cwd(),
                &p.name,
                w.cancel_token(),
            )?)
        })
        .await?;
        Ok(json!({ "snapshot": snapshot_json(&observed.snapshot()) }))
    }

    /// Pushes one tag, or all of them without a name.
    pub(crate) async fn tag_push(
        self: &Arc<Self>,
        p: TagPushParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        write(session, ctx, move |w| {
            known(w, &p.remote)?;
            let mut request = PushRequest::branch(p.remote);
            request.target = p.name.map_or(PushTarget::AllTags, PushTarget::Tag);
            send(w, &request)?;
            Ok(json!({}))
        })
        .await
    }

    pub(crate) async fn tag_delete_remote(
        self: &Arc<Self>,
        p: TagRemoteParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        write(session, ctx, move |w| {
            known(w, &p.remote)?;
            let mut request = PushRequest::branch(p.remote);
            request.target = PushTarget::DeleteTag(p.name);
            send(w, &request)?;
            Ok(json!({}))
        })
        .await
    }
}
