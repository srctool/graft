// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The stacked branches' methods (Stacked Branches).

use std::collections::BTreeMap;
use std::sync::Arc;

use graft_core::git::GitCommand;
use graft_core::session::Writer;
use graft_core::stack::{Restacked, Stack, StackError, Stacks, Upstream};
use graft_hosting::github_client::GitHubClient;
use graft_hosting::model::{BranchPull, HostedRepo};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{self, RpcError};
use crate::hosting::{HostHttp, RepoParam};
use crate::methods::{read, write};
use crate::pulls::{hosted, refused};
use crate::server::{Context, Server};

const MARK: &str = "<!-- graft-stack -->";
const END: &str = "<!-- /graft-stack -->";

#[derive(Debug, Deserialize)]
pub(crate) struct NewParams {
    root: String,
    name: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ParentParams {
    root: String,
    branch: String,
    parent: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct BranchParams {
    root: String,
    branch: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct HostedParams {
    root: String,
    branch: String,
    repo: RepoParam,
}

impl From<StackError> for RpcError {
    fn from(failure: StackError) -> Self {
        let text = failure.to_string();
        match failure {
            StackError::Git(e) => e.into(),
            StackError::Integrate(e) => e.into(),
            StackError::Sync(e) => e.into(),
            StackError::Name(_) | StackError::Cycle(..) | StackError::Detached => {
                RpcError::params(text)
            }
            StackError::Unknown(_) | StackError::NotStacked(_) => {
                RpcError::new(error::NOT_FOUND, "GIT-R-STACK-NOTFOUND", text)
            }
        }
    }
}

fn stacks<'a>(w: &'a Writer<'_>, git_dir: &'a std::path::Path) -> Stacks<'a> {
    Stacks {
        runner: w.runner(),
        cwd: w.cwd(),
        git_dir,
        cancel: w.cancel_token(),
    }
}

fn stack_json(stack: &Stack) -> Value {
    let branches: Vec<Value> = stack
        .branches
        .iter()
        .map(|b| {
            let upstream = match b.upstream {
                Upstream::None => "none",
                Upstream::Same => "same",
                Upstream::Ahead => "ahead",
                Upstream::Behind => "behind",
                Upstream::Diverged => "diverged",
            };
            json!({
                "name": b.name,
                "parent": b.parent,
                "head": b.head,
                "commits": b.commits,
                "needsRestack": b.needs_restack,
                "upstream": upstream,
                "elsewhere": b.elsewhere,
            })
        })
        .collect();
    json!({ "trunk": stack.trunk, "branches": branches })
}

fn listed(stacks: &Stacks<'_>, note: &str) -> Result<Value, StackError> {
    let list: Vec<Value> = stacks.list()?.iter().map(stack_json).collect();
    Ok(json!({ "current": stacks.current(), "stacks": list, "note": note }))
}

fn told(outcome: &Restacked) -> String {
    match outcome {
        Restacked::Done { moved, skipped } => {
            let mut note = if moved.is_empty() {
                "Every branch is on its parent already.".to_owned()
            } else {
                format!("Restacked {}.", moved.join(", "))
            };
            if !skipped.is_empty() {
                note += &format!(
                    " Left {}: checked out in another worktree, restack from there.",
                    skipped.join(", ")
                );
            }
            note
        }
        Restacked::Conflicts { branch } => format!(
            "Conflicts while moving {branch}. Resolve them in Changes, continue, then restack again."
        ),
        Restacked::Diverged { branches } => format!(
            "Someone else pushed to {}. Nothing was changed: pull those branches first.",
            branches.join(", ")
        ),
    }
}

/// The description with the list of the stack's pull requests, the one it is on marked.
fn with_list(body: &str, numbers: &[u64], this: u64) -> String {
    let before = body.split(MARK).next().unwrap_or_default().trim_end();
    let after = body.split_once(END).map_or("", |(_, rest)| rest).trim();
    let mut out = before.to_owned();
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out += &format!("{MARK}\nStack, bottom first:\n");
    for number in numbers {
        let here = if *number == this { " ← this one" } else { "" };
        out += &format!("- #{number}{here}\n");
    }
    out += END;
    if !after.is_empty() {
        out += &format!("\n\n{after}");
    }
    out
}

/// What a branch's pull request is opened with, and where its head is.
struct Branch {
    name: String,
    parent: String,
    title: String,
    body: String,
    owner: String,
}

/// The stack `branch` is in, each with its first commit's message and the account its remote is under.
fn described(s: &Stacks<'_>, branch: &str, repo: &HostedRepo) -> Result<Vec<Branch>, RpcError> {
    let text = |command: GitCommand| {
        s.runner
            .run(&command, s.cwd, s.cancel)
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
    };
    let mut out = Vec::new();
    for b in s.stack_of(branch)?.branches {
        let range = format!("{}..{}", b.parent, b.name);
        let log = GitCommand::read(["log", "--reverse", "--format=%s%x00%b%x00", &range, "--"]);
        let log = text(log)?;
        let mut fields = log.split('\0');
        let title = fields.next().unwrap_or_default().trim().to_owned();
        let body = fields.next().unwrap_or_default().trim().to_owned();
        let key = format!("remote.{}.url", s.remote_of(&b.name));
        let owner = text(GitCommand::read(["config", "--get", &key]))
            .ok()
            .and_then(|url| hosted(&url))
            .map_or_else(|| repo.owner.clone(), |r| r.owner);
        out.push(Branch {
            title: if title.is_empty() {
                b.name.clone()
            } else {
                title
            },
            name: b.name,
            parent: b.parent,
            body,
            owner,
        });
    }
    Ok(out)
}

impl Server {
    pub(crate) async fn stack_list(
        self: &Arc<Self>,
        p: crate::wire::RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let git_dir = session.paths().git_dir.clone();
        read(session, ctx, move |r| {
            let s = Stacks {
                runner: r.runner(),
                cwd: r.cwd(),
                git_dir: &git_dir,
                cancel: r.cancel_token(),
            };
            Ok(listed(&s, "")?)
        })
        .await
    }

