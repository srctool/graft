// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The rest of the agent's tools (S6-5, MCP Server): shelves, changelists, Local History, review comments, stacks,
//! compare, My Work, the guard and who the project commits as. Like the first four, each calls the sidecar's own
//! methods. Only `history_restore` overwrites files, and it needs `confirm: true` because Croft has no
//! "destructive" mark for a tool yet. None pushes, deletes a branch or a shelf, or changes configuration.

use std::sync::Arc;

use serde_json::{json, Map, Value};

use crate::error::RpcError;
use crate::server::{Context, Server};

/// Entries of a long list an answer carries before it says it was cut.
const MAX_ENTRIES: usize = 200;
/// Snapshots `history_deleted` looks back through.
const RECENT_SNAPSHOTS: usize = 20;

fn needed(input: &Value, key: &str) -> Result<String, RpcError> {
    input
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| RpcError::params(format!("`{key}` is needed.")))
}

fn number(input: &Value, key: &str) -> Result<u64, RpcError> {
    input
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| RpcError::params(format!("`{key}` is needed, a number.")))
}

/// `paths` as the methods take them; empty when the input has none.
fn paths(input: &Value) -> Vec<Value> {
    input
        .get("paths")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|path| json!({ "path": path }))
        .collect()
}

/// `answer` with `ok`, and each long list cut.
fn done(answer: Value) -> Value {
    let mut map = match answer {
        Value::Object(map) => map,
        other => Map::from_iter([("result".to_owned(), other)]),
    };
    let mut truncated = false;
    for value in map.values_mut() {
        if let Value::Array(list) = value {
            truncated |= list.len() > MAX_ENTRIES;
            list.truncate(MAX_ENTRIES);
        }
    }
    if truncated {
        map.insert("truncated".to_owned(), json!(true));
    }
    map.insert("ok".to_owned(), json!(true));
    Value::Object(map)
}

impl Server {
    pub(crate) async fn more_tool(
        self: &Arc<Self>,
        tool: &str,
        root: &str,
        input: &Value,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let at = || json!({ "root": root });
        let answer = match tool {
            "whoami" => self.tool_whoami(root, ctx).await?,
            "doctor" => self.tool_doctor(root, ctx).await?,
            "guard" => {
                let range = input.get("range").and_then(Value::as_str);
                let scope = if range.is_some() { "range" } else { "staged" };
                let params = json!({ "root": root, "scope": scope, "range": range });
                self.call("graft.guardCheck", params, ctx).await?
            }
            "shelf_list" => self.call("graft.shelf.list", at(), ctx).await?,
            "shelf_show" => {
                let params = json!({ "root": root, "id": needed(input, "id")? });
                self.call("graft.shelf.files", params, ctx).await?
            }
            "shelve" => self.tool_shelve(root, input, ctx).await?,
            "unshelve" => {
                let params =
                    json!({ "root": root, "id": needed(input, "id")?, "selection": paths(input) });
                self.call("graft.shelf.restore", params, ctx).await?
            }
            "changelist_list" => self.call("graft.changelists.get", at(), ctx).await?,
            "changelist_new" => {
                let name = needed(input, "name")?;
                self.lists_on(root, ctx).await?;
                let params = json!({ "root": root, "name": name, "description": input["description"].as_str().unwrap_or("") });
                self.call("graft.changelists.create", params, ctx).await?
            }
            "changelist_move" => {
                let (files, to) = (paths(input), number(input, "to")?);
                if files.is_empty() {
                    return Err(RpcError::params("`paths` is needed."));
                }
                self.lists_on(root, ctx).await?;
                let params = json!({ "root": root, "files": files, "to": to });
                self.call("graft.changelists.move", params, ctx).await?
            }
            "changelist_active" => {
                let id = number(input, "id")?;
                self.lists_on(root, ctx).await?;
                let params = json!({ "root": root, "id": id });
                self.call("graft.changelists.activate", params, ctx).await?
            }
            "changelist_commit" => {
                // Only the list and the message: no amend, no `--no-verify`, no allowed findings.
                let (id, message) = (number(input, "id")?, needed(input, "message")?);
                self.lists_on(root, ctx).await?;
                let params = json!({ "root": root, "id": id, "message": message });
                self.call("graft.changelists.commit", params, ctx).await?
            }
            "snapshot" => {
                let params = json!({ "root": root, "label": input["label"].as_str() });
                self.call("graft.history.snapshot", params, ctx).await?
            }
            "history_list" => match input.get("id").and_then(Value::as_str) {
                Some(id) => {
                    let params = json!({ "root": root, "id": id });
                    self.call("graft.history.files", params, ctx).await?
                }
                None => {
                    let limit = input["limit"]
                        .as_u64()
                        .unwrap_or(50)
                        .min(MAX_ENTRIES as u64);
                    let params = json!({ "root": root, "limit": limit });
                    self.call("graft.history.list", params, ctx).await?
                }
            },
            "history_deleted" => self.tool_deleted(root, ctx).await?,
            "history_restore" => {
                let (id, files) = (needed(input, "id")?, paths(input));
                if input.get("confirm").and_then(Value::as_bool) != Some(true) {
                    return Err(RpcError::params(
                        "This overwrites files. Ask the user, then pass `confirm: true`.",
                    ));
                }
                // Named files only: an agent never puts the whole tree back.
                if files.is_empty() {
                    return Err(RpcError::params("`paths` is needed."));
                }
                let params = json!({ "root": root, "id": id, "files": files });
                self.call("graft.history.restore", params, ctx).await?
            }
            "review_feedback" => {
                let mut list = self.call("graft.review.list", at(), ctx).await?;
                let branch = input.get("branch").and_then(Value::as_str);
                if let Some(comments) = list["comments"].as_array_mut() {
                    comments.retain(|c| {
                        c["resolved"] != true && branch.map_or(true, |b| c["branch"] == b)
                    });
                }
                list
            }
            "review_resolve" => {
                let params = json!({ "root": root, "id": number(input, "id")? });
                self.call("graft.review.resolve", params, ctx).await?;
                json!({})
            }
            "stack_show" => self.call("graft.stack.list", at(), ctx).await?,
            "stack_branch" => {
                let params = json!({ "root": root, "name": needed(input, "name")? });
                self.call("graft.stack.new", params, ctx).await?
            }
            "stack_restack" => {
                let params = json!({ "root": root, "branch": needed(input, "branch")? });
                self.call("graft.stack.restack", params, ctx).await?
            }
            "compare" => {
                let params = json!({
                    "root": root,
                    "base": needed(input, "base")?,
                    "target": input["target"].as_str().unwrap_or("HEAD"),
                    "direct": input["direct"].as_bool().unwrap_or(false),
                });
                self.call("graft.compare", params, ctx).await?
            }
            "my_work" => {
                let params = if root.is_empty() { json!({}) } else { at() };
                self.call("graft.work.list", params, ctx).await?
            }
            other => return Err(RpcError::method_not_found(other)),
        };
        Ok(done(answer))
    }

