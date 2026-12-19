// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The JSON-RPC loop: reads framed messages, runs each request on its own task, sends responses, progress and
//! events through one writer, and cancels requests on `$/cancelRequest`.
//!
//! git work is blocking, so every method runs its session calls in `spawn_blocking`; the write queue inside the
//! session keeps mutations in order (ADR-3).
//!
//! Notifications the host sends:
//!
//! | Method | Params | Effect |
//! |---|---|---|
//! | `initialized`, `exit` | | `exit` ends the loop |
//! | `$/cancelRequest` | `{ id }` | cancels that request |
//! | `fs.changed` | `{ root, paths, kind? }` | refresh as the Architecture note says |
//! | `fs.rescan` | `{ root }` | refresh everything |
//! | `lifecycle.shown` | `{ root? }` | refresh everything stale (one root, or every open one) |

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use graft_core::git::{CancelToken, GitRunner};
use graft_core::session::{Event, Session, SessionConfig, Sessions};
use serde_json::{json, Value};
use tokio::io::{AsyncBufRead, AsyncWrite};
use tokio::sync::mpsc;

use crate::error::{RpcError, INVALID_REQUEST, PARSE_ERROR};
use crate::frame::{read_frame, write_frame};
use crate::methods::GraphData;
use crate::wire::{changed_path, root_to_path, snapshot_json};

/// What handlers know about the request they serve.
#[derive(Clone)]
pub struct Context {
    pub cancel: CancelToken,
    pub out: mpsc::UnboundedSender<Vec<u8>>,
}

impl Context {
    /// Sends a notification to the host.
    pub fn notify(&self, method: &str, params: Value) {
        send(
            &self.out,
            &json!({ "jsonrpc": "2.0", "method": method, "params": params }),
        );
    }

    /// `$/progress { token, value }`, when the request gave a token.
    pub fn progress(&self, token: &Option<Value>, value: Value) {
        if let Some(token) = token {
            self.notify("$/progress", json!({ "token": token, "value": value }));
        }
    }
}

fn send(out: &mpsc::UnboundedSender<Vec<u8>>, message: &Value) {
    // `to_vec` cannot fail on a `Value`; a closed channel means the loop has ended.
    if let Ok(bytes) = serde_json::to_vec(message) {
        let _ = out.send(bytes);
    }
}

pub struct Server {
    pub(crate) sessions: Sessions,
    pub(crate) graphs: Mutex<HashMap<PathBuf, Arc<GraphData>>>,
    inflight: Mutex<HashMap<String, CancelToken>>,
    out: mpsc::UnboundedSender<Vec<u8>>,
    outbox: Mutex<Option<mpsc::UnboundedReceiver<Vec<u8>>>>,
}