    async fn stack_act(
        self: &Arc<Self>,
        root: &str,
        ctx: &Context,
        job: impl FnOnce(&Stacks<'_>) -> Result<String, StackError> + Send + 'static,
    ) -> Result<Value, RpcError> {
        let session = self.session(root)?;
        let git_dir = session.paths().git_dir.clone();
        write(session, ctx, move |w| {
            let s = stacks(w, &git_dir);
            let note = job(&s)?;
            Ok(listed(&s, &note)?)
        })
        .await
    }

    pub(crate) async fn stack_new(
        self: &Arc<Self>,
        p: NewParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.stack_act(&p.root, ctx, move |s| {
            s.create(&p.name)?;
            Ok(format!("Made {} and checked it out.", p.name))
        })
        .await
    }

    pub(crate) async fn stack_parent(
        self: &Arc<Self>,
        p: ParentParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.stack_act(&p.root, ctx, move |s| {
            s.set_parent(&p.branch, p.parent.as_deref())?;
            Ok(match p.parent {
                Some(parent) => format!("{} now sits on {parent}. Restack to move it.", p.branch),
                None => format!("{} is out of its stack.", p.branch),
            })
        })
        .await
    }

    pub(crate) async fn stack_restack(
        self: &Arc<Self>,
        p: BranchParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.stack_act(&p.root, ctx, move |s| Ok(told(&s.restack(&p.branch)?)))
            .await
    }

    pub(crate) async fn stack_sync(
        self: &Arc<Self>,
        p: BranchParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.use_account_of(Some(&p.root)).await?;
        self.stack_act(&p.root, ctx, move |s| Ok(told(&s.sync(&p.branch)?)))
            .await
    }

    pub(crate) async fn stack_push(
        self: &Arc<Self>,
        p: BranchParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.use_account_of(Some(&p.root)).await?;
        self.stack_act(&p.root, ctx, move |s| {
            let pushed = s.push(&p.branch)?;
            Ok(if pushed.is_empty() {
                "Nothing to push.".to_owned()
            } else {
                format!("Pushed {}.", pushed.join(", "))
            })
        })
        .await
    }

    pub(crate) async fn stack_remove(
        self: &Arc<Self>,
        p: BranchParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.stack_act(&p.root, ctx, move |s| {
            s.remove_merged(&p.branch)?;
            Ok(format!(
                "Deleted {}. Restack to drop its commits from the branches above.",
                p.branch
            ))
        })
        .await
    }

    pub(crate) async fn stack_pulls(
        self: &Arc<Self>,
        p: HostedParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let repo = p.repo.resolve()?;
        self.use_account_of(Some(&p.root)).await?;
        let token = self.reading_token().await?;
        let session = self.session(&p.root)?;
        let git_dir = session.paths().git_dir.clone();
        let (of, branch) = (repo.clone(), p.branch);
        let branches = write(session, ctx, move |w| {
            described(&stacks(w, &git_dir), &branch, &of)
        })
        .await?;
        let http = HostHttp(self);
        let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
        let mut pulls = BTreeMap::new();
        for b in branches {
            let found = client
                .pull_of_branch(&repo, &b.owner, &b.name)
                .await
                .map_err(|e| self.read_failed(&e, ctx))?;
            if let Some(found) = found {
                pulls.insert(b.name, found);
            }
        }
        Ok(json!({ "pulls": pulls }))
    }

    /// Pushes the stack, then opens or retargets one pull request per branch and writes the stack list into
    /// each description.
    pub(crate) async fn stack_submit(
        self: &Arc<Self>,
        p: HostedParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let repo = p.repo.resolve()?;
        self.use_account_of(Some(&p.root)).await?;
        let token = self.reading_token().await?;
        let session = self.session(&p.root)?;
        let git_dir = session.paths().git_dir.clone();
        let (of, branch) = (repo.clone(), p.branch);
        let branches = write(session, ctx, move |w| {
            let s = stacks(w, &git_dir);
            if s.stack_of(&branch)?
                .branches
                .iter()
                .any(|b| b.needs_restack)
            {
                return Err(RpcError::params(
                    "restack first: a branch is behind its parent",
                ));
            }
            s.push(&branch)?;
            described(&s, &branch, &of)
        })
        .await?;
        let http = HostHttp(self);
        let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
        let mut pulls: Vec<(String, String, BranchPull)> = Vec::new();
        let mut opened = 0;
        for b in branches {
            let found = client
                .pull_of_branch(&repo, &b.owner, &b.name)
                .await
                .map_err(|e| self.read_failed(&e, ctx))?;
            let pull = match found {
                Some(pull) if pull.state == "open" => pull,
                Some(pull) if pull.state == "merged" => {
                    return Err(RpcError::params(format!(
                        "#{} of {} is merged: remove that branch from the stack first",
                        pull.number, b.name
                    )))
                }
                _ => {
                    let head = if b.owner.eq_ignore_ascii_case(&repo.owner) {
                        b.name.clone()
                    } else {
                        format!("{}:{}", b.owner, b.name)
                    };
                    let number = client
                        .create_pull(&repo, &b.title, &head, &b.parent, &b.body, false)
                        .await
                        .map_err(|e| refused(&e))?;
                    opened += 1;
                    BranchPull {
                        number,
                        state: "open".to_owned(),
                        base: b.parent.clone(),
                        url: format!(
                            "https://github.com/{}/{}/pull/{number}",
                            repo.owner, repo.name
                        ),
                        body: b.body.clone(),
                    }
                }
            };
            pulls.push((b.name, b.parent, pull));
        }
        let numbers: Vec<u64> = pulls.iter().map(|(.., p)| p.number).collect();
        for (_, parent, pull) in &mut pulls {
            let body = if numbers.len() > 1 {
                with_list(&pull.body, &numbers, pull.number)
            } else {
                pull.body.clone()
            };
            if body != pull.body || *parent != pull.base {
                client
                    .update_pull(&repo, pull.number, parent, &body)
                    .await
                    .map_err(|e| refused(&e))?;
                pull.base.clone_from(parent);
                pull.body = body;
            }
        }
        let count = pulls.len();
        let by_branch: BTreeMap<String, BranchPull> = pulls
            .into_iter()
            .map(|(name, _, pull)| (name, pull))
            .collect();
        let note = format!("Submitted {count} pull requests, {opened} of them new.");
        Ok(json!({ "pulls": by_branch, "note": note }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stack_list_is_replaced_and_what_was_written_stays() {
        let first = with_list("Adds the API.", &[1, 2], 2);
        assert!(first.starts_with("Adds the API.\n\n"));
        assert!(first.contains("- #2 ← this one"));
        let again = with_list(&format!("{first}\n\nNotes."), &[2, 3], 2);
        assert!(!again.contains("#1"));
        assert_eq!(again.matches(MARK).count(), 1);
        assert!(again.ends_with("\n\nNotes."));
    }
}