    /// Changelists are Graft's own and off until used: a tool that writes one turns them on.
    async fn lists_on(self: &Arc<Self>, root: &str, ctx: &Context) -> Result<(), RpcError> {
        let params = json!({ "root": root, "enabled": true });
        self.call("graft.changelists.setMode", params, ctx).await?;
        Ok(())
    }

    async fn tool_shelve(
        self: &Arc<Self>,
        root: &str,
        input: &Value,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let name = needed(input, "name")?;
        let mut selection = paths(input);
        if selection.is_empty() {
            let status = self
                .call("graft.status", json!({ "root": root }), ctx)
                .await?;
            for file in status["groups"][0]["files"]
                .as_array()
                .into_iter()
                .flatten()
            {
                selection.push(match file.get("pathB64").filter(|v| !v.is_null()) {
                    Some(raw) => json!({ "pathB64": raw }),
                    None => json!({ "path": file["path"] }),
                });
            }
        }
        if selection.is_empty() {
            return Err(RpcError::params("There is nothing to shelve."));
        }
        let params = json!({
            "root": root,
            "name": name,
            "description": input["description"].as_str().unwrap_or(""),
            "keep": input["keep"].as_bool().unwrap_or(false),
            "selection": selection,
        });
        self.call("graft.shelf.shelve", params, ctx).await
    }

    /// Files a recent snapshot has and the working tree doesn't, each with the newest snapshot that has it.
    async fn tool_deleted(self: &Arc<Self>, root: &str, ctx: &Context) -> Result<Value, RpcError> {
        let params = json!({ "root": root, "limit": RECENT_SNAPSHOTS });
        let history = self.call("graft.history.list", params, ctx).await?;
        let mut files: Vec<Value> = Vec::new();
        for entry in history["entries"].as_array().into_iter().flatten() {
            let params = json!({ "root": root, "id": entry["id"] });
            let changed = self.call("graft.history.files", params, ctx).await?;
            for file in changed["files"].as_array().into_iter().flatten() {
                if file["change"] == "deleted" && !files.iter().any(|f| f["path"] == file["path"]) {
                    files.push(
                        json!({ "path": file["path"], "id": entry["id"], "time": entry["time"] }),
                    );
                }
            }
        }
        Ok(json!({ "files": files }))
    }

    async fn tool_whoami(self: &Arc<Self>, root: &str, ctx: &Context) -> Result<Value, RpcError> {
        let state = self
            .call("graft.profile.list", json!({ "root": root }), ctx)
            .await?;
        let identity = &state["identity"];
        let profile = state["profiles"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|p| p["id"] == identity["profile"]);
        // Offline or not allowed to reach GitHub: the rest of the answer still holds.
        let account = self
            .call("graft.hosting.account", json!({ "root": root }), ctx)
            .await
            .ok();
        Ok(json!({
            "identity": identity,
            "profile": profile.map(|p| json!({
                "name": p["name"],
                "signing": p["signing"],
                "signingKey": p["signingKey"],
                "sshKey": p["sshKey"],
            })),
            "account": account.filter(|a| a["signedIn"] == true).map(|a| a["login"].clone()),
        }))
    }

    async fn tool_doctor(self: &Arc<Self>, root: &str, ctx: &Context) -> Result<Value, RpcError> {
        let who = self.tool_whoami(root, ctx).await?;
        let snapshot = self
            .call("graft.snapshot", json!({ "root": root }), ctx)
            .await?;
        let set = |key: &str| who["identity"][key].as_str().is_some_and(|v| !v.is_empty());
        let check = |name: &str, ok: bool, problem: &str| json!({ "name": name, "ok": ok, "problem": if ok { Value::Null } else { json!(problem) } });
        let checks = vec![
            check(
                "userName",
                set("userName"),
                "user.name is not set: a commit would fail.",
            ),
            check(
                "userEmail",
                set("userEmail"),
                "user.email is not set: a commit would fail.",
            ),
            check(
                "profile",
                who["identity"]["overridden"] != true,
                "The repository's own config overrides the profile's identity.",
            ),
            check(
                "branch",
                !snapshot["branch"].is_null(),
                "HEAD is detached: new commits are on no branch.",
            ),
            check(
                "operation",
                snapshot["operation"].is_null(),
                "A merge, rebase or other operation is unfinished.",
            ),
            check(
                "account",
                !who["account"].is_null(),
                "No GitHub account is connected: pull requests and issues are not available.",
            ),
        ];
        Ok(json!({ "checks": checks }))
    }
}
