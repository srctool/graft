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
//!
//! Requests the sidecar sends to the host (answers come back as responses on the same stream):
//!
//! | Method | Params | Why |
//! |---|---|---|
//! | `fs.localPath` | `{ uri }` | a `croft://` root names a folder only the host can place (ADR-64) |
//! | `fs.watch` | `{ uri, recursive: true }` | `fs.changed` under that root (best effort); answers `{ watchId }` |
//! | `fs.unwatch` | `{ watchId }` | when the root is closed (best effort) |
//! | `events.publish` | `{ topic, payload }` | `srctool.graft.statusChanged` and `srctool.graft.snapshotChanged` (the answer is dropped) |
//!
//! Croft only lets a sprout publish topics that start with its id, so ours are `srctool.graft.*`.

/// The sprout's id: every topic it publishes starts with it (Croft's `events.publish` namespace rule).
pub const TOPIC_PREFIX: &str = "srctool.graft.";

/// The scheme of a root only the host can resolve.
/// The one status bar item Graft shows.
const BRANCH_ITEM: &str = "graft.branch";

const HOST_SCHEME: &str = "croft://";

/// How long the host has to answer a request of ours.
const HOST_TIMEOUT: Duration = Duration::from_secs(10);

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use graft_core::git::{CancelToken, GitRunner};
use graft_core::session::{Event, Session, SessionConfig, Sessions, Snapshot};
use graft_core::status::{read_status, StatusOptions};
use serde_json::{json, Value};
use tokio::io::{AsyncBufRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot};

use crate::contrib::{branch_item, change_count};
use crate::error::{RpcError, INVALID_REQUEST, PARSE_ERROR};
use crate::frame::{read_frame, write_frame};
use crate::methods::GraphData;
use crate::wire::{changed_path, percent_decode, root_to_path, snapshot_json};

/// Why the host did not answer a request of ours: its error code (`None` when it did not answer at all) and the
/// message it gave. The message never holds what we sent.
#[derive(Debug)]
pub(crate) struct HostFailure {
    pub code: Option<i64>,
    pub message: String,
}

/// What handlers know about the request they serve.
#[derive(Clone)]
pub struct Context {
    /// The request's method: the action's name in the operation log.
    pub method: String,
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

    /// Sends the host a request whose answer is not waited for (Croft's `events.publish` is one).
    pub fn notify_request(&self, method: &str, params: Value) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = format!("graft-ctx-{}", NEXT.fetch_add(1, Ordering::Relaxed));
        send(
            &self.out,
            &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }),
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
    /// The long operations running now (clones, fetch and pull all), by the view's operation id (`op:…`) and by Croft's job token (`job:…`).
    pub(crate) stoppable: Mutex<HashMap<String, CancelToken>>,
    /// `croft://` roots the host has placed, by the root as the client wrote it.
    roots: Mutex<HashMap<String, PathBuf>>,
    /// The same, the other way round, for the events.
    names: Arc<Mutex<HashMap<PathBuf, String>>>,
    /// Roots closed with `graft.close`, which a later call doesn't reopen.
    pub(crate) closed: Mutex<HashSet<String>>,
    /// The host's watch on each placed root, by the root, to stop it on close.
    watches: Mutex<HashMap<String, String>>,
    /// Requests to the host that wait for an answer, by id.
    host_pending: Mutex<HashMap<String, oneshot::Sender<Value>>>,
    host_next: AtomicU64,
    /// Changed files per placed `croft://` root, for the dock badge (the sum).
    counts: Mutex<HashMap<String, usize>>,
    /// The `croft://` root of the active project (the one of the selected tab): the only one the status item and the
    /// badge speak for. The first root opened is active until a view says otherwise (`graft.activate`).
    active: Mutex<Option<String>>,
    /// What the host's status bar and dock show now: whether the item is up and the badge's count. A change is sent
    /// only when it differs, so activating a project with nothing to show says nothing.
    bar: Mutex<(bool, usize)>,
    ui_next: AtomicU64,
    /// The hosting account: what is known of it this run (never the token's text in a message or a log).
    pub(crate) hosting: crate::hosting::Hosting,
    /// Where the profiles are; unset until [`Server::keep_profiles`], so a test never reaches the real home.
    pub(crate) profiles: std::sync::OnceLock<crate::profile::Store>,
    /// OpenSSH in the user's home, unset like `profiles`.
    pub(crate) ssh: std::sync::OnceLock<Arc<graft_core::ssh::Ssh>>,
    /// How often each open repository gets a local history snapshot; `None` (the default) takes none.
    pub(crate) history_interval: Mutex<Option<Duration>>,
    out: mpsc::UnboundedSender<Vec<u8>>,
    outbox: Mutex<Option<mpsc::UnboundedReceiver<Vec<u8>>>>,
}