impl Server {
    pub fn new(runner: GitRunner, config: SessionConfig) -> Arc<Self> {
        let (out, rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let events = out.clone();
        let sink: graft_core::session::EventSink = Arc::new(move |event| {
            let (method, params) = match event {
                Event::SnapshotChanged { root, snapshot } => {
                    let mut params = snapshot_json(&snapshot);
                    params["root"] = json!(root.to_string_lossy());
                    ("graft.snapshotChanged", params)
                }
                Event::StatusChanged {
                    root,
                    status_version,
                } => (
                    "graft.statusChanged",
                    json!({ "root": root.to_string_lossy(), "statusVersion": status_version }),
                ),
            };
            send(
                &events,
                &json!({ "jsonrpc": "2.0", "method": method, "params": params }),
            );
        });
        Arc::new(Self {
            sessions: Sessions::new(runner, sink, config),
            graphs: Mutex::new(HashMap::new()),
            inflight: Mutex::new(HashMap::new()),
            out,
            outbox: Mutex::new(Some(rx)),
        })
    }

    pub(crate) fn session(&self, root: &str) -> Result<Arc<Session>, RpcError> {
        let path = root_to_path(root)?;
        self.sessions
            .get(&path)
            .ok_or_else(|| RpcError::not_open(root))
    }

    fn handle_notification(&self, method: &str, params: &Value) {
        match method {
            "$/cancelRequest" => {
                if let Some(id) = params.get("id") {
                    if let Some(token) = self.inflight.lock().unwrap().get(&id.to_string()) {
                        token.cancel();
                    }
                }
            }
            "fs.changed" => {
                let Some(session) = params
                    .get("root")
                    .and_then(Value::as_str)
                    .and_then(|r| self.session(r).ok())
                else {
                    return;
                };
                let paths: Vec<PathBuf> = params
                    .get("paths")
                    .and_then(Value::as_array)
                    .map(|list| {
                        list.iter()
                            .filter_map(Value::as_str)
                            .map(changed_path)
                            .collect()
                    })
                    .unwrap_or_default();
                session.on_fs_changed(&paths);
            }
            "fs.rescan" | "lifecycle.shown" => {
                let root = params.get("root").and_then(Value::as_str);
                let sessions: Vec<Arc<Session>> = match root {
                    Some(root) => self.session(root).into_iter().collect(),
                    None => self.sessions.all(),
                };
                for session in sessions {
                    session.on_shown();
                }
            }
            _ => {}
        }
    }

    /// Stops every session; queued writes finish first.
    async fn shutdown(self: &Arc<Self>) {
        for token in self.inflight.lock().unwrap().values() {
            token.cancel();
        }
        let this = Arc::clone(self);
        let _ = tokio::task::spawn_blocking(move || this.sessions.close_all()).await;
    }

    /// Makes the request cancellable from the moment it is read, before its task has started: a
    /// `$/cancelRequest` that follows at once must find it.
    fn register(&self, id: &Value) -> CancelToken {
        let cancel = CancelToken::new();
        self.inflight
            .lock()
            .unwrap()
            .insert(id.to_string(), cancel.clone());
        cancel
    }

    async fn serve_request(
        self: Arc<Self>,
        id: Value,
        cancel: CancelToken,
        method: String,
        params: Value,
    ) {
        let key = id.to_string();
        let ctx = Context {
            cancel: cancel.clone(),
            out: self.out.clone(),
        };
        // A request waiting in a write queue behind a long job must still answer at once when it is cancelled:
        // the token is a flag, so look at it between polls. The abandoned job is skipped (or its git process
        // killed) by the token itself.
        let result = {
            let work = self.dispatch(&method, params, ctx);
            tokio::pin!(work);
            loop {
                tokio::select! {
                    done = &mut work => break done,
                    () = tokio::time::sleep(std::time::Duration::from_millis(20)) => {
                        if cancel.is_cancelled() {
                            break Err(RpcError::cancelled());
                        }
                    }
                }
            }
        };
        self.inflight.lock().unwrap().remove(&key);
        let result = if cancel.is_cancelled() && result.is_err() {
            Err(RpcError::cancelled())
        } else {
            result
        };
        let message = match result {
            Ok(value) => json!({ "jsonrpc": "2.0", "id": id, "result": value }),
            Err(error) => json!({ "jsonrpc": "2.0", "id": id, "error": error.to_json() }),
        };
        send(&self.out, &message);
    }
}

/// Runs the loop until the input ends or the host sends `exit`.
pub async fn serve<R, W>(server: Arc<Server>, mut input: R, mut output: W) -> std::io::Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
{
    let mut outbox = server
        .outbox
        .lock()
        .unwrap()
        .take()
        .ok_or_else(|| std::io::Error::other("the server is already serving"))?;
    let writer = tokio::spawn(async move {
        // An empty message is the signal to stop, sent after the last response.
        while let Some(bytes) = outbox.recv().await {
            if bytes.is_empty() || write_frame(&mut output, &bytes).await.is_err() {
                break;
            }
        }
    });

    let mut tasks = tokio::task::JoinSet::new();
    let result = loop {
        let frame = match read_frame(&mut input).await {
            Ok(Some(frame)) => frame,
            Ok(None) => break Ok(()),
            Err(error) => break Err(error),
        };
        let message: Value = match serde_json::from_slice(&frame) {
            Ok(message) => message,
            Err(_) => {
                let error = RpcError::new(
                    PARSE_ERROR,
                    "GRAFT-S-JSON-INVALID",
                    "The message is not JSON.",
                );
                send(
                    &server.out,
                    &json!({ "jsonrpc": "2.0", "id": null, "error": error.to_json() }),
                );
                continue;
            }
        };
        let Some(method) = message
            .get("method")
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            // A response to a request we never send, or garbage.
            if message.get("id").is_some()
                && message.get("result").is_none()
                && message.get("error").is_none()
            {
                let error = RpcError::new(
                    INVALID_REQUEST,
                    "GRAFT-S-REQUEST-INVALID",
                    "A request needs a method.",
                );
                send(
                    &server.out,
                    &json!({ "jsonrpc": "2.0", "id": message["id"], "error": error.to_json() }),
                );
            }
            continue;
        };
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        match message.get("id").cloned() {
            None => {
                if method == "exit" {
                    break Ok(());
                }
                server.handle_notification(&method, &params);
            }
            Some(id) => {
                if method == "shutdown" {
                    server.shutdown().await;
                    send(
                        &server.out,
                        &json!({ "jsonrpc": "2.0", "id": id, "result": null }),
                    );
                } else {
                    let cancel = server.register(&id);
                    tasks.spawn(Arc::clone(&server).serve_request(id, cancel, method, params));
                }
            }
        }
    };

    // The input ended: stop what runs, let the responses leave, and stop the writer.
    server.shutdown().await;
    while tasks.join_next().await.is_some() {}
    let _ = server.out.send(Vec::new());
    let _ = writer.await;
    result
}
