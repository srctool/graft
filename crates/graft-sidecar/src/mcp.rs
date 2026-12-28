// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The tools Graft adds to Croft's MCP server (S1-16): `graft_status`, `graft_diff`, `graft_stage` and
//! `graft_commit` (the rest are in `mcp_tools`). Croft runs the one MCP server; an agent's call reaches the sidecar as `mcp.call { tool, input }`
//! and is answered `{ output, isError? }`. The tools declared in `sprout.toml` as `read` or `act` (an `act` tool
//! asks the user the first time in each session: that is the confirmation the Threat Model asks for), with their
//! input schemas in `protocol/mcp/`.
//!
//! Each tool is a thin layer over the sidecar's own methods, so an agent and a view do the same thing the same
//! way, through the same write queue and the same guards. What no tool does, on purpose (Threat Model T11):
//! amend, force, push, skip the guard (`no_verify`), allow a guard finding, touch the configuration or a profile.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::RpcError;
use crate::server::{Context, Server};

/// Files `status` lists before it says there are more.
const MAX_FILES: usize = 500;
/// Lines of diff `diff` returns before it says it stopped.
const MAX_DIFF_LINES: usize = 800;
/// Paths one `stage` call takes.
const MAX_PATHS: usize = 200;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpCall {
    pub tool: String,
    #[serde(default)]
    pub input: Value,
}

impl Server {
    /// `mcp.call`: runs a tool. A tool that fails answers `isError: true` with what an agent needs to fix it;
    /// only a malformed call is an RPC error.
    pub(crate) async fn mcp_call(
        self: &Arc<Self>,
        call: McpCall,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        if !crate::MCP_TOOLS.contains(&call.tool.as_str()) {
            return Err(RpcError::method_not_found(&format!("tool {}", call.tool)));
        }
        let result = self.run_tool(&call.tool, call.input, ctx).await;
        Ok(match result {
            Ok(output) => json!({ "output": output }),
            Err(error) => json!({
                "output": {
                    "ok": false,
                    "code": error.data.get("code").cloned().unwrap_or(Value::Null),
                    "message": error.message,
                    // A blocked commit carries the findings (secrets already masked); a git failure its output.
                    "findings": error.data.get("findings").cloned().unwrap_or(Value::Null),
                    "detail": error.data.get("detail").cloned().unwrap_or(Value::Null),
                },
                "isError": true,
            }),
        })
    }

    async fn run_tool(
        self: &Arc<Self>,
        tool: &str,
        input: Value,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        // My Work is the account's: a project only says which profile's account to use, so none is needed.
        let root = match self.tool_root(&input) {
            Err(_) if tool == "my_work" && input.get("root").is_none() => String::new(),
            found => found?,
        };
        match tool {
            "status" => self.tool_status(&root, ctx).await,
            "diff" => self.tool_diff(&root, &input, ctx).await,
            "stage" => self.tool_stage(&root, &input, ctx).await,
            "commit" => self.tool_commit(&root, &input, ctx).await,
            other => self.more_tool(other, &root, &input, ctx).await,
        }
    }

    /// The project a tool works on: `root` in the input, or the only one open.
    fn tool_root(&self, input: &Value) -> Result<String, RpcError> {
        if let Some(root) = input.get("root").and_then(Value::as_str) {
            return Ok(root.to_owned());
        }
        let open = self.open_roots();
        match open.as_slice() {
            [only] => Ok(only.clone()),
            [] => Err(RpcError::params(
                "No project is open in Graft. Open a folder first, or pass `root`.",
            )),
            many => Err(RpcError::params(format!(
                "More than one project is open: pass `root`, one of {}.",
                many.join(", ")
            ))),
        }
    }