impl Server {
    pub fn new(runner: GitRunner, config: SessionConfig) -> Arc<Self> {
        let (out, rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let events = out.clone();
        let names: Arc<Mutex<HashMap<PathBuf, String>>> = Arc::default();
        let named = Arc::clone(&names);
        // An event names its root the way the client did: a `croft://` root stays one, so a view can match it.
        let root_name = move |root: &PathBuf| -> String {
            named
                .lock()
                .unwrap()
                .get(root)
                .cloned()
                .unwrap_or_else(|| root.to_string_lossy().into_owned())
        };
        let published = AtomicU64::new(1);
        let sink: graft_core::session::EventSink = Arc::new(move |event| {
            let (topic, payload) = match event {
                Event::SnapshotChanged { root, snapshot } => {
                    let mut payload = snapshot_json(&snapshot);
                    payload["root"] = json!(root_name(&root));
                    ("snapshotChanged", payload)
                }
                Event::StatusChanged {
                    root,
                    status_version,
                } => (
                    "statusChanged",
                    json!({ "root": root_name(&root), "statusVersion": status_version }),
                ),
            };
            // `events.publish` is a request in Croft's API; its answer (null) is dropped on arrival.
            let id = format!("graft-pub-{}", published.fetch_add(1, Ordering::Relaxed));
            send(
                &events,
                &json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "events.publish",
                    "params": { "topic": format!("{TOPIC_PREFIX}{topic}"), "payload": payload },
                }),
            );
        });
        Arc::new_cyclic(|weak: &std::sync::Weak<Server>| {
            let weak = weak.clone();
            let runtime = tokio::runtime::Handle::try_current().ok();
            let sink: graft_core::session::EventSink = {
                let publish = sink;
                Arc::new(move |event: Event| {
                    publish(event.clone());
                    // Croft's own UI (the status item, the dock badge) follows the same events.
                    if let (Some(runtime), Some(server)) = (&runtime, weak.upgrade()) {
                        runtime.spawn(async move { server.contribute(event).await });
                    }
                })
            };
            Self {
                sessions: Sessions::new(runner, sink, config),
                history_interval: Mutex::new(None),
                graphs: Mutex::new(HashMap::new()),
                inflight: Mutex::new(HashMap::new()),
                stoppable: Mutex::default(),
                roots: Mutex::new(HashMap::new()),
                names,
                closed: Mutex::default(),
                watches: Mutex::new(HashMap::new()),
                host_pending: Mutex::new(HashMap::new()),
                host_next: AtomicU64::new(1),
                counts: Mutex::new(HashMap::new()),
                active: Mutex::new(None),
                bar: Mutex::new((false, 0)),
                ui_next: AtomicU64::new(1),
                hosting: crate::hosting::Hosting::default(),
                profiles: std::sync::OnceLock::new(),
                ssh: std::sync::OnceLock::new(),
                out,
                outbox: Mutex::new(Some(rx)),
            }
        })
    }

    /// Keeps the profiles in `dir`, with `global` as the user's git config. Set once.
    pub fn keep_profiles(&self, dir: PathBuf, global: PathBuf) {
        let _ = self.profiles.set(crate::profile::Store::new(dir, global));
    }

    /// The OpenSSH to set SSH up with. Set once.
    pub fn use_ssh(&self, ssh: graft_core::ssh::Ssh) {
        let _ = self.ssh.set(Arc::new(ssh));
    }

    /// The user's own places: profiles in `~/.config/graft`, `~/.gitconfig`, and `~/.ssh`.
    pub fn keep_at_home(&self) {
        if let Some(places) = graft_core::profile::Profiles::at_home() {
            self.keep_profiles(places.dir, places.global);
        }
        if let Some(ssh) = graft_core::profile::home().and_then(crate::ssh::at_home) {
            self.use_ssh(ssh);
        }
    }

    /// The projects open now, as a client named them (a `croft://` root stays one), in order.
    pub(crate) fn open_roots(&self) -> Vec<String> {
        let names = self.names.lock().unwrap();
        let mut roots: Vec<String> = self
            .sessions
            .all()
            .iter()
            .map(|s| {
                names
                    .get(s.root())
                    .cloned()
                    .unwrap_or_else(|| s.root().to_string_lossy().into_owned())
            })
            .collect();
        roots.sort();
        roots
    }

    /// A request to the host whose answer isn't waited for (`ui.*`): the host's reply is dropped on arrival.
    fn ui(&self, method: &str, params: Value) {
        let id = format!("graft-ui-{}", self.ui_next.fetch_add(1, Ordering::Relaxed));
        send(
            &self.out,
            &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }),
        );
    }

    fn is_active(&self, root: &str) -> bool {
        self.active.lock().unwrap().as_deref() == Some(root)
    }

    /// The status bar item: the active project's branch and its ahead and behind counts. There is one item, because
    /// the status bar speaks for the project the user is looking at.
    pub(crate) fn show_branch(&self, root: &str, snapshot: &Snapshot) {
        if !self.is_active(root) {
            return;
        }
        let (text, tooltip) = branch_item(snapshot);
        self.bar.lock().unwrap().0 = true;
        self.ui(
            "ui.statusItem",
            json!({ "id": BRANCH_ITEM, "text": text, "tooltip": tooltip }),
        );
    }

    fn hide_branch(&self) {
        if !std::mem::take(&mut self.bar.lock().unwrap().0) {
            return;
        }
        self.ui(
            "ui.statusItem",
            json!({ "id": BRANCH_ITEM, "hidden": true }),
        );
    }

    /// Counts the changed files of a placed root. Every open root is counted, so a switch of project has its number
    /// ready; only the active root's count is shown as the dock badge.
    pub(crate) async fn count_changes(self: &Arc<Self>, root: &str) {
        let Some(path) = self.roots.lock().unwrap().get(root).cloned() else {
            return;
        };
        let Some(session) = self.sessions.get(&path) else {
            return;
        };
        let counted = tokio::task::spawn_blocking(move || {
            session.read_with(&CancelToken::new(), |r| {
                read_status(
                    r.runner(),
                    r.cwd(),
                    StatusOptions::default(),
                    true,
                    r.cancel_token(),
                )
                .map(|tree| change_count(&tree))
            })
        })
        .await;
        // A repository that can't be read keeps the badge it had.
        let Ok(Ok(count)) = counted else {
            return;
        };
        // The root may have been closed while git ran.
        if !self.roots.lock().unwrap().contains_key(root) {
            return;
        }
        self.counts.lock().unwrap().insert(root.to_owned(), count);
        if self.is_active(root) {
            self.show_badge();
        }
    }

    /// The dock badge: the active project's changed files, or none.
    fn show_badge(&self) {
        let count = {
            let active = self.active.lock().unwrap();
            active
                .as_ref()
                .and_then(|root| self.counts.lock().unwrap().get(root).copied())
                .unwrap_or(0)
        };
        if std::mem::replace(&mut self.bar.lock().unwrap().1, count) == count {
            return;
        }
        self.ui(
            "ui.badge",
            if count == 0 {
                json!({})
            } else {
                json!({ "count": count })
            },
        );
    }

    /// Shows the active project's item and badge, or clears both when it has no repository open yet.
    fn show_active(&self) {
        let root = self.active.lock().unwrap().clone();
        let snapshot = root.as_ref().and_then(|root| {
            let path = self.roots.lock().unwrap().get(root).cloned()?;
            self.sessions.get(&path).map(|s| s.snapshot())
        });
        match (root, snapshot) {
            (Some(root), Some(snapshot)) => self.show_branch(&root, &snapshot),
            _ => self.hide_branch(),
        }
        self.show_badge();
    }

    /// `graft.activate`: the selected tab is another project. Only `croft://` roots have a place in Croft's UI.
    pub(crate) fn activate(&self, root: &str) {
        if !root.starts_with(HOST_SCHEME) {
            return;
        }
        *self.active.lock().unwrap() = Some(root.to_owned());
        self.show_active();
    }

    /// Takes a root's files off the badge, and its item off the status bar when it was the active one.
    pub(crate) fn hide_root(&self, root: &str) {
        if !root.starts_with(HOST_SCHEME) {
            return;
        }
        self.counts.lock().unwrap().remove(root);
        if self.is_active(root) {
            *self.active.lock().unwrap() = None;
            self.hide_branch();
            self.show_badge();
        }
    }

    /// Fills the status item and the badge for a root that has just been opened. With no active project yet, this
    /// root is it.
    pub(crate) async fn contribute_open(self: &Arc<Self>, root: &str, snapshot: &Snapshot) {
        {
            let mut active = self.active.lock().unwrap();
            if active.is_none() {
                *active = Some(root.to_owned());
            }
        }
        self.show_branch(root, snapshot);
        self.count_changes(root).await;
    }

    /// What a session event changes in Croft's UI. Only `croft://` roots have a place there.
    async fn contribute(self: Arc<Self>, event: Event) {
        let path = match &event {
            Event::SnapshotChanged { root, .. } | Event::StatusChanged { root, .. } => root.clone(),
        };
        let name = self.names.lock().unwrap().get(&path).cloned();
        let Some(name) = name.filter(|n| n.starts_with(HOST_SCHEME)) else {
            return;
        };
        match event {
            Event::SnapshotChanged { snapshot, .. } => self.show_branch(&name, &snapshot),
            Event::StatusChanged { .. } => self.count_changes(&name).await,
        }
    }

    /// The folder a root names, when it needs no question to the host: a `croft://` root must have been
    /// placed by `graft.open` first.
    pub(crate) fn path_of(&self, root: &str) -> Result<PathBuf, RpcError> {
        if root.starts_with(HOST_SCHEME) {
            return self
                .roots
                .lock()
                .unwrap()
                .get(root)
                .cloned()
                .ok_or_else(|| RpcError::not_open(root));
        }
        root_to_path(root)
    }

    /// Like [`Server::path_of`], but asks the host (`fs.localPath`) to place a `croft://` root it hasn't yet.
    pub(crate) async fn resolve_root(&self, root: &str) -> Result<PathBuf, RpcError> {
        if !root.starts_with(HOST_SCHEME) {
            return root_to_path(root);
        }
        if let Some(path) = self.roots.lock().unwrap().get(root) {
            return Ok(path.clone());
        }
        let answer = self
            .host_call("fs.localPath", json!({ "uri": root }))
            .await?;
        let path = answer
            .get("path")
            .and_then(Value::as_str)
            .filter(|p| !p.is_empty())
            .ok_or_else(|| unresolved(root, "the host's answer has no path"))?;
        let path = PathBuf::from(path);
        self.roots
            .lock()
            .unwrap()
            .insert(root.to_owned(), path.clone());
        self.names
            .lock()
            .unwrap()
            .insert(path.clone(), root.to_owned());
        Ok(path)
    }

    /// Forgets a placed root.
    pub(crate) fn forget_root(&self, root: &str) {
        if let Some(path) = self.roots.lock().unwrap().remove(root) {
            self.names.lock().unwrap().remove(&path);
        }
    }

    /// A request to the host: its result, or the error it answered with. Ends with an error if the host stays
    /// silent for [`HOST_TIMEOUT`] or the connection closes.
    pub(crate) async fn host_call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        self.host_request(method, params, HOST_TIMEOUT)
            .await
            .map_err(|failure| unresolved(method, &failure.message))
    }

    /// The same, but the host's error keeps its code, and the caller says how long it may take (an HTTP request
    /// may take longer than a folder lookup).
    pub(crate) async fn host_request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, HostFailure> {
        let id = format!("graft-{}", self.host_next.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = oneshot::channel();
        self.host_pending.lock().unwrap().insert(id.clone(), tx);
        send(
            &self.out,
            &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }),
        );
        let reply = tokio::time::timeout(timeout, rx).await;
        self.host_pending.lock().unwrap().remove(&id);
        let reply = match reply {
            Ok(Ok(reply)) => reply,
            _ => {
                return Err(HostFailure {
                    code: None,
                    message: "the host did not answer".to_owned(),
                })
            }
        };
        match reply.get("error") {
            Some(error) => Err(HostFailure {
                code: error.get("code").and_then(Value::as_i64),
                message: error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("the host refused")
                    .to_owned(),
            }),
            None => Ok(reply.get("result").cloned().unwrap_or(Value::Null)),
        }
    }

    /// Hands a response from the host to the call waiting for it.
    fn host_reply(&self, message: &Value) {
        if let Some(id) = message.get("id").and_then(Value::as_str) {
            if let Some(tx) = self.host_pending.lock().unwrap().remove(id) {
                let _ = tx.send(message.clone());
            }
        }
    }

    /// After a `croft://` root is open: ask the host to report changes under it (`fs.watch`, then `fs.changed`
    /// arrives as a notification). Best effort: a host that can't (or won't) leaves the views to
    /// `lifecycle.shown` and focus.
    pub(crate) async fn watch_root(&self, root: &str) {
        if self.watches.lock().unwrap().contains_key(root) {
            return;
        }
        let Ok(answer) = self
            .host_call("fs.watch", json!({ "uri": root, "recursive": true }))
            .await
        else {
            return;
        };
        if let Some(id) = answer.get("watchId").and_then(Value::as_str) {
            self.watches
                .lock()
                .unwrap()
                .insert(root.to_owned(), id.to_owned());
        }
    }

    /// Stops the host's watch on a root being closed (best effort).
    pub(crate) async fn unwatch_root(&self, root: &str) {
        let id = self.watches.lock().unwrap().remove(root);
        if let Some(id) = id {
            let _ = self.host_call("fs.unwatch", json!({ "watchId": id })).await;
        }
    }

    /// The folder path a changed path from the host names under `root`: a `croft://` URI inside the root, a
    /// `file://` URI or a path.
    fn changed_under(&self, root: &str, raw: &str) -> PathBuf {
        if raw.starts_with(HOST_SCHEME) {
            let base = self.roots.lock().unwrap().get(root).cloned();
            if let (Some(base), Some(rest)) = (base, raw.strip_prefix(root)) {
                return base.join(percent_decode(rest.trim_start_matches('/')));
            }
        }
        changed_path(raw)
    }

    pub(crate) fn session(&self, root: &str) -> Result<Arc<Session>, RpcError> {
        let path = self.path_of(root)?;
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
            // The user pressed Cancel on the job in Croft.
            "jobs.cancel" => {
                if let Some(token) = params.get("token").and_then(Value::as_str) {
                    self.stop_clone(&format!("job:{token}"));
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
                let root = params.get("root").and_then(Value::as_str).unwrap_or("");
                let paths: Vec<PathBuf> = params
                    .get("paths")
                    .and_then(Value::as_array)
                    .map(|list| {
                        list.iter()
                            .filter_map(Value::as_str)
                            .map(|raw| self.changed_under(root, raw))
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
            method: method.clone(),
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

fn unresolved(what: &str, why: &str) -> RpcError {
    RpcError::new(
        -32004,
        "GRAFT-S-ROOT-UNRESOLVED",
        "Graft could not get this folder from Croft.",
    )
    .with("detail", json!({ "request": what, "reason": why }))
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

    let history = server.history_interval().map(|interval| {
        let server = Arc::clone(&server);
        tokio::spawn(async move { server.keep_history(interval).await })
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
            // The host's answer to one of our requests, or garbage.
            if message.get("result").is_some() || message.get("error").is_some() {
                server.host_reply(&message);
            } else if message.get("id").is_some() {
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
    if let Some(history) = history {
        history.abort();
    }
    server.shutdown().await;
    while tasks.join_next().await.is_some() {}
    let _ = server.out.send(Vec::new());
    let _ = writer.await;
    result
}
