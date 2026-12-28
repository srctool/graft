// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Patch methods (Patches): make one, look at one, apply one, and fetch one from a GitHub pull request or commit.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use graft_core::patch::{Applied, Kind, PatchError, Patches};
use graft_core::shelf::Shelves;
use graft_hosting::github_client::GitHubClient;
use graft_hosting::remote::parse_remote;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{self, RpcError};
use crate::hosting::HostHttp;
use crate::methods::{backup, write};
use crate::server::{Context, Server};
use crate::wire::{put_path, PathRef};

#[derive(Debug, Deserialize)]
pub(crate) struct CreateParams {
    root: String,
    from: String,
    #[serde(default)]
    commits: Vec<String>,
    #[serde(default)]
    paths: Vec<PathRef>,
    base: Option<String>,
    target: Option<String>,
    #[serde(default)]
    mails: bool,
    #[serde(default)]
    save: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct TextParams {
    root: String,
    patch: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ApplyParams {
    root: String,
    patch: String,
    #[serde(rename = "as")]
    how: String,
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct FetchParams {
    root: String,
    url: String,
}

impl From<PatchError> for RpcError {
    fn from(failure: PatchError) -> Self {
        let text = failure.to_string();
        let code = match failure {
            PatchError::Git(e) => return e.into(),
            PatchError::Unknown | PatchError::NotAPatch | PatchError::Large => {
                return RpcError::params(text)
            }
            PatchError::Nothing => "GIT-R-PATCH-NONE",
            PatchError::Busy => "GIT-R-PATCH-BUSY",
            PatchError::Rejected => "GIT-R-PATCH-REJ",
            PatchError::Io(_) => "GIT-R-PATCH-IO",
        };
        RpcError::new(error::CONFLICT, code, text)
    }
}

/// A new file in `folder`, never one that is there already.
fn keep(folder: &Path, patch: &[u8]) -> Result<String, PatchError> {
    for at in 1..100 {
        let file = if at == 1 {
            "changes.patch".to_owned()
        } else {
            format!("changes-{at}.patch")
        };
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(folder.join(&file))
        {
            Ok(mut out) => {
                out.write_all(patch)?;
                return Ok(file);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
    }
    Err(PatchError::Io(std::io::ErrorKind::AlreadyExists.into()))
}

/// The pull request or commit a `github.com` address names, as the API routes it.
fn hosted_route(url: &str) -> Option<(graft_hosting::model::HostedRepo, String)> {
    let rest = url.trim().strip_prefix("https://github.com/")?;
    let rest = rest.split(['?', '#']).next()?;
    let mut parts = rest.trim_end_matches('/').split('/');
    let (owner, name, kind, id) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let id = id
        .strip_suffix(".patch")
        .or_else(|| id.strip_suffix(".diff"))
        .unwrap_or(id);
    let route = match kind {
        "pull" if id.parse::<u64>().is_ok() => format!("pulls/{id}"),
        "commit" if !id.is_empty() && id.chars().all(|c| c.is_ascii_hexdigit()) => {
            format!("commits/{id}")
        }
        _ => return None,
    };
    let repo = parse_remote(&format!("https://github.com/{owner}/{name}"))?;
    Some((repo, route))
}

impl Server {
    pub(crate) async fn patch_create(
        self: &Arc<Self>,
        p: CreateParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        let picked = p
            .paths
            .iter()
            .map(PathRef::resolve)
            .collect::<Result<Vec<_>, _>>()?;
        write(session, ctx, move |w| {
            let patches = Patches {
                runner: w.runner(),
                cwd: w.cwd(),
                git_dir: &paths.git_dir,
                cancel: w.cancel_token(),
            };
            let patch = match p.from.as_str() {
                "changes" => patches.of_changes(&picked)?,
                "commits" => patches.of_commits(&p.commits)?,
                "range" => patches.of_range(
                    p.base.as_deref().unwrap_or_default(),
                    p.target.as_deref().unwrap_or("HEAD"),
                    p.mails,
                )?,
                _ => return Err(RpcError::params("from is changes, commits or range")),
            };
            let size = patch.len();
            if p.save {
                let file = keep(w.cwd(), &patch)?;
                return Ok(json!({ "file": file, "patch": null, "size": size }));
            }
            let text = String::from_utf8(patch).map_err(|_| {
                RpcError::params(
                    "The patch has bytes that are not text: save it to a file instead.",
                )
            })?;
            Ok(json!({ "file": null, "patch": text, "size": size }))
        })
        .await
    }

    pub(crate) async fn patch_preview(
        self: &Arc<Self>,
        p: TextParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        write(session, ctx, move |w| {
            let preview = Patches {
                runner: w.runner(),
                cwd: w.cwd(),
                git_dir: &paths.git_dir,
                cancel: w.cancel_token(),
            }
            .preview(p.patch.as_bytes())?;
            let files: Vec<Value> = preview
                .files
                .iter()
                .map(|f| {
                    let mut file = json!({ "added": f.added, "removed": f.removed });
                    put_path(&mut file, "path", &f.path);
                    file
                })
                .collect();
            let kind = match preview.kind {
                Kind::Mail => "mail",
                Kind::Diff => "diff",
            };
            Ok(json!({
                "kind": kind,
                "files": files,
                "subjects": preview.subjects,
                "clean": preview.clean,
            }))
        })
        .await
    }

    pub(crate) async fn patch_apply(
        self: &Arc<Self>,
        p: ApplyParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let paths = session.paths().clone();
        write(session, ctx, move |w| {
            let patches = Patches {
                runner: w.runner(),
                cwd: w.cwd(),
                git_dir: &paths.git_dir,
                cancel: w.cancel_token(),
            };
            let applied = match p.how.as_str() {
                "commits" => {
                    backup(w, &paths, "apply patch");
                    patches.commit(p.patch.as_bytes())?
                }
                "worktree" => {
                    backup(w, &paths, "apply patch");
                    patches.apply(p.patch.as_bytes())?
                }
                "shelf" => {
                    let mut patch = p.patch.into_bytes();
                    patch.push(b'\n');
                    Shelves {
                        runner: w.runner(),
                        cwd: w.cwd(),
                        git_dir: &paths.git_dir,
                        cancel: w.cancel_token(),
                    }
                    .import(p.name.as_deref().unwrap_or("Patch"), &patch)?;
                    Applied::Done
                }
                _ => return Err(RpcError::params("as is commits, worktree or shelf")),
            };
            let result = match applied {
                Applied::Done => "done",
                Applied::Conflicts => "conflicts",
            };
            Ok(json!({ "result": result }))
        })
        .await
    }

    pub(crate) async fn patch_fetch(
        self: &Arc<Self>,
        p: FetchParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let (repo, route) = hosted_route(&p.url).ok_or_else(|| {
            RpcError::params(
                "Only the address of a github.com pull request or commit can be fetched.",
            )
        })?;
        self.use_account_of(Some(&p.root)).await?;
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        let patch = GitHubClient::new(&http, Some(&token), &self.hosting.github)
            .patch_of(&repo, &route)
            .await
            .map_err(|e| self.read_failed(&e, ctx))?;
        let patch = String::from_utf8(patch)
            .map_err(|_| RpcError::params("That patch has bytes that are not text."))?;
        Ok(json!({ "patch": patch }))
    }
}