    /// Another method of the sidecar, boxed because a tool is itself reached through `dispatch`.
    pub(crate) fn call<'a>(
        self: &'a Arc<Self>,
        method: &'a str,
        params: Value,
        ctx: &'a Context,
    ) -> Pin<Box<dyn Future<Output = Result<Value, RpcError>> + Send + 'a>> {
        Box::pin(self.dispatch(method, params, ctx.clone()))
    }

    async fn tool_status(self: &Arc<Self>, root: &str, ctx: &Context) -> Result<Value, RpcError> {
        let snapshot = self
            .call("graft.snapshot", json!({ "root": root }), ctx)
            .await?;
        let status = self
            .call(
                "graft.status",
                json!({ "root": root, "includeSubmodules": true }),
                ctx,
            )
            .await?;
        let mut files = Vec::new();
        for group in status["groups"].as_array().into_iter().flatten() {
            let prefix = group["root"].as_str().unwrap_or("");
            for file in group["files"].as_array().into_iter().flatten() {
                let path = file["path"].as_str().unwrap_or("");
                files.push(json!({
                    "path": if prefix.is_empty() { path.to_owned() } else { format!("{prefix}/{path}") },
                    "staged": file["index"],
                    "unstaged": file["worktree"],
                    "untracked": file["untracked"],
                    "conflict": file["conflict"],
                }));
            }
        }
        let total = files.len();
        files.truncate(MAX_FILES);
        Ok(json!({
            "ok": true,
            "root": root,
            "branch": snapshot["branch"],
            "head": snapshot["head"],
            "upstream": snapshot["upstream"],
            "ahead": snapshot["ahead"],
            "behind": snapshot["behind"],
            "operation": snapshot["operation"],
            "files": files,
            "truncated": total > MAX_FILES,
            "total": total,
        }))
    }

    async fn tool_diff(
        self: &Arc<Self>,
        root: &str,
        input: &Value,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let path = input
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::params("`path` is needed."))?;
        let side = input
            .get("side")
            .and_then(Value::as_str)
            .unwrap_or("worktree");
        let side_param = match side {
            "worktree" | "index" => json!(side),
            commit => json!({ "commit": commit }),
        };
        let diff = self
            .call(
                "graft.diff",
                json!({ "root": root, "path": path, "side": side_param }),
                ctx,
            )
            .await?;
        let mut lines = Vec::new();
        for hunk in diff["hunks"].as_array().into_iter().flatten() {
            lines.push(hunk["header"].as_str().unwrap_or("").to_owned());
            for line in hunk["lines"].as_array().into_iter().flatten() {
                let mark = match line["kind"].as_str() {
                    Some("added") => "+",
                    Some("removed") => "-",
                    _ => " ",
                };
                lines.push(format!("{mark}{}", line["text"].as_str().unwrap_or("")));
            }
        }
        let total = lines.len();
        lines.truncate(MAX_DIFF_LINES);
        Ok(json!({
            "ok": true,
            "path": path,
            "side": side,
            "binary": diff["binary"],
            "tooLarge": diff["tooLarge"],
            "text": lines.join("\n"),
            "truncated": total > MAX_DIFF_LINES,
            "lines": total,
        }))
    }

    async fn tool_stage(
        self: &Arc<Self>,
        root: &str,
        input: &Value,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let paths: Vec<&str> = input
            .get("paths")
            .and_then(Value::as_array)
            .map(|list| list.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        if paths.is_empty() || paths.len() > MAX_PATHS {
            return Err(RpcError::params(format!(
                "`paths` lists 1 to {MAX_PATHS} files, relative to the project."
            )));
        }
        let unstage = input
            .get("unstage")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let selection: Vec<Value> = paths.iter().map(|p| json!({ "path": p })).collect();
        self.call(
            if unstage {
                "graft.unstage"
            } else {
                "graft.stage"
            },
            json!({ "root": root, "selection": selection }),
            ctx,
        )
        .await?;
        let status = self.tool_status(root, ctx).await?;
        let staged = status["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|f| !f["staged"].is_null())
            .count();
        Ok(
            json!({ "ok": true, "changed": paths.len(), "unstaged": unstage, "stagedFiles": staged }),
        )
    }

    async fn tool_commit(
        self: &Arc<Self>,
        root: &str,
        input: &Value,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let message = input
            .get("message")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .ok_or_else(|| RpcError::params("`message` is needed."))?;
        // Only the message: no amend, no `--no-verify`, no allowed findings. The guard runs as it does for a
        // person, and a block comes back to the agent as findings it must fix.
        let done = self
            .call(
                "graft.commit",
                json!({ "root": root, "message": message }),
                ctx,
            )
            .await?;
        Ok(json!({ "ok": true, "commit": done["commit"] }))
    }
}
