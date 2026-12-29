// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The sidecar over its real transport (framed JSON-RPC on an in-memory pipe), against real git in a
//! sandbox. Every request is validated against the parameters schema and every answer and event against the
//! result schema in `protocol/schema/s1.json`, so the schema, `methods.ts` and the sidecar stay one thing.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::time::Duration;

use base64::Engine as _;
use graft_core::session::SessionConfig;
use graft_core::testing::{Repo, Sandbox};
use graft_sidecar::frame::{read_frame, write_frame};
use graft_sidecar::{serve, Server, EVENTS, METHODS};
use serde_json::{json, Value};
use tokio::io::{BufReader, DuplexStream, ReadHalf, WriteHalf};

// ---------------------------------------------------------------- schema

fn schema() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol/schema/s1.json");
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn resolve<'a>(root: &'a Value, schema: &'a Value) -> &'a Value {
    match schema.get("$ref").and_then(Value::as_str) {
        Some(reference) => {
            let name = reference
                .strip_prefix("#/$defs/")
                .expect("a local $defs reference");
            &root["$defs"][name]
        }
        None => schema,
    }
}

fn type_matches(kind: &str, value: &Value) -> bool {
    match kind {
        "string" => value.is_string(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        other => panic!("schema type {other} is not supported by the test validator"),
    }
}

/// The subset of JSON Schema the protocol file uses: `$ref`, `type`, `enum`, `properties`, `required`,
/// `additionalProperties: false`, `items`, `oneOf`.
fn validate(root: &Value, schema: &Value, value: &Value, at: &str, errors: &mut Vec<String>) {
    let schema = resolve(root, schema);
    if let Some(options) = schema.get("oneOf").and_then(Value::as_array) {
        let matching = options
            .iter()
            .filter(|option| {
                let mut inner = Vec::new();
                validate(root, option, value, at, &mut inner);
                inner.is_empty()
            })
            .count();
        if matching != 1 {
            errors.push(format!("{at}: matches {matching} of the oneOf options"));
        }
        return;
    }
    if let Some(kind) = schema.get("type") {
        let kinds: Vec<&str> = match kind {
            Value::String(k) => vec![k.as_str()],
            Value::Array(list) => list.iter().filter_map(Value::as_str).collect(),
            _ => vec![],
        };
        if !kinds.iter().any(|k| type_matches(k, value)) {
            errors.push(format!("{at}: expected {kinds:?}, got {value}"));
            return;
        }
    }
    if let Some(allowed) = schema.get("enum").and_then(Value::as_array) {
        if !allowed.contains(value) {
            errors.push(format!("{at}: {value} is not one of {allowed:?}"));
        }
    }
    if let (Some(object), Some(properties)) = (
        value.as_object(),
        schema.get("properties").and_then(Value::as_object),
    ) {
        for required in schema
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let name = required.as_str().unwrap();
            if !object.contains_key(name) {
                errors.push(format!("{at}: missing {name}"));
            }
        }
        for (name, inner) in object {
            match properties.get(name) {
                Some(property) => validate(root, property, inner, &format!("{at}.{name}"), errors),
                None if schema.get("additionalProperties") == Some(&json!(false)) => {
                    errors.push(format!("{at}: unexpected property {name}"));
                }
                None => {}
            }
        }
    }
    if let (Some(list), Some(items)) = (value.as_array(), schema.get("items")) {
        for (i, item) in list.iter().enumerate() {
            validate(root, items, item, &format!("{at}[{i}]"), errors);
        }
    }
}

fn check(root: &Value, def: &str, value: &Value, what: &str) {
    let mut errors = Vec::new();
    validate(
        root,
        &json!({ "$ref": format!("#/$defs/{def}") }),
        value,
        what,
        &mut errors,
    );
    assert!(
        errors.is_empty(),
        "{what} does not match {def}:\n{}\nvalue: {value:#}",
        errors.join("\n")
    );
}

// ----------------------------------------------------------------- client

/// A fake GitHub answer: the needle, the status, the headers and the body.
type Route = (String, u16, Vec<(String, String)>, Value);

struct Client {
    schema: Value,
    write: WriteHalf<DuplexStream>,
    read: BufReader<ReadHalf<DuplexStream>>,
    next: i64,
    responses: HashMap<i64, Value>,
    notes: Vec<Value>,
    /// What the fake host answers to `fs.localPath`: a `croft://` URI and the folder it names.
    places: HashMap<String, String>,
    /// Every request the sidecar sent to the host, in order.
    host_calls: Vec<(String, Value)>,
    /// The fake host refuses `fs.localPath`.
    deny_places: bool,
    /// The fake host's keychain (`secrets.*`), by name.
    vault: HashMap<String, String>,
    /// The tokens the fake GitHub accepts, with the login each belongs to.
    github_tokens: HashMap<String, String>,
    /// Whether the fake host refuses `http.request` (Croft's user said no).
    deny_http: bool,
    /// What the fake GitHub answers besides `GET /user`: the first route whose needle is in the request's URL
    /// or body wins. A string body is sent as raw text, anything else as JSON.
    routes: Vec<Route>,
    /// Everything the sidecar sent that the host could show: answers, errors, notifications and the payload of
    /// every event it published. (Its requests to the keychain and to `http.request` are for the host's eyes only.)
    visible: Vec<String>,
}

impl Client {
    async fn start(sandbox: &Sandbox, config: SessionConfig) -> Self {
        Self::start_with(sandbox, config, None).await
    }

    /// `gh`: a program that stands for the GitHub CLI.
    async fn start_with(
        sandbox: &Sandbox,
        config: SessionConfig,
        gh: Option<std::path::PathBuf>,
    ) -> Self {
        let server = Server::new(sandbox.runner().clone(), config);
        Self::serving(server, gh)
    }

    fn serving(server: std::sync::Arc<Server>, gh: Option<std::path::PathBuf>) -> Self {
        // A test never runs the real GitHub CLI of whoever runs it.
        server.set_gh_program(gh.unwrap_or_else(|| "/nonexistent/gh".into()));
        let (client_io, server_io) = tokio::io::duplex(1 << 20);
        let (server_read, server_write) = tokio::io::split(server_io);
        tokio::spawn(serve(server, BufReader::new(server_read), server_write));
        let (client_read, write) = tokio::io::split(client_io);
        Self {
            schema: schema(),
            write,
            read: BufReader::new(client_read),
            next: 0,
            responses: HashMap::new(),
            notes: Vec::new(),
            places: HashMap::new(),
            host_calls: Vec::new(),
            deny_places: false,
            vault: HashMap::new(),
            github_tokens: HashMap::new(),
            deny_http: false,
            routes: Vec::new(),
            visible: Vec::new(),
        }
    }

    async fn raw(&mut self, message: &Value) {
        write_frame(&mut self.write, &serde_json::to_vec(message).unwrap())
            .await
            .unwrap();
    }

    /// Reads one message from the sidecar into `responses` or `notes`.
    async fn pump(&mut self) {
        let frame = tokio::time::timeout(Duration::from_secs(30), read_frame(&mut self.read))
            .await
            .expect("the sidecar answers within 30 s")
            .unwrap()
            .expect("the sidecar is still there");
        let message: Value = serde_json::from_slice(&frame).unwrap();
        // A request from the sidecar to the host: answer it as the host would. `events.publish` is one: its
        // topic and payload are then read by the tests as an event of that name.
        if let (Some(id), Some(method)) = (message.get("id").cloned(), message["method"].as_str()) {
            let method = method.to_owned();
            let params = message["params"].clone();
            let answer = match method.as_str() {
                "fs.localPath" if self.deny_places => {
                    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32000, "message": "denied" } })
                }
                "fs.localPath" => match self.places.get(params["uri"].as_str().unwrap()) {
                    Some(path) => json!({ "jsonrpc": "2.0", "id": id, "result": { "path": path } }),
                    None => {
                        json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32002, "message": "no such project" } })
                    }
                },
                "fs.watch" => json!({ "jsonrpc": "2.0", "id": id, "result": { "watchId": "w1" } }),
                "secrets.get" => {
                    let value = self.vault.get(params["name"].as_str().unwrap());
                    json!({ "jsonrpc": "2.0", "id": id, "result": { "value": value } })
                }
                "secrets.set" => {
                    self.vault.insert(
                        params["name"].as_str().unwrap().to_owned(),
                        params["value"].as_str().unwrap().to_owned(),
                    );
                    json!({ "jsonrpc": "2.0", "id": id, "result": null })
                }
                "secrets.delete" => {
                    self.vault.remove(params["name"].as_str().unwrap());
                    json!({ "jsonrpc": "2.0", "id": id, "result": null })
                }
                "http.request" if self.deny_http => {
                    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32000, "message": "not allowed" } })
                }
                "http.request" => {
                    let url = params["url"].as_str().unwrap().to_owned();
                    let sent_body = params["body"]["data"]
                        .as_str()
                        .map(|b| {
                            String::from_utf8(
                                base64::engine::general_purpose::STANDARD.decode(b).unwrap(),
                            )
                            .unwrap()
                        })
                        .unwrap_or_default();
                    let header = params["headers"]["Authorization"].as_str().unwrap_or("");
                    let login = header
                        .strip_prefix("Bearer ")
                        .and_then(|token| self.github_tokens.get(token));
                    let route = self.routes.iter().find(|(needle, ..)| {
                        url.contains(needle.as_str()) || sent_body.contains(needle.as_str())
                    });
                    let (status, headers, body) = if url.ends_with("/user") {
                        match login {
                            Some(login) => (
                                200,
                                vec![],
                                json!({ "login": login, "avatar_url": "https://avatars.example/u/1", "id": 1, "email": "private@example.com" }),
                            ),
                            None => (401, vec![], json!({ "message": "Bad credentials" })),
                        }
                    } else if login.is_none() {
                        (401, vec![], json!({ "message": "Bad credentials" }))
                    } else if let Some((_, status, headers, body)) = route {
                        (*status, headers.clone(), body.clone())
                    } else {
                        panic!("no fake GitHub route for {url} {sent_body}")
                    };
                    let text = match &body {
                        Value::String(raw) => raw.clone(),
                        other => other.to_string(),
                    };
                    let headers: serde_json::Map<String, Value> =
                        std::iter::once(("content-type".to_owned(), json!("application/json")))
                            .chain(headers.into_iter().map(|(k, v)| (k, json!(v))))
                            .collect();
                    json!({ "jsonrpc": "2.0", "id": id, "result": {
                        "status": status, "headers": headers,
                        "body": { "data": text, "encoding": "utf8" } } })
                }
                _ => json!({ "jsonrpc": "2.0", "id": id, "result": null }),
            };
            self.host_calls.push((method.clone(), params.clone()));
            if method == "events.publish" {
                self.visible.push(params.to_string());
            }
            self.raw(&answer).await;
            if method == "events.publish" {
                let topic = params["topic"].as_str().unwrap().to_owned();
                assert!(
                    topic.starts_with("srctool.graft."),
                    "Croft only lets a sprout publish topics that start with its id: {topic}"
                );
                let note =
                    json!({ "method": topic, "params": params["payload"].clone(), "wire": true });
                self.validate_note(&note);
                self.notes.push(note);
            }
            return;
        }
        self.visible.push(message.to_string());
        match message.get("id").and_then(Value::as_i64) {
            Some(id) if message.get("method").is_none() => {
                self.responses.insert(id, message);
            }
            _ => {
                self.validate_note(&message);
                self.notes.push(message);
            }
        }
    }

    fn validate_note(&self, note: &Value) {
        // A reply without an id (to a message that was not JSON) is not a notification.
        let Some(method) = note["method"].as_str() else {
            return;
        };
        let def = self.schema["x-events"][method]
            .as_str()
            .unwrap_or_else(|| panic!("{method} is not in x-events"));
        let params = &note["params"];
        let value = if method == "$/progress" {
            &params["value"]
        } else {
            params
        };
        check(&self.schema, def, value, method);
    }

    /// Sends a request, without waiting.
    async fn send(&mut self, method: &str, params: Value) -> i64 {
        if let Some(def) = self.schema["x-methods"][method]["params"].as_str() {
            check(&self.schema, def, &params, &format!("{method} params"));
        }
        self.send_unchecked(method, params).await
    }

    /// Sends a request whose parameters are not checked against the schema (to test bad ones).
    async fn send_unchecked(&mut self, method: &str, params: Value) -> i64 {
        self.next += 1;
        let id = self.next;
        self.raw(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
            .await;
        id
    }

    async fn wait(&mut self, id: i64) -> Result<Value, Value> {
        while !self.responses.contains_key(&id) {
            self.pump().await;
        }
        let message = self.responses.remove(&id).unwrap();
        match message.get("error") {
            Some(error) => {
                check(&self.schema, "ErrorData", &error["data"], "error.data");
                Err(error.clone())
            }
            None => Ok(message["result"].clone()),
        }
    }

    /// A call whose answer is validated against the method's result schema.
    async fn call(&mut self, method: &str, params: Value) -> Result<Value, Value> {
        let id = self.send(method, params).await;
        let answer = self.wait(id).await;
        if let (Ok(result), Some(def)) =
            (&answer, self.schema["x-methods"][method]["result"].as_str())
        {
            check(&self.schema, def, result, &format!("{method} result"));
        }
        answer
    }

    /// An answer that must be an error, for parameters the schema would refuse.
    async fn call_unchecked(&mut self, method: &str, params: Value) -> Value {
        let id = self.send_unchecked(method, params).await;
        match self.wait(id).await {
            Err(error) => error,
            Ok(result) => panic!("{method} should have failed, got {result:#}"),
        }
    }

    async fn ok(&mut self, method: &str, params: Value) -> Value {
        self.call(method, params)
            .await
            .unwrap_or_else(|e| panic!("{method} failed: {e:#}"))
    }

    async fn err(&mut self, method: &str, params: Value) -> Value {
        match self.call(method, params).await {
            Err(error) => error,
            Ok(result) => panic!("{method} should have failed, got {result:#}"),
        }
    }

    /// Waits for a notification that `wanted` accepts (looking at the ones already received first).
    async fn note(&mut self, wanted: impl Fn(&Value) -> bool) -> Value {
        loop {
            if let Some(i) = self.notes.iter().position(&wanted) {
                return self.notes.remove(i);
            }
            self.pump().await;
        }
    }

    /// Waits for a request to the host, sent after `from` of them, that `wanted` accepts; returns its parameters.
    async fn host_until(
        &mut self,
        from: usize,
        method: &str,
        wanted: impl Fn(&Value) -> bool,
    ) -> Value {
        loop {
            if let Some((_, params)) = self.host_calls[from..]
                .iter()
                .find(|(m, p)| m == method && wanted(p))
            {
                return params.clone();
            }
            self.pump().await;
        }
    }

    async fn open(&mut self, repo: &Repo<'_>) -> Value {
        self.ok(
            "graft.open",
            json!({ "root": repo.path().to_str().unwrap() }),
        )
        .await
    }
}

/// `file:///C:/Users/x/my%20repo` on Windows, `file:///tmp/my%20repo` elsewhere.
fn file_uri(path: &Path) -> String {
    let text = path
        .to_str()
        .unwrap()
        .replace('\\', "/")
        .replace(' ', "%20");
    if text.starts_with('/') {
        format!("file://{text}")
    } else {
        format!("file:///{text}")
    }
}

fn root(repo: &Repo<'_>) -> String {
    repo.path().to_str().unwrap().to_owned()
}

fn quick() -> SessionConfig {
    SessionConfig {
        status_debounce: Duration::from_millis(60),
        status_max_wait: Duration::from_millis(300),
    }
}

fn code(error: &Value) -> &str {
    error["data"]["code"].as_str().unwrap()
}

// ------------------------------------------------------- the contract files

#[test]
fn the_sidecar_the_schema_and_methods_ts_list_the_same_methods_and_events() {
    let schema = schema();
    let in_schema: BTreeSet<String> = schema["x-methods"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    let in_sidecar: BTreeSet<String> = METHODS.iter().map(|m| (*m).to_owned()).collect();
    assert_eq!(in_schema, in_sidecar, "schema x-methods against METHODS");

    let source = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol/methods.ts"),
    )
    .unwrap();
    let names = |section: &str| -> BTreeSet<String> {
        // Quoted names inside the `export const <section> = [ … ]` array.
        let start = source.find(&format!("export const {section} = [")).unwrap();
        let body = &source[start..source[start..].find("] as const").unwrap() + start];
        body.split('"')
            .skip(1)
            .step_by(2)
            .map(str::to_owned)
            .collect()
    };
    assert_eq!(names("METHODS"), in_sidecar, "methods.ts METHODS");
    let events: BTreeSet<String> = EVENTS.iter().map(|m| (*m).to_owned()).collect();
    assert_eq!(names("EVENTS"), events, "methods.ts EVENTS");
    let schema_events: BTreeSet<String> = schema["x-events"]
        .as_object()
        .unwrap()
        .keys()
        .filter(|k| k.starts_with("srctool.graft."))
        .cloned()
        .collect();
    assert_eq!(schema_events, events, "schema x-events");
    // Every method has an entry in the GraftMethods interface, with the parameter and result type names the
    // schema gives it (the three shared shapes keep the schema's names too).
    for (method, types) in schema["x-methods"].as_object().unwrap() {
        let entry = format!(
            "\"{method}\": {{ params: {}; result: {} }}",
            types["params"].as_str().unwrap(),
            types["result"].as_str().unwrap()
        );
        assert!(source.contains(&entry), "methods.ts lacks `{entry}`");
    }
}

// ---------------------------------------------------------------- tests

#[tokio::test]
async fn open_a_folder_that_is_not_a_repository_and_one_that_is() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let plain = sandbox.work_dir().join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let opened = client
        .ok("graft.open", json!({ "root": plain.to_str().unwrap() }))
        .await;
    assert_eq!(opened["isRepo"], false);
    assert_eq!(opened["snapshot"], Value::Null);
    assert!(opened["gitVersion"]
        .as_str()
        .unwrap()
        .starts_with("git version"));
    let error = client
        .err("graft.status", json!({ "root": plain.to_str().unwrap() }))
        .await;
    assert_eq!(
        (error["code"].as_i64(), code(&error)),
        (Some(-32002), "GRAFT-S-SESSION-NOTOPEN")
    );

    let repo = sandbox.repo("repo");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    let opened = client.open(&repo).await;
    assert_eq!(opened["isRepo"], true);
    assert_eq!(opened["snapshot"]["branch"], "main");
    assert_eq!(
        opened["snapshot"]["head"],
        repo.git(&["rev-parse", "HEAD"]).trim()
    );
    let snapshot = client
        .ok("graft.snapshot", json!({ "root": root(&repo) }))
        .await;
    assert_eq!(snapshot, opened["snapshot"]);
    client
        .ok("graft.close", json!({ "root": root(&repo) }))
        .await;
    client
        .err("graft.snapshot", json!({ "root": root(&repo) }))
        .await;
}

#[tokio::test]
async fn a_root_may_be_a_file_uri_with_percent_encoding() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("my repo");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    let uri = file_uri(repo.path());
    assert!(uri.contains("my%20repo"), "{uri}");
    let opened = client.ok("graft.open", json!({ "root": uri })).await;
    assert_eq!(opened["isRepo"], true);
    client.ok("graft.status", json!({ "root": uri })).await;
}

#[tokio::test]
async fn stage_by_file_hunk_and_line_unstage_and_commit() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("changes");
    let base: String = (1..=30).map(|i| format!("line {i}\n")).collect();
    repo.commit("init", |t| t.file("a.txt", &base));
    client.open(&repo).await;
    let r = root(&repo);

    // Two edits far apart (two hunks), a new file, and a delete.
    let edited = base
        .replace("line 2\n", "line two\n")
        .replace("line 28\n", "line twenty-eight\n");
    std::fs::write(repo.path().join("a.txt"), &edited).unwrap();
    std::fs::write(repo.path().join("new.txt"), "new\n").unwrap();
    let status = client.ok("graft.status", json!({ "root": r })).await;
    let files = status["groups"][0]["files"].as_array().unwrap();
    let kinds: BTreeSet<_> = files
        .iter()
        .map(|f| {
            (
                f["path"].as_str().unwrap(),
                f["worktree"].as_str(),
                f["untracked"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        kinds,
        BTreeSet::from([("a.txt", Some("modified"), false), ("new.txt", None, true)])
    );

    let diff = client
        .ok(
            "graft.diff",
            json!({ "root": r, "path": "a.txt", "side": "worktree" }),
        )
        .await;
    let hunks = diff["hunks"].as_array().unwrap();
    assert_eq!(hunks.len(), 2, "{diff:#}");
    assert!(hunks[0]["header"].as_str().unwrap().starts_with("@@ -"));

    // Stage the first hunk only; the index then holds one change.
    let first = hunks[0]["id"].as_str().unwrap();
    let staged = client
        .ok(
            "graft.stage",
            json!({ "root": r, "selection": [{ "path": "a.txt", "hunks": [first] }] }),
        )
        .await;
    let index_diff = client
        .ok(
            "graft.diff",
            json!({ "root": r, "path": "a.txt", "side": "index" }),
        )
        .await;
    assert_eq!(index_diff["hunks"].as_array().unwrap().len(), 1);
    assert!(repo.git(&["diff", "--cached"]).contains("+line two"));
    assert!(!repo.git(&["diff", "--cached"]).contains("twenty-eight"));
    assert!(staged["statusVersion"].as_u64().unwrap() >= 1);

    // Stage one line of the second hunk by id.
    let second = client
        .ok(
            "graft.diff",
            json!({ "root": r, "path": "a.txt", "side": "worktree" }),
        )
        .await;
    let added = second["hunks"][0]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["kind"] == "added")
        .unwrap();
    client
        .ok(
            "graft.stage",
            json!({ "root": r, "selection": [{ "path": "a.txt", "lines": [added["id"]] }] }),
        )
        .await;
    assert!(repo
        .git(&["diff", "--cached"])
        .contains("+line twenty-eight"));

    // Whole files: stage the new file, unstage everything of a.txt.
    client
        .ok(
            "graft.stage",
            json!({ "root": r, "selection": [{ "path": "new.txt" }] }),
        )
        .await;
    assert!(repo
        .git(&["diff", "--cached", "--name-only"])
        .contains("new.txt"));
    client
        .ok(
            "graft.unstage",
            json!({ "root": r, "selection": [{ "path": "a.txt" }] }),
        )
        .await;
    assert!(!repo
        .git(&["diff", "--cached", "--name-only"])
        .contains("a.txt"));

    // A selection from a diff that has changed since is refused, not applied wrongly.
    std::fs::write(
        repo.path().join("a.txt"),
        base.replace("line 2\n", "other\n"),
    )
    .unwrap();
    let stale = client
        .err(
            "graft.stage",
            json!({ "root": r, "selection": [{ "path": "a.txt", "hunks": [first] }] }),
        )
        .await;
    assert_eq!(code(&stale), "GIT-S-STAGE-STALE");
    assert_eq!(stale["code"], -32003);

    client
        .ok(
            "graft.stage",
            json!({ "root": r, "selection": [{ "path": "a.txt" }] }),
        )
        .await;
    let done = client
        .ok(
            "graft.commit",
            json!({ "root": r, "message": "Change things", "signoff": true }),
        )
        .await;
    assert_eq!(done["commit"], repo.git(&["rev-parse", "HEAD"]).trim());
    assert!(repo
        .git(&["log", "-1", "--format=%B"])
        .contains("Signed-off-by:"));
    let again = client
        .err("graft.commit", json!({ "root": r, "message": "Nothing" }))
        .await;
    assert_eq!(code(&again), "GIT-C-COMMIT-NOTHING");
    client
        .err(
            "graft.stage",
            json!({ "root": r, "selection": [{ "path": "../outside" }] }),
        )
        .await;
}

#[tokio::test]
async fn a_commit_guard_blocks_until_the_finding_is_allowed_and_never_shows_the_secret() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("guard");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    client.open(&repo).await;
    let r = root(&repo);
    // Built at run time from a prefix and filler, so no secret-shaped text is in the source.
    let token = format!("ghp_{}", "k".repeat(36));
    std::fs::write(repo.path().join("config.txt"), format!("token = {token}\n")).unwrap();
    client
        .ok(
            "graft.stage",
            json!({ "root": r, "selection": [{ "path": "config.txt" }] }),
        )
        .await;

    let checked = client.ok("graft.guardCheck", json!({ "root": r })).await;
    assert_eq!(checked["blocks"], true);
    let blocked = client
        .err(
            "graft.commit",
            json!({ "root": r, "message": "Add config" }),
        )
        .await;
    assert_eq!(
        (blocked["code"].as_i64(), code(&blocked)),
        (Some(-32010), "GIT-C-COMMIT-GUARD")
    );
    let finding = &blocked["data"]["findings"][0];
    assert_eq!(
        (finding["rule"].as_str(), finding["path"].as_str()),
        (Some("github-token"), Some("config.txt"))
    );
    assert!(
        !blocked.to_string().contains(&token),
        "the secret is in the error"
    );
    assert!(
        !checked.to_string().contains(&token),
        "the secret is in the guard result"
    );

    let fingerprint = finding["fingerprint"].as_str().unwrap();
    let done = client
        .ok(
            "graft.commit",
            json!({ "root": r, "message": "Add config", "allow": [fingerprint] }),
        )
        .await;
    assert_eq!(done["commit"], repo.git(&["rev-parse", "HEAD"]).trim());
}

#[cfg(unix)]
#[tokio::test]
async fn a_path_that_is_not_utf8_travels_as_base64_and_comes_back_the_same() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("latin1");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    // `caf\xe9.txt`: Latin-1, not UTF-8. It is only in the index and HEAD (macOS refuses such names on
    // disk), so the working tree lacks it and status lists it as deleted there.
    repo.commit("latin1", |t| t.raw_file(b"caf\xe9.txt", b"one\n"));
    client.open(&repo).await;
    let r = root(&repo);
    let status = client.ok("graft.status", json!({ "root": r })).await;
    let file = &status["groups"][0]["files"][0];
    assert_eq!(file["pathB64"], "Y2Fm6S50eHQ=");
    assert_eq!(file["path"], "caf\u{e9}.txt", "the readable stand-in");
    assert_eq!(file["worktree"], "deleted");

    let diff = client
        .ok(
            "graft.diff",
            json!({ "root": r, "pathB64": file["pathB64"], "side": "worktree" }),
        )
        .await;
    assert_eq!(diff["hunks"].as_array().unwrap().len(), 1);
    client
        .ok(
            "graft.stage",
            json!({ "root": r, "selection": [{ "pathB64": file["pathB64"] }] }),
        )
        .await;
    assert_eq!(
        repo.git_bytes(&["diff", "--cached", "--name-only", "-z"]),
        b"caf\xe9.txt\0"
    );
    let staged = client
        .ok(
            "graft.diff",
            json!({ "root": r, "pathB64": file["pathB64"], "side": "index" }),
        )
        .await;
    assert_eq!(staged["hunks"].as_array().unwrap().len(), 1);
    client
        .ok(
            "graft.unstage",
            json!({ "root": r, "selection": [{ "pathB64": file["pathB64"] }] }),
        )
        .await;
    assert!(repo
        .git_bytes(&["diff", "--cached", "--name-only", "-z"])
        .is_empty());
    // The stand-in is not the file: sending it back finds nothing.
    let none = client
        .ok(
            "graft.diff",
            json!({ "root": r, "path": "caf\u{e9}.txt", "side": "worktree" }),
        )
        .await;
    assert!(none["hunks"].as_array().unwrap().is_empty());
    let details = client
        .ok("graft.commit.details", json!({ "root": r, "hash": "HEAD" }))
        .await;
    assert_eq!(details["files"][0]["pathB64"], "Y2Fm6S50eHQ=");
}

#[tokio::test]
async fn writes_sent_together_all_succeed_and_events_follow() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("queue");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    client.open(&repo).await;
    let r = root(&repo);
    for i in 0..8 {
        std::fs::write(repo.path().join(format!("f{i}.txt")), format!("{i}\n")).unwrap();
    }
    // Eight stages in flight at once, then four unstages: git would fail on `index.lock` without the queue.
    // Requests in flight together run in no promised order, so an unstage is sent once its stage has answered.
    let mut ids = Vec::new();
    for i in 0..8 {
        ids.push(
            client
                .send(
                    "graft.stage",
                    json!({ "root": r, "selection": [{ "path": format!("f{i}.txt") }] }),
                )
                .await,
        );
    }
    for id in ids.drain(..) {
        client.wait(id).await.unwrap();
    }
    for i in 0..4 {
        ids.push(
            client
                .send(
                    "graft.unstage",
                    json!({ "root": r, "selection": [{ "path": format!("f{i}.txt") }] }),
                )
                .await,
        );
    }
    for id in ids {
        client.wait(id).await.unwrap();
    }
    let staged = repo.git(&["diff", "--cached", "--name-only"]);
    assert_eq!(
        staged.lines().collect::<Vec<_>>(),
        ["f4.txt", "f5.txt", "f6.txt", "f7.txt"]
    );

    let note = client
        .note(|n| n["method"] == "srctool.graft.statusChanged")
        .await;
    assert_eq!(note["params"]["root"], r);
    client
        .ok(
            "graft.commit",
            json!({ "root": r, "message": "Four files" }),
        )
        .await;
    let note = client
        .note(|n| n["method"] == "srctool.graft.snapshotChanged")
        .await;
    assert_eq!(
        note["params"]["head"],
        repo.git(&["rev-parse", "HEAD"]).trim()
    );
    assert_eq!(note["params"]["root"], r);
}

#[tokio::test]
async fn a_change_the_host_reports_becomes_a_status_event_and_a_ref_change_a_snapshot_event() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("events");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    client.open(&repo).await;
    let r = root(&repo);
    std::fs::write(repo.path().join("late.txt"), "l\n").unwrap();
    client.raw(&json!({ "jsonrpc": "2.0", "method": "fs.changed", "params": { "root": r, "paths": [repo.path().join("late.txt").to_str().unwrap()], "kind": "create" } })).await;
    let note = client
        .note(|n| n["method"] == "srctool.graft.statusChanged")
        .await;
    let first = note["params"]["statusVersion"].as_u64().unwrap();
    assert!(first >= 1);

    repo.git(&["branch", "topic"]);
    client.raw(&json!({ "jsonrpc": "2.0", "method": "fs.changed", "params": { "root": r, "paths": [repo.path().join(".git/refs/heads/topic").to_str().unwrap()] } })).await;
    let note = client
        .note(|n| n["method"] == "srctool.graft.snapshotChanged")
        .await;
    let refs = note["params"]["refsVersion"].as_u64().unwrap();

    repo.git(&["branch", "other"]);
    client
        .raw(&json!({ "jsonrpc": "2.0", "method": "lifecycle.shown", "params": {} }))
        .await;
    let note = client
        .note(|n| n["method"] == "srctool.graft.snapshotChanged")
        .await;
    assert!(note["params"]["refsVersion"].as_u64().unwrap() > refs);
}

#[cfg(unix)]
#[tokio::test]
async fn cancelling_a_queued_write_skips_it_and_the_running_one_finishes() {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("cancel");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    // A pre-commit hook that holds the write queue on a gate: it says it has started, then waits for the
    // test to release it, so nothing here depends on timing.
    let gate = sandbox.work_dir().join("gate");
    std::fs::create_dir_all(&gate).unwrap();
    let hook = repo.path().join(".git/hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(
        &hook,
        format!(
            "#!/bin/sh\ntouch '{g}/started'\ni=0\nwhile [ ! -e '{g}/release' ] && [ $i -lt 500 ]; do sleep 0.02; i=$((i+1)); done\n",
            g = gate.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    client.open(&repo).await;
    let r = root(&repo);
    std::fs::write(repo.path().join("one.txt"), "1\n").unwrap();
    std::fs::write(repo.path().join("two.txt"), "2\n").unwrap();
    client
        .ok(
            "graft.stage",
            json!({ "root": r, "selection": [{ "path": "one.txt" }] }),
        )
        .await;

    let slow = client
        .send("graft.commit", json!({ "root": r, "message": "Slow" }))
        .await;
    // The commit is running, and holds the queue, once its hook has started.
    for _ in 0..500 {
        if gate.join("started").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(gate.join("started").exists(), "the hook never started");
    let queued = client
        .send(
            "graft.stage",
            json!({ "root": r, "selection": [{ "path": "two.txt" }] }),
        )
        .await;
    client
        .raw(&json!({ "jsonrpc": "2.0", "method": "$/cancelRequest", "params": { "id": queued } }))
        .await;
    let error = client.wait(queued).await.unwrap_err();
    assert_eq!(
        (error["code"].as_i64(), code(&error)),
        (Some(-32001), "GRAFT-S-REQUEST-CANCELLED")
    );
    // Only now does the running commit go on.
    std::fs::write(gate.join("release"), "").unwrap();
    client.wait(slow).await.unwrap();
    assert!(!repo
        .git(&["diff", "--cached", "--name-only"])
        .contains("two.txt"));
}

#[tokio::test]
async fn fetch_pull_and_push_against_a_remote_with_branches_and_checkout() {
    let sandbox = Sandbox::new();
    let work = sandbox.work_dir();
    sandbox.git(
        &work,
        &[
            "init",
            "--bare",
            "--quiet",
            "--initial-branch=main",
            "origin.git",
        ],
    );
    let origin = work.join("origin.git");
    let a = sandbox.repo("a");
    a.git(&["remote", "add", "origin", origin.to_str().unwrap()]);
    a.commit("one", |t| t.file("one.txt", "1\n"));
    a.git(&["push", "--quiet", "-u", "origin", "main"]);
    sandbox.git(&work, &["clone", "--quiet", origin.to_str().unwrap(), "b"]);
    let b = work.join("b");

    let mut client = Client::start(&sandbox, quick()).await;
    client.open(&a).await;
    let r = root(&a);

    // Another clone pushes; fetch sees the ref move, pull fast-forwards.
    std::fs::write(b.join("two.txt"), "2\n").unwrap();
    sandbox.git(&b, &["add", "."]);
    sandbox.git(&b, &["commit", "--quiet", "-m", "two"]);
    sandbox.git(&b, &["push", "--quiet", "origin", "main"]);
    let fetched = client
        .ok("graft.fetch", json!({ "root": r, "progressToken": "t1" }))
        .await;
    // Newer git also creates `refs/remotes/origin/HEAD` on the first fetch.
    assert!(
        fetched["updated"]
            .as_array()
            .unwrap()
            .contains(&json!("refs/remotes/origin/main")),
        "{fetched}"
    );
    let snapshot = client.ok("graft.snapshot", json!({ "root": r })).await;
    assert_eq!(
        (snapshot["behind"].as_u64(), snapshot["ahead"].as_u64()),
        (Some(1), Some(0))
    );
    let pulled = client
        .ok("graft.pull", json!({ "root": r, "mode": "ffOnly" }))
        .await;
    assert_eq!(pulled["result"], "fastForward");
    assert_eq!(
        client.ok("graft.pull", json!({ "root": r })).await["result"],
        "upToDate"
    );
    assert!(a.path().join("two.txt").exists());

    // Local and remote diverge: ff-only refuses, push is rejected, merge conflicts or merges.
    a.commit("local", |t| t.file("local.txt", "l\n"));
    std::fs::write(b.join("remote.txt"), "r\n").unwrap();
    sandbox.git(&b, &["add", "."]);
    sandbox.git(&b, &["commit", "--quiet", "-m", "remote"]);
    sandbox.git(&b, &["push", "--quiet", "origin", "main"]);
    client.ok("graft.fetch", json!({ "root": r })).await;
    let refused = client
        .err("graft.pull", json!({ "root": r, "mode": "ffOnly" }))
        .await;
    assert_eq!(
        (refused["code"].as_i64(), code(&refused)),
        (Some(-32014), "GIT-R-PULL-NOFF")
    );
    let rejected = client.err("graft.push", json!({ "root": r })).await;
    assert_eq!(
        (rejected["code"].as_i64(), code(&rejected)),
        (Some(-32011), "GIT-R-PUSH-REJ")
    );
    assert_eq!(rejected["data"]["rejections"][0]["kind"], "nonFastForward");
    let merged = client
        .ok("graft.pull", json!({ "root": r, "mode": "merge" }))
        .await;
    assert_eq!(merged["result"], "merged");
    let pushed = client.ok("graft.push", json!({ "root": r })).await;
    assert_eq!(
        (pushed["pushed"].as_bool(), pushed["remote"].as_str()),
        (Some(true), Some("origin"))
    );

    // Branches, a new branch from HEAD, a remote branch, and a missing one.
    let created = client
        .ok(
            "graft.checkout",
            json!({ "root": r, "ref": "feature", "createFrom": "HEAD" }),
        )
        .await;
    assert_eq!(created["snapshot"]["branch"], "feature");
    let branches = client.ok("graft.branches", json!({ "root": r })).await;
    let names: Vec<_> = branches["local"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["feature", "main"]);
    assert_eq!(branches["remote"][0]["name"], "origin/main");
    assert_eq!(
        branches["recent"],
        json!([]),
        "no branch has been switched to yet"
    );
    let back = client
        .ok("graft.checkout", json!({ "root": r, "ref": "main" }))
        .await;
    assert_eq!(back["snapshot"]["branch"], "main");
    let branches = client.ok("graft.branches", json!({ "root": r })).await;
    assert_eq!(branches["recent"], json!(["feature"]));
    let missing = client
        .err("graft.checkout", json!({ "root": r, "ref": "nope" }))
        .await;
    assert_eq!(
        (missing["code"].as_i64(), code(&missing)),
        (Some(-32002), "GIT-R-REF-NOTFOUND")
    );
    let invalid = client
        .err(
            "graft.checkout",
            json!({ "root": r, "ref": "bad name", "createFrom": "HEAD" }),
        )
        .await;
    assert_eq!(code(&invalid), "GIT-R-REF-INVALID");
}

#[tokio::test]
async fn the_graph_is_served_in_windows_with_refs_and_the_details_of_a_commit() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("graph");
    repo.commit("root", |t| t.file("a.txt", "a\n"));
    repo.tag("v1", Some("release"));
    repo.branch("side", |r| {
        r.commit("on side", |t| t.file("s.txt", "s\n"));
    });
    repo.commit("on main", |t| t.file("m.txt", "m\n"));
    repo.merge("side");
    client.open(&repo).await;
    let r = root(&repo);

    let whole = client
        .ok("graft.graph", json!({ "root": r, "from": 0, "count": 100 }))
        .await;
    assert_eq!(whole["total"], 4);
    let rows = whole["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 4);
    assert_eq!(
        rows[0]["parents"].as_array().unwrap().len(),
        2,
        "the merge is first"
    );
    assert!(rows[0]["refs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l["name"] == "main" && l["current"] == true));
    let root_row = rows.iter().find(|row| row["subject"] == "root").unwrap();
    assert!(root_row["refs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l["name"] == "v1" && l["kind"] == "tag"));
    assert_eq!(rows[0]["author"]["type"], "person");

    // Windows are slices of the same layout.
    let middle = client
        .ok("graft.graph", json!({ "root": r, "from": 1, "count": 2 }))
        .await;
    assert_eq!(middle["rows"].as_array().unwrap().len(), 2);
    assert_eq!(middle["rows"][0], rows[1]);
    assert_eq!(middle["total"], 4);
    let past = client
        .ok("graft.graph", json!({ "root": r, "from": 10, "count": 5 }))
        .await;
    assert!(past["rows"].as_array().unwrap().is_empty());
    // A filter: only what `side` reaches.
    let solo = client
        .ok(
            "graft.graph",
            json!({ "root": r, "count": 10, "filter": { "refs": ["refs/heads/side"] } }),
        )
        .await;
    assert_eq!(solo["total"], 2);

    // A new commit changes the refs version, so the next window is read again.
    repo.commit("later", |t| t.file("l.txt", "l\n"));
    client
        .raw(&json!({ "jsonrpc": "2.0", "method": "lifecycle.shown", "params": { "root": r } }))
        .await;
    client
        .note(|n| n["method"] == "srctool.graft.snapshotChanged")
        .await;
    let after = client
        .ok("graft.graph", json!({ "root": r, "from": 0, "count": 1 }))
        .await;
    assert_eq!(after["total"], 5);
    assert_eq!(after["rows"][0]["subject"], "later");

    let hash = rows[1]["hash"].as_str().unwrap();
    let details = client
        .ok("graft.commit.details", json!({ "root": r, "hash": hash }))
        .await;
    assert_eq!(details["id"], hash);
    assert_eq!(details["author"]["name"], rows[1]["author"]["name"]);
    let bad = client
        .err(
            "graft.commit.details",
            json!({ "root": r, "hash": "--output=x" }),
        )
        .await;
    assert_eq!(bad["code"], -32602);
}

#[tokio::test]
async fn bad_requests_get_json_rpc_errors_and_secrets_are_redacted() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let unknown = client.err("graft.nope", json!({})).await;
    assert_eq!(unknown["code"], -32601);
    let id = client
        .send_unchecked("graft.status", json!({ "root": 5 }))
        .await;
    let invalid = client.wait(id).await.unwrap_err();
    assert_eq!(
        (invalid["code"].as_i64(), code(&invalid)),
        (Some(-32602), "GRAFT-S-PARAMS-INVALID")
    );
    let init = client
        .ok("initialize", json!({ "apiVersion": "0.1" }))
        .await;
    assert_eq!(init["capabilities"]["graft"], "s1");

    // Not JSON at all.
    write_frame(&mut client.write, b"{ nope").await.unwrap();
    client.pump().await;
    // pump stored it as a note (id null): find it.
    let parse = client.notes.iter().find(|n| n["error"]["code"] == -32700);
    assert!(parse.is_some(), "{:?}", client.notes);

    // Redaction of what git printed.
    let hidden = graft_sidecar::error::redact(
        "fatal: unable to access 'https://user:ghp_abcdefgh12345678@github.com/x/y.git/'",
    );
    assert!(
        !hidden.contains("ghp_") && !hidden.contains("user:"),
        "{hidden}"
    );
    assert!(hidden.contains("https://***@github.com"));

    // Shutdown stops the sessions and answers null.
    client
        .ok(
            "graft.open",
            json!({ "root": sandbox.work_dir().to_str().unwrap() }),
        )
        .await;
    let id = client.send("shutdown", Value::Null).await;
    assert_eq!(client.wait(id).await.unwrap(), Value::Null);
    client
        .raw(&json!({ "jsonrpc": "2.0", "method": "exit" }))
        .await;
}

// ------------------------------------------------------- croft:// roots, host events

const CROFT_ROOT: &str = "croft://local/p1/";

#[tokio::test]
async fn a_croft_root_is_placed_by_the_host_and_then_works_like_a_path() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("placed");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    std::fs::write(repo.path().join("new.txt"), "n\n").unwrap();
    client.places.insert(CROFT_ROOT.to_owned(), root(&repo));

    let opened = client.ok("graft.open", json!({ "root": CROFT_ROOT })).await;
    assert_eq!(opened["isRepo"], true);
    assert_eq!(opened["sessionId"], CROFT_ROOT);
    let asked: Vec<(&str, &Value)> = client
        .host_calls
        .iter()
        .map(|(m, p)| (m.as_str(), p))
        .collect();
    assert_eq!(asked[0], ("fs.localPath", &json!({ "uri": CROFT_ROOT })));
    assert!(asked.contains(&("fs.watch", &json!({ "uri": CROFT_ROOT, "recursive": true }))));

    let status = client
        .ok("graft.status", json!({ "root": CROFT_ROOT }))
        .await;
    let names = serde_json::to_string(&status).unwrap();
    assert!(names.contains("new.txt"), "{names}");

    // Opening again does not ask the host again for the folder.
    let before = client.host_calls.len();
    client.ok("graft.open", json!({ "root": CROFT_ROOT })).await;
    assert_eq!(
        client.host_calls[before..]
            .iter()
            .filter(|(m, _)| m == "fs.localPath")
            .count(),
        0
    );

    // Closing forgets the placement.
    client
        .ok("graft.close", json!({ "root": CROFT_ROOT }))
        .await;
    let error = client
        .err("graft.status", json!({ "root": CROFT_ROOT }))
        .await;
    assert_eq!(code(&error), "GRAFT-S-SESSION-NOTOPEN");
}

#[tokio::test]
async fn events_name_a_croft_root_the_way_the_client_did_and_leave_as_events_publish() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("named");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    client.places.insert(CROFT_ROOT.to_owned(), root(&repo));
    client.ok("graft.open", json!({ "root": CROFT_ROOT })).await;

    std::fs::write(repo.path().join("late.txt"), "l\n").unwrap();
    client.raw(&json!({ "jsonrpc": "2.0", "method": "fs.changed", "params": { "watchId": "w1", "root": CROFT_ROOT, "paths": [format!("{CROFT_ROOT}late.txt")], "kind": "created" } })).await;
    let note = client
        .note(|n| n["method"] == "srctool.graft.statusChanged")
        .await;
    assert_eq!(note["params"]["root"], CROFT_ROOT);
    assert_eq!(note["wire"], true, "it came as events.publish");

    repo.git(&["branch", "topic"]);
    client.raw(&json!({ "jsonrpc": "2.0", "method": "fs.changed", "params": { "watchId": "w1", "root": CROFT_ROOT, "paths": [format!("{CROFT_ROOT}.git/refs/heads/topic")], "kind": "created" } })).await;
    let note = client
        .note(|n| n["method"] == "srctool.graft.snapshotChanged")
        .await;
    assert_eq!(note["params"]["root"], CROFT_ROOT);
}

#[tokio::test]
async fn a_host_that_refuses_or_does_not_know_the_root_gives_a_clear_error() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    // Unknown to the host.
    let error = client
        .err("graft.open", json!({ "root": CROFT_ROOT }))
        .await;
    assert_eq!(
        (error["code"].as_i64(), code(&error)),
        (Some(-32004), "GRAFT-S-ROOT-UNRESOLVED")
    );
    // Refused (no fs.direct permission).
    client.deny_places = true;
    let error = client
        .err("graft.open", json!({ "root": CROFT_ROOT }))
        .await;
    assert_eq!(code(&error), "GRAFT-S-ROOT-UNRESOLVED");
    // Plain paths and file URIs never ask the host.
    let repo = sandbox.repo("plain");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    client.deny_places = false;
    client.open(&repo).await;
    client
        .ok("graft.open", json!({ "root": file_uri(repo.path()) }))
        .await;
    assert_eq!(
        client
            .host_calls
            .iter()
            .filter(|(m, _)| m == "fs.localPath")
            .count(),
        2,
        "only the two croft attempts asked"
    );
}

#[tokio::test]
async fn the_first_push_of_a_branch_names_it_so_the_upstream_can_be_set() {
    let sandbox = Sandbox::new();
    let work = sandbox.work_dir();
    sandbox.git(
        &work,
        &[
            "init",
            "--bare",
            "--quiet",
            "--initial-branch=main",
            "origin.git",
        ],
    );
    let origin = work.join("origin.git");
    let a = sandbox.repo("fresh");
    a.git(&["remote", "add", "origin", origin.to_str().unwrap()]);
    a.commit("one", |t| t.file("one.txt", "1\n"));
    a.git(&["push", "--quiet", "-u", "origin", "main"]);
    a.git(&["switch", "--quiet", "-c", "topic"]);
    a.commit("two", |t| t.file("two.txt", "2\n"));

    let mut client = Client::start(&sandbox, quick()).await;
    client.open(&a).await;
    let r = root(&a);
    let result = client
        .ok("graft.push", json!({ "root": r, "setUpstream": true }))
        .await;
    assert_eq!(result["pushed"], true);
    assert_eq!(a.git(&["config", "branch.topic.remote"]).trim(), "origin");
    assert!(sandbox
        .git(&origin, &["branch", "--list", "topic"])
        .contains("topic"));
}

// ------------------------------------------------------- Croft's UI and providers

const BRANCH_ITEM: &str = "graft.branch";

#[tokio::test]
async fn a_croft_root_gets_a_branch_item_and_a_badge_that_follow_the_repository_and_go_when_it_closes(
) {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("ui");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    std::fs::write(repo.path().join("one.txt"), "1\n").unwrap();
    std::fs::write(repo.path().join("two.txt"), "2\n").unwrap();
    client.places.insert(CROFT_ROOT.to_owned(), root(&repo));
    client.ok("graft.open", json!({ "root": CROFT_ROOT })).await;

    // Opened: the branch, and the two untracked files as the badge.
    let item = client
        .host_until(0, "ui.statusItem", |p| p["id"] == BRANCH_ITEM)
        .await;
    assert_eq!(item["text"], "main");
    assert!(item["tooltip"]
        .as_str()
        .unwrap()
        .starts_with("On branch main"));
    let badge = client.host_until(0, "ui.badge", |p| p["count"] == 2).await;
    assert_eq!(badge, json!({ "count": 2 }));

    // A new branch and a third file, as the host's watcher reports them.
    let mark = client.host_calls.len();
    repo.git(&["checkout", "-q", "-b", "topic"]);
    std::fs::write(repo.path().join("three.txt"), "3\n").unwrap();
    client.raw(&json!({ "jsonrpc": "2.0", "method": "fs.changed", "params": { "watchId": "w1", "root": CROFT_ROOT, "paths": [format!("{CROFT_ROOT}.git/HEAD"), format!("{CROFT_ROOT}three.txt")], "kind": "modified" } })).await;
    let item = client
        .host_until(mark, "ui.statusItem", |p| p["text"] == "topic")
        .await;
    assert_eq!(item["id"], BRANCH_ITEM);
    client
        .host_until(mark, "ui.badge", |p| p["count"] == 3)
        .await;

    // Closed: the item is hidden and the badge cleared.
    let mark = client.host_calls.len();
    client
        .ok("graft.close", json!({ "root": CROFT_ROOT }))
        .await;
    let item = client
        .host_until(mark, "ui.statusItem", |p| p["hidden"] == true)
        .await;
    assert_eq!(item["id"], BRANCH_ITEM);
    let badge = client
        .host_until(mark, "ui.badge", |p| p == &json!({}))
        .await;
    assert_eq!(badge, json!({}));
}

#[tokio::test]
async fn the_item_and_the_badge_speak_for_the_active_project_only() {
    const OTHER: &str = "croft://local/p2/";
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let one = sandbox.repo("active-one");
    one.commit("init", |t| t.file("a.txt", "a\n"));
    std::fs::write(one.path().join("x1.txt"), "1\n").unwrap();
    std::fs::write(one.path().join("x2.txt"), "2\n").unwrap();
    let two = sandbox.repo("active-two");
    two.commit("init", |t| t.file("b.txt", "b\n"));
    two.git(&["checkout", "-q", "-b", "other"]);
    std::fs::write(two.path().join("y1.txt"), "1\n").unwrap();
    client.places.insert(CROFT_ROOT.to_owned(), root(&one));
    client.places.insert(OTHER.to_owned(), root(&two));

    // The first root opened is active until a view says otherwise; a second one open adds nothing to the bar.
    client.ok("graft.open", json!({ "root": CROFT_ROOT })).await;
    client.host_until(0, "ui.badge", |p| p["count"] == 2).await;
    let mark = client.host_calls.len();
    client.ok("graft.open", json!({ "root": OTHER })).await;
    // Let the other project's count settle, then check it was not shown.
    tokio::time::sleep(Duration::from_millis(400)).await;
    let shown: Vec<_> = client.host_calls[mark..]
        .iter()
        .filter(|(m, p)| {
            (m == "ui.statusItem" && p["text"] == "other") || (m == "ui.badge" && p["count"] == 1)
        })
        .collect();
    assert!(shown.is_empty(), "{shown:?}");

    // The selected tab is the other project: its branch and its count replace them.
    let mark = client.host_calls.len();
    client.ok("graft.activate", json!({ "root": OTHER })).await;
    let item = client
        .host_until(mark, "ui.statusItem", |p| p["text"] == "other")
        .await;
    assert_eq!(item["id"], BRANCH_ITEM);
    client
        .host_until(mark, "ui.badge", |p| p["count"] == 1)
        .await;

    // A project Graft has not opened has nothing to show: the item goes and the badge clears.
    let mark = client.host_calls.len();
    client
        .ok("graft.activate", json!({ "root": "croft://local/p3/" }))
        .await;
    client
        .host_until(mark, "ui.statusItem", |p| p["hidden"] == true)
        .await;
    client
        .host_until(mark, "ui.badge", |p| p == &json!({}))
        .await;

    // Back to the first: its item and badge return.
    let mark = client.host_calls.len();
    client
        .ok("graft.activate", json!({ "root": CROFT_ROOT }))
        .await;
    client
        .host_until(mark, "ui.statusItem", |p| p["text"] == "main")
        .await;
    client
        .host_until(mark, "ui.badge", |p| p["count"] == 2)
        .await;

    // Closing the other, which is not active, changes nothing on screen.
    let mark = client.host_calls.len();
    client.ok("graft.close", json!({ "root": OTHER })).await;
    assert!(
        !client.host_calls[mark..]
            .iter()
            .any(|(m, _)| m == "ui.statusItem" || m == "ui.badge"),
        "{:?}",
        &client.host_calls[mark..]
    );
    // A root that isn't a croft:// one is ignored.
    client
        .ok("graft.activate", json!({ "root": root(&one) }))
        .await;
}

#[tokio::test]
async fn a_root_that_is_not_a_croft_root_adds_nothing_to_croft_s_ui() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("plain-ui");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    std::fs::write(repo.path().join("b.txt"), "b\n").unwrap();
    client.open(&repo).await;
    client
        .ok(
            "graft.close",
            json!({ "root": repo.path().to_str().unwrap() }),
        )
        .await;
    assert!(
        !client
            .host_calls
            .iter()
            .any(|(m, _)| m == "ui.statusItem" || m == "ui.badge"),
        "{:?}",
        client.host_calls
    );
}

#[tokio::test]
async fn the_scm_interface_answers_status_diff_and_branch_and_nothing_else() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("scm");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    std::fs::write(repo.path().join("a.txt"), "a\nb\n").unwrap();
    client.places.insert(CROFT_ROOT.to_owned(), root(&repo));
    client.ok("graft.open", json!({ "root": CROFT_ROOT })).await;

    let call = |method: &str, params: Value| json!({ "interface": "scm", "method": method, "params": params });
    let status = client
        .ok(
            "providers.call",
            call("status", json!({ "root": CROFT_ROOT })),
        )
        .await;
    check(&client.schema, "StatusResult", &status, "scm status");
    assert_eq!(status["groups"][0]["files"][0]["path"], "a.txt");
    let diff = client
        .ok(
            "providers.call",
            call(
                "diff",
                json!({ "root": CROFT_ROOT, "path": "a.txt", "side": "worktree" }),
            ),
        )
        .await;
    check(&client.schema, "DiffResult", &diff, "scm diff");
    assert_eq!(diff["hunks"].as_array().unwrap().len(), 1);
    let branch = client
        .ok(
            "providers.call",
            call("branch", json!({ "root": CROFT_ROOT })),
        )
        .await;
    assert_eq!(branch["branch"], "main");

    let other = client
        .err(
            "providers.call",
            json!({ "interface": "hosting", "method": "list", "params": {} }),
        )
        .await;
    assert_eq!(other["code"], -32601);
    let unknown = client
        .err(
            "providers.call",
            call("blame", json!({ "root": CROFT_ROOT })),
        )
        .await;
    assert_eq!(unknown["code"], -32601);
}

#[tokio::test]
async fn the_scm_interface_lists_worktrees_without_a_view_having_opened_the_root() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("trees");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    // One linked tree inside the main one, as `.worktree/` is, and one detached beside it.
    repo.git(&["worktree", "add", "-q", "-b", "feat/x", ".worktree/x"]);
    repo.git(&["worktree", "add", "-q", "--detach", ".worktree/y"]);
    client.places.insert(CROFT_ROOT.to_owned(), root(&repo));
    let inner = "croft://project/x";
    client.places.insert(
        inner.to_owned(),
        repo.path()
            .join(".worktree/x")
            .to_string_lossy()
            .into_owned(),
    );

    let call = |root: &str| json!({ "interface": "scm", "method": "worktrees", "params": { "root": root } });
    let answer = client.ok("providers.call", call(CROFT_ROOT)).await;
    check(&client.schema, "WorktreesResult", &answer, "scm worktrees");
    let trees = answer["worktrees"].as_array().unwrap();
    assert_eq!(trees.len(), 3);
    assert_eq!(trees[0]["branch"], "main");
    assert_eq!(trees[0]["main"], true);
    assert_eq!(trees[0]["current"], true);
    let linked = trees.iter().find(|t| t["branch"] == "feat/x").unwrap();
    assert_eq!(linked["current"], false);
    let detached = trees.iter().find(|t| t["detached"] == true).unwrap();
    assert_eq!(detached["branch"], Value::Null);
    assert_eq!(detached["head"], trees[0]["head"]);

    let from_inside = client.ok("providers.call", call(inner)).await;
    let current: Vec<&Value> = from_inside["worktrees"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["current"] == true)
        .collect();
    assert_eq!(current.len(), 1);
    assert_eq!(current[0]["branch"], "feat/x");

    // A bare path is not opened on a caller's say-so, even a repository's.
    let other = sandbox.repo("other");
    other.commit("init", |t| t.file("a.txt", "a\n"));
    let refused = client.err("providers.call", call(&root(&other))).await;
    assert_eq!(refused["data"]["code"], "GRAFT-S-SESSION-NOTOPEN");
}

#[tokio::test]
async fn local_history_snapshots_restores_and_backs_up_a_discard() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("history");
    repo.commit("init", |t| t.file("a.txt", "one\n"));
    let draft = repo.path().join("draft.txt");
    std::fs::write(&draft, "draft\n").unwrap();
    client.places.insert(CROFT_ROOT.to_owned(), root(&repo));
    client.ok("graft.open", json!({ "root": CROFT_ROOT })).await;

    let taken = client
        .ok(
            "graft.history.snapshot",
            json!({ "root": CROFT_ROOT, "label": "before the agent" }),
        )
        .await;
    check(&client.schema, "SnapshotNowResult", &taken, "snapshot");
    let id = taken["entry"]["id"].as_str().unwrap().to_owned();

    std::fs::remove_file(&draft).unwrap();
    client
        .ok(
            "graft.history.restore",
            json!({ "root": CROFT_ROOT, "id": id, "files": [{ "path": "draft.txt" }] }),
        )
        .await;
    assert_eq!(std::fs::read_to_string(&draft).unwrap(), "draft\n");

    std::fs::write(repo.path().join("a.txt"), "two\n").unwrap();
    client
        .ok(
            "graft.discard",
            json!({ "root": CROFT_ROOT, "files": [{ "path": "a.txt" }] }),
        )
        .await;
    assert_eq!(
        std::fs::read_to_string(repo.path().join("a.txt")).unwrap(),
        "one\n"
    );

    let list = client
        .ok("graft.history.list", json!({ "root": CROFT_ROOT }))
        .await;
    check(&client.schema, "HistoryListResult", &list, "history");
    assert_eq!(list["entries"][0]["trigger"], "before discard");
    assert_eq!(list["entries"].as_array().unwrap().len(), 3);
    // A snapshot is a commit, so the diff view's call shows what was in it.
    let diff = client
        .ok(
            "graft.diff",
            json!({ "root": CROFT_ROOT, "path": "a.txt", "side": { "commit": list["entries"][0]["id"] } }),
        )
        .await;
    check(&client.schema, "DiffResult", &diff, "diff of a snapshot");

    let nothing = client
        .err("graft.discard", json!({ "root": CROFT_ROOT, "files": [] }))
        .await;
    assert_eq!(nothing["code"], -32602);
}

#[tokio::test]
async fn a_profile_is_saved_written_to_the_git_config_and_pinned() {
    let sandbox = Sandbox::new();
    let server = Server::new(sandbox.runner().clone(), quick());
    let data = sandbox.work_dir().join("graft-config");
    server.keep_profiles(data.clone(), sandbox.global_config().to_owned());
    let mut client = Client::serving(server, None);
    let repo = sandbox.repo("profiled");
    repo.commit("init", |t| t.file("a.txt", "one\n"));
    client.places.insert(CROFT_ROOT.to_owned(), root(&repo));
    client.ok("graft.open", json!({ "root": CROFT_ROOT })).await;

    let profile = json!({
        "name": "Work",
        "userName": "Ada",
        "userEmail": "ada@acme.example",
        "rules": [{ "kind": "remote", "pattern": "github.com/acme/*" }],
    });
    let saved = client
        .ok(
            "graft.profile.save",
            json!({ "root": CROFT_ROOT, "profile": profile }),
        )
        .await;
    assert_eq!(saved["profiles"][0]["id"], "work");
    let before = saved["pending"]["before"].as_str().unwrap().to_owned();
    assert!(data.join("profiles/work/profile.gitconfig").exists());

    let stale = client
        .err(
            "graft.profile.apply",
            json!({ "root": CROFT_ROOT, "before": "other" }),
        )
        .await;
    assert_eq!(stale["data"]["code"], "GIT-R-PROFILE-CHANGED");
    let written = client
        .ok(
            "graft.profile.apply",
            json!({ "root": CROFT_ROOT, "before": before }),
        )
        .await;
    assert_eq!(written["pending"], Value::Null);

    let pinned = client
        .ok(
            "graft.profile.pin",
            json!({ "root": CROFT_ROOT, "id": "work" }),
        )
        .await;
    assert_eq!(pinned["identity"]["userEmail"], "ada@acme.example");
    assert_eq!(pinned["identity"]["pinned"], "work");
    let gone = client
        .ok(
            "graft.profile.delete",
            json!({ "root": CROFT_ROOT, "id": "work" }),
        )
        .await;
    assert_eq!(gone["identity"]["profile"], Value::Null);
}

#[tokio::test]
async fn snapshots_are_taken_on_their_own_and_before_a_checkout() {
    let sandbox = Sandbox::new();
    let server = Server::new(sandbox.runner().clone(), quick());
    // Long enough that only the first one can happen on its own.
    server.set_history_interval(Duration::from_secs(300));
    let mut client = Client::serving(server, None);
    let repo = sandbox.repo("periodic");
    repo.commit("init", |t| t.file("a.txt", "one\n"));
    repo.git(&["branch", "other"]);
    std::fs::write(repo.path().join("a.txt"), "two\n").unwrap();
    client.places.insert(CROFT_ROOT.to_owned(), root(&repo));
    client.ok("graft.open", json!({ "root": CROFT_ROOT })).await;

    let triggers = |list: &Value| -> Vec<String> {
        list["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["trigger"].as_str().unwrap().to_owned())
            .collect()
    };
    let mut seen = Vec::new();
    // Up to 15 s: a repository opened just after a look waits for the next, a thirtieth of the interval on.
    for _ in 0..300 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        let list = client
            .ok("graft.history.list", json!({ "root": CROFT_ROOT }))
            .await;
        seen = triggers(&list);
        if !seen.is_empty() {
            break;
        }
    }
    assert_eq!(seen, ["changes"]);

    std::fs::write(repo.path().join("a.txt"), "three\n").unwrap();
    client
        .ok(
            "graft.checkout",
            json!({ "root": CROFT_ROOT, "ref": "other" }),
        )
        .await;
    let list = client
        .ok("graft.history.list", json!({ "root": CROFT_ROOT }))
        .await;
    assert_eq!(triggers(&list), ["before checkout", "changes"]);
}

#[tokio::test]
async fn a_snapshot_lists_what_differs_from_the_folder_now() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("since");
    repo.commit("init", |t| {
        t.file("gone.txt", "one\n");
        t.file("kept.txt", "one\n");
    });
    client.places.insert(CROFT_ROOT.to_owned(), root(&repo));
    client.ok("graft.open", json!({ "root": CROFT_ROOT })).await;
    let taken = client
        .ok("graft.history.snapshot", json!({ "root": CROFT_ROOT }))
        .await;
    let id = taken["entry"]["id"].as_str().unwrap().to_owned();
    std::fs::remove_file(repo.path().join("gone.txt")).unwrap();
    std::fs::write(repo.path().join("kept.txt"), "two\n").unwrap();
    std::fs::write(repo.path().join("new.txt"), "new\n").unwrap();

    let listed = client
        .ok(
            "graft.history.files",
            json!({ "root": CROFT_ROOT, "id": id }),
        )
        .await;
    assert_eq!(
        listed["files"],
        json!([
            { "change": "deleted", "path": "gone.txt" },
            { "change": "modified", "path": "kept.txt" },
            { "change": "added", "path": "new.txt" },
        ])
    );
}

#[tokio::test]
async fn a_restarted_sidecar_reopens_the_root_a_view_asks_about() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("restarted");
    repo.commit("init", |t| t.file("a.txt", "one\n"));
    client.places.insert(CROFT_ROOT.to_owned(), root(&repo));
    let head = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();

    // No `graft.open`: what a view's call meets after the host started the sidecar again.
    let details = client
        .ok(
            "graft.commit.details",
            json!({ "root": CROFT_ROOT, "hash": head }),
        )
        .await;
    assert_eq!(details["id"], json!(head), "{details}");
}

#[tokio::test]
async fn an_error_keeps_its_code_where_detail_must_be_text() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let plain = sandbox.home().join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    client
        .places
        .insert(CROFT_ROOT.to_owned(), plain.to_string_lossy().into_owned());
    let error = client
        .err("graft.status", json!({ "root": CROFT_ROOT }))
        .await;
    assert_eq!(error["data"]["code"], "GRAFT-S-SESSION-NOTOPEN", "{error}");
    assert!(error["data"]["detail"].is_string(), "{error}");
}

#[tokio::test]
async fn changelists_group_changes_and_commit_one_list_after_the_guard() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("lists");
    repo.commit("init", |t| t.file("a.txt", "one\n"));
    std::fs::write(repo.path().join("a.txt"), "two\n").unwrap();
    std::fs::write(repo.path().join("later.txt"), "later\n").unwrap();
    client.places.insert(CROFT_ROOT.to_owned(), root(&repo));
    client.ok("graft.open", json!({ "root": CROFT_ROOT })).await;

    let off = client
        .ok("graft.changelists.get", json!({ "root": CROFT_ROOT }))
        .await;
    assert_eq!(off["enabled"], false);
    assert!(!repo.path().join(".git/graft/changelists.json").exists());

    let on = client
        .ok(
            "graft.changelists.setMode",
            json!({ "root": CROFT_ROOT, "enabled": true }),
        )
        .await;
    check(&client.schema, "Changelists", &on, "lists");
    assert_eq!(
        on["lists"][0]["files"],
        json!([{ "path": "a.txt" }, { "path": "later.txt" }])
    );

    let made = client
        .ok(
            "graft.changelists.create",
            json!({ "root": CROFT_ROOT, "name": "Keys" }),
        )
        .await;
    let id = made["lists"][1]["id"].as_u64().unwrap();
    let taken = client
        .err(
            "graft.changelists.create",
            json!({ "root": CROFT_ROOT, "name": "keys" }),
        )
        .await;
    assert_eq!(taken["data"]["code"], "GIT-R-CHANGELIST-NAME");
    client
        .ok(
            "graft.changelists.activate",
            json!({ "root": CROFT_ROOT, "id": id }),
        )
        .await;
    let secret = format!("-----BEGIN RSA {} KEY-----\nabc\n", "PRIVATE");
    std::fs::write(repo.path().join("key.pem"), secret).unwrap();
    let blocked = client
        .err(
            "graft.changelists.commit",
            json!({ "root": CROFT_ROOT, "id": id, "message": "keys" }),
        )
        .await;
    assert_eq!(blocked["data"]["code"], "GIT-C-COMMIT-GUARD", "{blocked}");

    // The other list commits on its own.
    let done = client
        .ok(
            "graft.changelists.commit",
            json!({ "root": CROFT_ROOT, "id": 0, "message": "change a", "files": [{ "path": "a.txt" }] }),
        )
        .await;
    check(&client.schema, "CommitResult", &done, "commit");
    assert_eq!(
        repo.git(&["show", "--name-only", "--format=%s", "HEAD"]),
        "change a\n\na.txt\n"
    );
    assert_eq!(
        repo.git(&["status", "--porcelain"]),
        "?? key.pem\n?? later.txt\n"
    );

    let back = client
        .ok(
            "graft.changelists.setMode",
            json!({ "root": CROFT_ROOT, "enabled": false, "stageActive": true }),
        )
        .await;
    assert_eq!(back["enabled"], false);
    assert_eq!(
        repo.git(&["status", "--porcelain"]),
        "A  key.pem\n?? later.txt\n"
    );
}

#[tokio::test]
async fn the_history_is_searched_and_followed_along_first_parents() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("search");
    repo.commit("start", |t| t.file("a.txt", "one\n"));
    repo.git(&["checkout", "-q", "-b", "side"]);
    repo.commit("add the Needle", |t| t.file("docs/needle.md", "haystack\n"));
    repo.git(&["checkout", "-q", "main"]);
    repo.commit("on main", |t| t.file("a.txt", "two\n"));
    repo.git(&["merge", "-q", "--no-ff", "-m", "merge side", "side"]);
    client.places.insert(CROFT_ROOT.to_owned(), root(&repo));
    client.ok("graft.open", json!({ "root": CROFT_ROOT })).await;

    let graph = |filter: Value| json!({ "root": CROFT_ROOT, "count": 50, "filter": filter });
    let all = client.ok("graft.graph", graph(json!({}))).await;
    assert_eq!(all["total"], 4);
    let straight = client
        .ok(
            "graft.graph",
            graph(json!({ "refs": ["HEAD"], "firstParent": true })),
        )
        .await;
    assert_eq!(straight["total"], 3);
    assert!(
        straight["rows"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["width"] == 1),
        "no lane waits for a commit that is not listed: {straight}"
    );

    for (kind, query) in [
        ("message", "needle"),
        ("path", "NEEDLE"),
        ("content", "haystack"),
    ] {
        let found = client
            .ok(
                "graft.graph.find",
                json!({ "root": CROFT_ROOT, "kind": kind, "query": query }),
            )
            .await;
        check(&client.schema, "GraphFindResult", &found, kind);
        let at = found["indices"][0].as_u64().expect(kind) as usize;
        assert!(
            found["indices"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| all["rows"][i.as_u64().unwrap() as usize]["subject"] == "add the Needle"),
            "{kind} at {at}: {found}"
        );
    }
    let hash = all["rows"][0]["hash"].as_str().unwrap()[..8].to_owned();
    let by_hash = client
        .ok(
            "graft.graph.find",
            json!({ "root": CROFT_ROOT, "kind": "hash", "query": hash }),
        )
        .await;
    assert_eq!(by_hash["indices"], json!([0]));
    // Text that looks like an option is searched for, not obeyed.
    let odd = client
        .ok(
            "graft.graph.find",
            json!({ "root": CROFT_ROOT, "kind": "message", "query": "--all" }),
        )
        .await;
    assert_eq!(odd["total"], 0);
}

#[tokio::test]
async fn the_reflog_lists_moves_and_puts_a_branch_back() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("reflog");
    repo.commit("one", |t| t.file("a.txt", "1\n"));
    repo.commit("two", |t| t.file("a.txt", "2\n"));
    let two = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
    repo.git(&["reset", "-q", "--hard", "HEAD~1"]);
    client.open(&repo).await;
    let r = root(&repo);

    let list = client
        .ok(
            "graft.reflog.list",
            json!({ "root": r, "ref": "refs/heads/main", "count": 2 }),
        )
        .await;
    check(&client.schema, "ReflogListResult", &list, "list");
    assert_eq!(list["total"], 3);
    assert_eq!(list["entries"].as_array().unwrap().len(), 2);
    assert_eq!(list["entries"][0]["old"], two.as_str());

    client
        .ok(
            "graft.reflog.restore",
            json!({ "root": r, "branch": "main", "commit": two }),
        )
        .await;
    assert_eq!(repo.git(&["rev-parse", "main"]).trim(), two);
    client
        .ok(
            "graft.reflog.branch",
            json!({ "root": r, "name": "kept", "commit": two }),
        )
        .await;
    assert_eq!(repo.git(&["rev-parse", "kept"]).trim(), two);
    assert_eq!(repo.git(&["branch", "--show-current"]).trim(), "main");
    client
        .ok(
            "graft.reflog.checkout",
            json!({ "root": r, "commit": "kept~1" }),
        )
        .await;
    assert_eq!(repo.git(&["branch", "--show-current"]).trim(), "");

    repo.git(&["branch", "-q", "-f", "kept", "kept~1"]);
    client.ok("graft.activate", json!({ "root": r })).await;
    let moved = client
        .ok("graft.reflog.rewrites", json!({ "root": r }))
        .await;
    check(&client.schema, "ReflogRewritesResult", &moved, "rewrites");
    client
        .ok(
            "graft.reflog.dismiss",
            json!({ "root": r, "branch": "kept" }),
        )
        .await;

    let lost = client.ok("graft.reflog.lost", json!({ "root": r })).await;
    check(&client.schema, "ReflogLostResult", &lost, "lost");
    assert_eq!(lost["commits"], json!([]));
    let odd = client
        .call(
            "graft.reflog.list",
            json!({ "root": r, "ref": "--all", "count": 1 }),
        )
        .await;
    assert!(odd.is_err(), "{odd:?}");
}

#[tokio::test]
async fn two_branches_are_compared_and_one_file_patched() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("compare");
    repo.commit("start", |t| t.file("a.txt", "one\n"));
    repo.git(&["switch", "-q", "-c", "feature"]);
    repo.commit("add b", |t| t.file("b.txt", "bee\n"));
    repo.git(&["switch", "-q", "main"]);
    client.open(&repo).await;
    let r = root(&repo);

    let found = client
        .ok(
            "graft.compare",
            json!({ "root": r, "base": "main", "target": "feature" }),
        )
        .await;
    check(&client.schema, "CompareResult", &found, "compare");
    assert_eq!(
        (found["ahead"].as_u64(), found["behind"].as_u64()),
        (Some(1), Some(0))
    );
    assert_eq!(found["files"][0]["path"], "b.txt");
    assert_eq!(found["conflicts"], json!([]));
    let patch = client
        .ok(
            "graft.compare.patch",
            json!({ "root": r, "base": "main", "target": "feature", "file": { "path": "b.txt" } }),
        )
        .await;
    check(&client.schema, "ComparePatchResult", &patch, "patch");
    assert!(patch["patch"].as_str().unwrap().contains("+bee"));
    let odd = client
        .call(
            "graft.compare",
            json!({ "root": r, "base": "main", "target": "--all" }),
        )
        .await;
    assert!(odd.is_err(), "{odd:?}");
}

#[tokio::test]
async fn a_pattern_is_ignored_and_a_clean_keeps_a_copy() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("ignore");
    repo.commit("start", |t| t.file("a.txt", "one\n"));
    std::fs::write(repo.path().join("x.log"), "x\n").unwrap();
    std::fs::write(repo.path().join("draft.txt"), "draft\n").unwrap();
    client.open(&repo).await;
    let r = root(&repo);

    let preview = client
        .ok(
            "graft.ignore.preview",
            json!({ "root": r, "pattern": "*.log" }),
        )
        .await;
    check(&client.schema, "IgnorePreviewResult", &preview, "preview");
    assert_eq!(preview["total"], 1);
    client
        .ok(
            "graft.ignore.add",
            json!({ "root": r, "pattern": "*.log", "target": "exclude" }),
        )
        .await;
    let why = client
        .ok(
            "graft.ignore.why",
            json!({ "root": r, "file": { "path": "x.log" } }),
        )
        .await;
    check(&client.schema, "IgnoreWhyResult", &why, "why");
    assert_eq!(why["reason"]["pattern"], "*.log");

    let list = client
        .ok("graft.clean.list", json!({ "root": r, "ignored": "no" }))
        .await;
    check(&client.schema, "CleanListResult", &list, "list");
    assert_eq!(list["entries"][0]["path"], "draft.txt");
    client
        .ok(
            "graft.clean.run",
            json!({ "root": r, "ignored": "no", "files": [{ "path": "draft.txt" }] }),
        )
        .await;
    assert!(!repo.path().join("draft.txt").exists());
    assert!(repo.path().join("x.log").exists());
    let history = client.ok("graft.history.list", json!({ "root": r })).await;
    assert_eq!(history["entries"][0]["trigger"], "before clean");

    client
        .ok(
            "graft.ignore.untrack",
            json!({ "root": r, "file": { "path": "a.txt" } }),
        )
        .await;
    assert_eq!(repo.git(&["ls-files", "a.txt"]), "");
    assert!(repo.path().join("a.txt").exists());
}

#[tokio::test]
async fn a_commit_and_a_switch_are_undone_and_redone() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("undo");
    repo.commit("start", |t| t.file("a.txt", "one\n"));
    repo.git(&["branch", "other"]);
    client.open(&repo).await;
    let r = root(&repo);
    let head = || repo.git(&["rev-parse", "HEAD"]);
    let branch = || repo.git(&["branch", "--show-current"]).trim().to_owned();
    let start = head();

    std::fs::write(repo.path().join("a.txt"), "two\n").unwrap();
    client
        .ok(
            "graft.stage",
            json!({ "root": r, "selection": [{ "path": "a.txt" }] }),
        )
        .await;
    client
        .ok("graft.commit", json!({ "root": r, "message": "second" }))
        .await;
    let second = head();
    client
        .ok("graft.checkout", json!({ "root": r, "ref": "other" }))
        .await;

    let log = client
        .ok("graft.oplog.list", json!({ "root": r, "limit": 10 }))
        .await;
    check(&client.schema, "OpLogListResult", &log, "log");
    assert_eq!(log["undo"]["action"], "graft.checkout");
    assert_eq!(log["redo"], Value::Null);

    let undone = client.ok("graft.undo", json!({ "root": r })).await;
    check(&client.schema, "UndoResult", &undone, "undo");
    assert_eq!(branch(), "main");
    client.ok("graft.undo", json!({ "root": r })).await;
    assert_eq!(head(), start);
    assert_eq!(
        repo.git(&["diff", "--cached", "--name-only"]).trim(),
        "a.txt"
    );

    client.ok("graft.redo", json!({ "root": r })).await;
    assert_eq!(head(), second);
    assert_eq!(repo.git(&["status", "--porcelain"]), "");
    client.ok("graft.redo", json!({ "root": r })).await;
    assert_eq!(branch(), "other");

    // Moved from outside: nothing is touched.
    client.ok("graft.undo", json!({ "root": r })).await;
    repo.git(&["commit", "-q", "--allow-empty", "-m", "outside"]);
    let outside = head();
    assert!(client
        .call("graft.undo", json!({ "root": r }))
        .await
        .is_err());
    assert_eq!(head(), outside);
}

// ------------------------------------------------------------- bisect

#[tokio::test]
async fn a_bisect_is_started_marked_and_ended_and_leaves_nothing_to_undo() {
    let sandbox = Sandbox::new();
    let mut c = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("bisected");
    for n in 1..=4 {
        repo.commit(&format!("change {n}"), |t| {
            t.file("a.txt", format!("{n}\n"))
        });
    }
    c.open(&repo).await;
    let at = root(&repo);
    let head = repo.git(&["rev-parse", "HEAD"]);
    let good = repo.git(&["rev-parse", "HEAD~3"]).trim().to_owned();

    let started = c
        .ok(
            "graft.bisect.start",
            json!({ "root": at, "bad": "HEAD", "good": good }),
        )
        .await;
    check(&c.schema, "BisectState", &started, "a started bisect");
    assert_eq!(started["bisect"]["temporary"], true);
    assert_eq!(started["bisect"]["range"].as_array().unwrap().len(), 3);
    let marked = c
        .ok("graft.bisect.mark", json!({ "root": at, "mark": "bad" }))
        .await;
    let ended = c.ok("graft.bisect.reset", json!({ "root": at })).await;
    assert!(ended["bisect"].is_null(), "{marked:#} {ended:#}");
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
    let log = c
        .ok("graft.oplog.list", json!({ "root": at, "limit": 20 }))
        .await;
    assert!(!log.to_string().contains("graft.bisect"), "{log:#}");
    let idle = c
        .err("graft.bisect.mark", json!({ "root": at, "mark": "good" }))
        .await;
    assert_eq!(idle["data"]["code"], "GIT-R-BISECT-IDLE");
}

// ------------------------------------------------------------- patches

#[tokio::test]
async fn a_patch_is_made_saved_previewed_applied_shelved_and_fetched_only_from_github() {
    let sandbox = Sandbox::new();
    let mut c = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("patched");
    repo.commit("init", |t| t.file("a.txt", "one\n"));
    c.open(&repo).await;
    let at = root(&repo);
    std::fs::write(repo.path().join("a.txt"), "one\ntwo\n").unwrap();

    let saved = c
        .ok(
            "graft.patch.create",
            json!({ "root": at, "from": "changes", "save": true }),
        )
        .await;
    check(&c.schema, "PatchMade", &saved, "a saved patch");
    assert_eq!(saved["file"], "changes.patch");
    let text = std::fs::read_to_string(repo.path().join("changes.patch")).unwrap();
    std::fs::remove_file(repo.path().join("changes.patch")).unwrap();
    repo.git(&["checkout", "-q", "a.txt"]);

    let preview = c
        .ok("graft.patch.preview", json!({ "root": at, "patch": text }))
        .await;
    check(&c.schema, "PatchPreview", &preview, "a preview");
    assert_eq!(
        (preview["kind"].as_str(), preview["clean"].as_bool()),
        (Some("diff"), Some(true))
    );
    assert_eq!(preview["files"][0]["added"], 1);

    let shelved = c
        .ok(
            "graft.patch.apply",
            json!({ "root": at, "patch": text, "as": "shelf", "name": "from a patch" }),
        )
        .await;
    assert_eq!(shelved["result"], "done");
    assert_eq!(repo.git(&["status", "--porcelain"]), "");
    let shelves = c.ok("graft.shelf.list", json!({ "root": at })).await;
    assert_eq!(shelves["shelves"][0]["name"], "from a patch");

    c.ok(
        "graft.patch.apply",
        json!({ "root": at, "patch": text, "as": "worktree" }),
    )
    .await;
    assert_eq!(
        std::fs::read_to_string(repo.path().join("a.txt")).unwrap(),
        "one\ntwo\n"
    );

    for url in [
        "https://example.com/o/r/pull/1",
        "https://github.com/o/r/issues/1",
        "https://github.com/o/r/commit/../../x",
    ] {
        let refused = c
            .err("graft.patch.fetch", json!({ "root": at, "url": url }))
            .await;
        assert_eq!(refused["code"], -32602, "{url}");
    }
}

// ------------------------------------------------------------- git config

#[tokio::test]
async fn the_config_is_listed_with_its_scopes_edited_and_kept_out_of_the_logs() {
    let sandbox = Sandbox::new();
    let mut c = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("configured");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    c.open(&repo).await;
    let at = root(&repo);
    let secret = "https://me:hunter2hunter2@example.com/r.git";

    let set = c
        .ok(
            "graft.config.set",
            json!({ "root": at, "scope": "local", "key": "remote.up.url", "value": secret }),
        )
        .await;
    check(&c.schema, "ConfigListing", &set, "a listing");
    let entry = set["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["key"] == "remote.up.url")
        .unwrap();
    assert_eq!(entry["masked"], true);
    assert!(!set.to_string().contains("hunter2"));
    let log = c
        .ok("graft.oplog.list", json!({ "root": at, "limit": 20 }))
        .await;
    assert!(!log.to_string().contains("hunter2"), "{log:#}");

    let gone = c
        .ok(
            "graft.config.unset",
            json!({ "root": at, "scope": "local", "key": "remote.up.url" }),
        )
        .await;
    assert!(!gone.to_string().contains("remote.up.url"));
    let hooks = c.ok("graft.config.hooks", json!({ "root": at })).await;
    check(&c.schema, "ConfigHooks", &hooks, "hooks");
    let attributes = c
        .ok(
            "graft.config.attributes",
            json!({ "root": at, "path": "a.txt" }),
        )
        .await;
    check(&c.schema, "ConfigAttributes", &attributes, "attributes");
}

// ------------------------------------------------------------- history rewriting

#[tokio::test]
async fn a_rewrite_is_previewed_and_its_backups_are_listed() {
    let sandbox = Sandbox::new();
    let mut c = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("rewritten");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    c.open(&repo).await;
    let at = root(&repo);

    let state = c.ok("graft.rewrite.state", json!({ "root": at })).await;
    check(&c.schema, "RewriteState", &state, "state");
    assert_eq!(state["backups"], json!([]));
    let preview = c
        .ok(
            "graft.rewrite.preview",
            json!({ "root": at, "kind": "removePath", "path": "a.txt" }),
        )
        .await;
    check(&c.schema, "RewritePreview", &preview, "preview");
    assert_eq!(preview["commits"], 1);
    for bad in [
        json!({ "root": at, "kind": "removePath", "path": "../a" }),
        json!({ "root": at, "kind": "stripLarge", "size": "big" }),
    ] {
        let refused = c.err("graft.rewrite.preview", bad).await;
        assert_eq!(refused["code"], -32602);
    }
    let missing = c
        .err(
            "graft.rewrite.restore",
            json!({ "root": at, "backup": "7" }),
        )
        .await;
    assert_eq!(
        missing["data"]["code"], "GIT-R-REWRITE-NOBACKUP",
        "{missing:#}"
    );
}

// ------------------------------------------------------------- MCP tools

fn manifest_tools() -> Vec<(String, String, String)> {
    // `[[contributes.mcpTools]]` blocks: (name, kind, input).
    let text =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sprout.toml"))
            .unwrap();
    let mut tools = Vec::new();
    let mut current: Option<(String, String, String)> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            tools.extend(current.take());
            if line == "[[contributes.mcpTools]]" {
                current = Some(Default::default());
            }
        } else if let Some(tool) = current.as_mut() {
            let value = |key: &str| {
                line.strip_prefix(key)
                    .and_then(|r| r.trim_start().strip_prefix('='))
                    .map(|r| r.trim().trim_matches('"').to_owned())
            };
            if let Some(v) = value("name") {
                tool.0 = v;
            } else if let Some(v) = value("kind") {
                tool.1 = v;
            } else if let Some(v) = value("input") {
                tool.2 = v;
            }
        }
    }
    tools.extend(current);
    tools
}

#[test]
fn the_manifest_the_sidecar_and_the_input_schemas_list_the_same_tools_and_reads_never_change_anything(
) {
    let tools = manifest_tools();
    let names: Vec<&str> = tools.iter().map(|t| t.0.as_str()).collect();
    assert_eq!(names, graft_sidecar::MCP_TOOLS);
    for (name, kind, input) in &tools {
        let reads = [
            "status",
            "diff",
            "whoami",
            "doctor",
            "guard",
            "shelf_list",
            "shelf_show",
            "changelist_list",
            "history_list",
            "history_deleted",
            "review_feedback",
            "stack_show",
            "compare",
            "my_work",
        ];
        let expected = if reads.contains(&name.as_str()) {
            "read"
        } else {
            "act"
        };
        assert_eq!(
            kind, expected,
            "{name}: only looking is `read`; what writes asks the user"
        );
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(input);
        let schema: Value = serde_json::from_slice(&std::fs::read(&path).unwrap())
            .unwrap_or_else(|e| panic!("{input} is not JSON: {e}"));
        assert_eq!(schema["title"], format!("graft_{name}"));
        assert_eq!(
            schema["additionalProperties"], false,
            "{name} takes nothing it doesn't list"
        );
    }
}

fn tool_schema(name: &str) -> Value {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../protocol/mcp/{name}.json"));
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

impl Client {
    /// An agent's tool call as the host forwards it; the input is checked against the tool's schema first.
    async fn tool(&mut self, tool: &str, input: Value) -> Value {
        let schema = tool_schema(tool);
        let mut errors = Vec::new();
        validate(&schema, &schema, &input, "input", &mut errors);
        assert!(errors.is_empty(), "{tool} input: {errors:?}");
        let answer = self
            .ok("mcp.call", json!({ "tool": tool, "input": input }))
            .await;
        assert!(answer["output"].is_object(), "{answer:#}");
        answer
    }
}

#[tokio::test]
async fn an_agent_reads_the_status_and_a_diff_stages_and_commits_with_the_guard_in_the_way() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("mcp");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    client.open(&repo).await;
    std::fs::write(repo.path().join("a.txt"), "a\nb\n").unwrap();
    std::fs::write(repo.path().join("new.txt"), "n\n").unwrap();

    // One project is open, so `root` can be left out.
    let status = client.tool("status", json!({})).await;
    let out = &status["output"];
    assert_eq!(
        (out["ok"].as_bool(), out["branch"].as_str()),
        (Some(true), Some("main"))
    );
    let files: Vec<(&str, bool, bool)> = out["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["path"].as_str().unwrap(),
                f["unstaged"] == "modified",
                f["untracked"] == true,
            )
        })
        .collect();
    assert_eq!(files, [("a.txt", true, false), ("new.txt", false, true)]);

    let diff = client.tool("diff", json!({ "path": "a.txt" })).await;
    let text = diff["output"]["text"].as_str().unwrap();
    assert!(text.starts_with("@@ ") && text.contains("+b"), "{text}");
    assert_eq!(diff["output"]["truncated"], false);

    let staged = client.tool("stage", json!({ "paths": ["a.txt"] })).await;
    assert_eq!(staged["output"]["stagedFiles"], 1);
    assert_eq!(
        repo.git(&["diff", "--cached", "--name-only"]).trim(),
        "a.txt"
    );
    let index = client
        .tool("diff", json!({ "path": "a.txt", "side": "index" }))
        .await;
    assert!(index["output"]["text"].as_str().unwrap().contains("+b"));
    let unstaged = client
        .tool("stage", json!({ "paths": ["a.txt"], "unstage": true }))
        .await;
    assert_eq!(unstaged["output"]["stagedFiles"], 0);
    client.tool("stage", json!({ "paths": ["a.txt"] })).await;

    let done = client
        .tool("commit", json!({ "message": "Agent commit" }))
        .await;
    assert_eq!(done["output"]["ok"], true);
    assert_eq!(
        repo.git(&["log", "-1", "--format=%s"]).trim(),
        "Agent commit"
    );
    assert_eq!(
        done["output"]["commit"].as_str().unwrap(),
        repo.git(&["rev-parse", "HEAD"]).trim()
    );
}

#[tokio::test]
async fn a_blocked_commit_comes_back_as_findings_without_the_secret_and_nothing_can_allow_it() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("mcp-guard");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    client.open(&repo).await;
    let token = format!("ghp_{}", "k".repeat(36));
    std::fs::write(repo.path().join("config.txt"), format!("token = {token}\n")).unwrap();
    client
        .tool("stage", json!({ "paths": ["config.txt"] }))
        .await;

    let blocked = client
        .tool("commit", json!({ "message": "Add config" }))
        .await;
    assert_eq!(blocked["isError"], true);
    assert_eq!(blocked["output"]["code"], "GIT-C-COMMIT-GUARD");
    assert_eq!(blocked["output"]["findings"][0]["rule"], "github-token");
    assert!(
        !blocked.to_string().contains(&token),
        "the secret is in the tool's answer"
    );
    assert_eq!(
        repo.git(&["log", "-1", "--format=%s"]).trim(),
        "init",
        "nothing was committed"
    );

    // Extra input is not a way round the guard: the schema forbids it, and the tool ignores it anyway.
    let sneaky = client
        .ok(
            "mcp.call",
            json!({ "tool": "commit", "input": {
                "message": "Add config",
                "allow": [blocked["output"]["findings"][0]["fingerprint"]],
                "noVerify": true, "amend": true
            } }),
        )
        .await;
    assert_eq!(sneaky["isError"], true, "{sneaky:#}");
    assert_eq!(repo.git(&["log", "-1", "--format=%s"]).trim(), "init");
}

#[tokio::test]
async fn an_agent_shelves_lists_snapshots_and_puts_a_file_back_only_when_confirmed() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("mcp-more");
    repo.commit("init", |t| {
        t.file("a.txt", "a\n");
        t.file("b.txt", "b\n");
    });
    client.open(&repo).await;
    let read = |name: &str| std::fs::read_to_string(repo.path().join(name)).unwrap_or_default();
    let write = |name: &str, text: &str| std::fs::write(repo.path().join(name), text).unwrap();
    async fn ok(client: &mut Client, tool: &str, input: Value) -> Value {
        let answer = client.tool(tool, input).await;
        assert_eq!(answer["output"]["ok"], true, "{tool}: {answer:#}");
        answer["output"].clone()
    }

    // Shelve everything, look at it, bring it back.
    write("a.txt", "a\nmore\n");
    write("new.txt", "n\n");
    let shelf = ok(&mut client, "shelve", json!({ "name": "wip" })).await;
    let id = shelf["id"].as_str().unwrap().to_owned();
    assert_eq!(
        (read("a.txt").as_str(), read("new.txt").as_str()),
        ("a\n", "")
    );
    let shelves = ok(&mut client, "shelf_list", json!({})).await;
    assert_eq!(shelves["shelves"][0]["name"], "wip");
    let files = ok(&mut client, "shelf_show", json!({ "id": id })).await;
    assert_eq!(files["files"].as_array().unwrap().len(), 2);
    ok(&mut client, "unshelve", json!({ "id": id })).await;
    assert_eq!(read("new.txt"), "n\n");

    // A changelist of one file, committed by itself.
    let lists = ok(&mut client, "changelist_new", json!({ "name": "Fix" })).await;
    let fix = lists["lists"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["name"] == "Fix")
        .unwrap()["id"]
        .clone();
    ok(
        &mut client,
        "changelist_move",
        json!({ "paths": ["a.txt"], "to": fix }),
    )
    .await;
    ok(&mut client, "changelist_active", json!({ "id": fix })).await;
    let listed = ok(&mut client, "changelist_list", json!({})).await;
    assert_eq!(listed["active"], fix);
    ok(
        &mut client,
        "changelist_commit",
        json!({ "id": fix, "message": "Only the fix" }),
    )
    .await;
    assert_eq!(
        repo.git(&["log", "-1", "--format=%s"]).trim(),
        "Only the fix"
    );
    assert_eq!(
        repo.git(&["log", "-1", "--format=", "--name-only"]).trim(),
        "a.txt"
    );

    // Snapshot, break and delete, then restore: only with `confirm`, only named files.
    let taken = ok(&mut client, "snapshot", json!({ "label": "good" })).await;
    let snap = taken["entry"]["id"].as_str().unwrap().to_owned();
    write("a.txt", "broken\n");
    std::fs::remove_file(repo.path().join("b.txt")).unwrap();
    let history = ok(&mut client, "history_list", json!({})).await;
    assert!(history["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["id"] == snap.as_str()));
    let in_one = ok(&mut client, "history_list", json!({ "id": snap })).await;
    assert!(!in_one["files"].as_array().unwrap().is_empty());
    let gone = ok(&mut client, "history_deleted", json!({})).await;
    assert_eq!(gone["files"][0]["path"], "b.txt", "{gone:#}");
    let unsure = client
        .ok(
            "mcp.call",
            json!({ "tool": "history_restore", "input": { "id": snap, "paths": ["a.txt"] } }),
        )
        .await;
    assert_eq!(unsure["isError"], true);
    assert_eq!(read("a.txt"), "broken\n");
    ok(
        &mut client,
        "history_restore",
        json!({ "id": snap, "paths": ["a.txt", "b.txt"], "confirm": true }),
    )
    .await;
    assert_eq!(
        (read("a.txt").as_str(), read("b.txt").as_str()),
        ("a\nmore\n", "b\n")
    );
}

#[tokio::test]
async fn an_agent_reads_who_it_is_checks_its_commits_stacks_a_branch_and_handles_the_review() {
    let sandbox = Sandbox::new();
    let server = Server::new(sandbox.runner().clone(), quick());
    server.keep_profiles(
        sandbox.work_dir().join("graft-config"),
        sandbox.global_config().to_owned(),
    );
    let mut client = Client::serving(server, None);
    let repo = sandbox.repo("mcp-stack");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    client.open(&repo).await;

    let who = client.tool("whoami", json!({})).await["output"].clone();
    assert!(who["identity"]["userEmail"].is_string(), "{who:#}");
    assert!(who["account"].is_null());
    let doctor = client.tool("doctor", json!({})).await["output"].clone();
    let named: Vec<&str> = doctor["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["ok"] == false)
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(named, ["account"], "{doctor:#}");

    let made = client.tool("stack_branch", json!({ "name": "one" })).await;
    assert_eq!(made["output"]["ok"], true, "{made:#}");
    let token = format!("ghp_{}", "k".repeat(36));
    repo.commit("secret", |t| {
        t.file("config.txt", format!("token = {token}\n"))
    });
    let guard = client.tool("guard", json!({ "range": "main..HEAD" })).await;
    assert_eq!(guard["output"]["blocks"], true, "{guard:#}");
    assert!(!guard.to_string().contains(&token));
    assert_eq!(
        client.tool("guard", json!({})).await["output"]["blocks"],
        false
    );

    let stacks = client.tool("stack_show", json!({})).await["output"].clone();
    assert_eq!(
        stacks["stacks"][0]["branches"][0]["name"], "one",
        "{stacks:#}"
    );
    let restacked = client
        .tool("stack_restack", json!({ "branch": "one" }))
        .await;
    assert_eq!(restacked["output"]["ok"], true, "{restacked:#}");
    let compared = client.tool("compare", json!({ "base": "main" })).await["output"].clone();
    assert_eq!(compared["ahead"], 1, "{compared:#}");

    client
        .ok(
            "graft.review.add",
            json!({ "root": root(&repo), "branch": "one", "path": "a.txt", "line": 1, "text": "Rename this" }),
        )
        .await;
    let feedback = client.tool("review_feedback", json!({})).await["output"].clone();
    assert_eq!(feedback["comments"][0]["text"], "Rename this");
    let id = feedback["comments"][0]["id"].clone();
    client.tool("review_resolve", json!({ "id": id })).await;
    let after = client.tool("review_feedback", json!({})).await["output"].clone();
    assert_eq!(after["comments"].as_array().unwrap().len(), 0);

    // No account: My Work says so and does not fail the call itself.
    let work = client.tool("my_work", json!({})).await;
    assert_eq!(work["isError"], true, "{work:#}");
}

#[tokio::test]
async fn tool_calls_that_cannot_work_say_why() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    // Nothing open.
    let none = client.tool("status", json!({})).await;
    assert_eq!(none["isError"], true);
    assert!(none["output"]["message"]
        .as_str()
        .unwrap()
        .contains("No project is open"));

    let one = sandbox.repo("one");
    one.commit("init", |t| t.file("a.txt", "a\n"));
    let two = sandbox.repo("two");
    two.commit("init", |t| t.file("b.txt", "b\n"));
    client.open(&one).await;
    client.open(&two).await;
    let many = client.tool("status", json!({})).await;
    assert_eq!(many["isError"], true);
    assert!(many["output"]["message"]
        .as_str()
        .unwrap()
        .contains("More than one project"));
    let named = client.tool("status", json!({ "root": root(&two) })).await;
    assert_eq!(named["output"]["ok"], true);

    // Empty commit, an empty list, a missing path.
    let empty = client
        .tool(
            "commit",
            json!({ "root": root(&one), "message": "Nothing" }),
        )
        .await;
    assert_eq!(empty["isError"], true);
    let paths = client
        .ok(
            "mcp.call",
            json!({ "tool": "stage", "input": { "root": root(&one), "paths": [] } }),
        )
        .await;
    assert_eq!(paths["isError"], true);
    let outside = client
        .ok(
            "mcp.call",
            json!({ "tool": "stage", "input": { "root": root(&one), "paths": ["../x"] } }),
        )
        .await;
    assert_eq!(outside["isError"], true);

    let unknown = client
        .err("mcp.call", json!({ "tool": "push", "input": {} }))
        .await;
    assert_eq!(unknown["code"], -32601);
}

#[tokio::test]
async fn a_file_is_read_as_text_on_each_side_and_refused_with_a_reason() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("files");
    repo.commit("one", |t| t.file("docs/a.md", "# one\n"));
    repo.commit("two", |t| {
        t.file("docs/a.md", "# two\n");
        t.file("latin.md", b"caf\xe9\n");
        t.file("big.md", vec![b'a'; 8 * 1024 * 1024 + 1]);
    });
    std::fs::write(repo.path().join("docs/a.md"), "# staged\n").unwrap();
    repo.git(&["add", "docs/a.md"]);
    std::fs::write(repo.path().join("docs/a.md"), "# disk\n").unwrap();
    client.open(&repo).await;
    let r = root(&repo);
    let read = |side: Value, path: &str| json!({ "root": r, "path": path, "side": side });

    for (side, text) in [
        (json!("worktree"), "# disk\n"),
        (json!("index"), "# staged\n"),
        (json!({ "commit": "HEAD" }), "# two\n"),
        (json!({ "commit": "HEAD~1" }), "# one\n"),
    ] {
        let got = client
            .ok("graft.file", read(side.clone(), "docs/a.md"))
            .await;
        assert_eq!(got["text"], text, "{side}");
        assert_eq!(got["size"], text.len(), "{side}");
    }

    let missing = client
        .err("graft.file", read(json!("worktree"), "nope.md"))
        .await;
    assert_eq!(code(&missing), "GIT-R-FILE-NOTFOUND");
    assert_eq!(missing["code"], -32002);
    let folder = client.err("graft.file", read(json!("index"), "docs")).await;
    assert_eq!(code(&folder), "GRAFT-S-FILE-NOTAFILE");
    let latin = client
        .err("graft.file", read(json!({ "commit": "HEAD" }), "latin.md"))
        .await;
    assert_eq!(code(&latin), "GRAFT-S-FILE-NOTTEXT");
    assert_eq!(latin["code"], -32021);
    let big = client
        .err("graft.file", read(json!("worktree"), "big.md"))
        .await;
    assert_eq!(code(&big), "GRAFT-S-FILE-TOOLARGE");
    assert_eq!(big["data"]["limit"], 8 * 1024 * 1024);
    assert_eq!(big["data"]["size"], 8 * 1024 * 1024 + 1);

    // Bad requests change nothing and say why.
    for params in [
        read(json!("elsewhere"), "docs/a.md"),
        read(json!({ "commit": "--output=x" }), "docs/a.md"),
        read(json!("worktree"), "../outside.md"),
        read(json!("worktree"), "/etc/passwd"),
        json!({ "root": r, "side": "worktree" }),
    ] {
        let id = client.send_unchecked("graft.file", params.clone()).await;
        let bad = client.wait(id).await.unwrap_err();
        assert_eq!(code(&bad), "GRAFT-S-PARAMS-INVALID", "{params}");
    }
    // The same file by its bytes.
    let by_bytes = client
        .ok(
            "graft.file",
            json!({ "root": r, "pathB64": "ZG9jcy9hLm1k", "side": "index" }),
        )
        .await;
    assert_eq!(by_bytes["text"], "# staged\n");
}

// ------------------------------------------------------------ the hosting account (S1b-8)

const TOKEN: &str = "ghp_Tk9xQ2mV7bLw3ZsR8uYdE1aHnC4fJ6pXo0Ik";
const OTHER_TOKEN: &str = "github_pat_11ABCDEFG0Zq8rT5vWxYz_KlMnOpQrStUvWxYz";

fn assert_no_token(client: &Client, tokens: &[&str]) {
    for text in &client.visible {
        for token in tokens {
            assert!(
                !text.contains(token),
                "a token reached something the host can show: {text}"
            );
        }
    }
}

#[tokio::test]
async fn signing_in_checks_the_token_keeps_it_in_the_keychain_and_never_shows_it() {
    let sandbox = Sandbox::new();
    let mut c = Client::start(&sandbox, SessionConfig::default()).await;
    c.github_tokens
        .insert(TOKEN.to_owned(), "octocat".to_owned());

    let before = c.ok("graft.hosting.account", json!({})).await;
    assert_eq!(before["signedIn"], false);
    assert_eq!(before["tokenRejected"], false);

    // A wrong token: GitHub says 401, nothing is stored, and the token is not in the error.
    let bad = c
        .err("graft.hosting.signIn", json!({ "token": OTHER_TOKEN }))
        .await;
    assert_eq!(bad["data"]["code"], "GRAFT-S-HOSTING-BADTOKEN");
    assert!(c.vault.is_empty(), "a refused token must not be stored");

    // Not a token's shape: refused before any request leaves.
    let calls = c.host_calls.len();
    let shaped = c
        .err(
            "graft.hosting.signIn",
            json!({ "token": "hunter2 hunter2" }),
        )
        .await;
    assert_eq!(shaped["data"]["code"], "GRAFT-S-HOSTING-BADTOKEN");
    assert!(!c.host_calls[calls..]
        .iter()
        .any(|(m, _)| m == "http.request"));

    // The good one: the account comes back (login and avatar only), the keychain holds the token.
    let account = c
        .ok("graft.hosting.signIn", json!({ "token": TOKEN }))
        .await;
    assert_eq!(account["signedIn"], true);
    assert_eq!(account["login"], "octocat");
    assert_eq!(account["avatarUrl"], "https://avatars.example/u/1");
    assert_eq!(c.vault.get("github-token").map(String::as_str), Some(TOKEN));
    let changed = c
        .note(|n| n["method"] == "srctool.graft.hostingChanged")
        .await;
    assert_eq!(
        changed["params"],
        json!({ "signedIn": true, "login": "octocat" })
    );
    // The token went to Croft in an Authorization header and in `secrets.set`, and nowhere else.
    let request = c
        .host_calls
        .iter()
        .find(|(m, p)| {
            m == "http.request" && p["headers"]["Authorization"] == format!("Bearer {TOKEN}")
        })
        .expect("the check asks Croft to call GitHub");
    assert_eq!(request.1["method"], "GET");

    // The account is not looked up twice, and it does not carry the e-mail GitHub sent.
    let again = c.ok("graft.hosting.account", json!({})).await;
    assert_eq!(again["login"], "octocat");
    assert!(!c.visible.iter().any(|t| t.contains("private@example.com")));

    // Signing out removes it from the keychain.
    let out = c.ok("graft.hosting.signOut", json!({})).await;
    assert_eq!(out["signedIn"], false);
    assert!(c.vault.is_empty());

    assert_no_token(&c, &[TOKEN, OTHER_TOKEN]);
}

#[tokio::test]
async fn a_token_in_the_keychain_signs_in_on_the_next_run_and_a_revoked_one_is_reported_not_returned(
) {
    let sandbox = Sandbox::new();
    let mut c = Client::start(&sandbox, SessionConfig::default()).await;
    c.vault.insert("github-token".to_owned(), TOKEN.to_owned());
    c.github_tokens
        .insert(TOKEN.to_owned(), "octocat".to_owned());
    let account = c.ok("graft.hosting.account", json!({})).await;
    assert_eq!(account["signedIn"], true);
    assert_eq!(account["login"], "octocat");

    // A new run, the token has been revoked since.
    let mut c = Client::start(&sandbox, SessionConfig::default()).await;
    c.vault.insert("github-token".to_owned(), TOKEN.to_owned());
    let account = c.ok("graft.hosting.account", json!({})).await;
    assert_eq!(account["signedIn"], false);
    assert_eq!(account["tokenRejected"], true);
    assert_no_token(&c, &[TOKEN]);
}

#[tokio::test]
async fn croft_refusing_the_request_is_an_error_about_croft_not_about_the_token() {
    let sandbox = Sandbox::new();
    let mut c = Client::start(&sandbox, SessionConfig::default()).await;
    c.deny_http = true;
    let denied = c
        .err("graft.hosting.signIn", json!({ "token": TOKEN }))
        .await;
    assert_eq!(denied["data"]["code"], "GRAFT-S-HOSTING-DENIED");
    assert!(c.vault.is_empty());
    assert_no_token(&c, &[TOKEN]);
}

#[cfg(unix)]
#[tokio::test]
async fn the_github_cli_can_supply_the_token() {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new();
    let gh = sandbox.work_dir().join("gh");
    std::fs::create_dir_all(sandbox.work_dir()).unwrap();
    std::fs::write(
        &gh,
        format!("#!/bin/sh\nif [ \"$2\" = token ]; then echo {TOKEN}; fi\nexit 0\n"),
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut c = Client::start_with(&sandbox, SessionConfig::default(), Some(gh)).await;
    c.github_tokens
        .insert(TOKEN.to_owned(), "octocat".to_owned());

    let before = c.ok("graft.hosting.account", json!({})).await;
    assert_eq!(before["signedIn"], false);
    assert_eq!(before["ghAvailable"], true);

    let account = c
        .ok("graft.hosting.signIn", json!({ "source": "gh" }))
        .await;
    assert_eq!(account["login"], "octocat");
    assert_eq!(c.vault.get("github-token").map(String::as_str), Some(TOKEN));
    assert_no_token(&c, &[TOKEN]);
}

#[tokio::test]
async fn without_the_github_cli_asking_for_it_is_an_error_that_says_what_to_do() {
    let sandbox = Sandbox::new();
    let mut c = Client::start_with(
        &sandbox,
        SessionConfig::default(),
        Some("/nonexistent/gh".into()),
    )
    .await;
    let account = c.ok("graft.hosting.account", json!({})).await;
    assert_eq!(account["ghAvailable"], false);
    let error = c
        .err("graft.hosting.signIn", json!({ "source": "gh" }))
        .await;
    assert_eq!(error["data"]["code"], "GRAFT-S-HOSTING-NOGH");
}

// ---------------------------------------------------------- reading GitHub (S1b-10)

fn gh_pull(number: u64, state: &str) -> Value {
    json!({
        "number": number, "title": format!("PR {number}"), "state": state, "isDraft": false,
        "url": format!("https://github.com/srctool/graft/pull/{number}"),
        "createdAt": "2026-12-01T08:00:00Z", "updatedAt": "2026-12-02T09:30:00Z",
        "author": { "login": "wiki", "avatarUrl": "https://avatars.example/w" },
        "headRefName": "feat/x", "baseRefName": "main", "headRefOid": "0123456789abcdef0123456789abcdef01234567",
        "isCrossRepository": true, "headRepository": { "nameWithOwner": "wiki/graft" },
        "reviewDecision": "APPROVED", "comments": { "totalCount": 2 }, "labels": { "nodes": [{ "name": "ui", "color": "1d76db" }] },
        "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "state": "SUCCESS" } } }] }
    })
}

fn gh_issue(number: u64) -> Value {
    json!({ "number": number, "title": format!("Issue {number}"), "state": "OPEN",
        "url": format!("https://github.com/srctool/graft/issues/{number}"),
        "createdAt": "2026-11-01T00:00:00Z", "updatedAt": "2026-11-02T00:00:00Z", "author": null,
        "comments": { "totalCount": 0 }, "labels": { "nodes": [] }, "assignees": { "nodes": [{ "login": "ana" }] } })
}

fn gh_page(field: &str, nodes: Vec<Value>, next: Option<&str>) -> Value {
    json!({ "data": { "repository": { field: { "totalCount": nodes.len(),
        "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next }, "nodes": nodes } } } })
}

fn ghr() -> Value {
    json!({ "host": "github.com", "owner": "srctool", "name": "graft" })
}

/// A client signed in as `octocat` with the fake GitHub's routes set.
async fn signed_in_reader(sandbox: &Sandbox) -> Client {
    let mut c = Client::start(sandbox, SessionConfig::default()).await;
    c.vault.insert("github-token".to_owned(), TOKEN.to_owned());
    c.github_tokens
        .insert(TOKEN.to_owned(), "octocat".to_owned());
    c
}

#[tokio::test]
async fn the_repository_of_a_folder_is_its_upstream_or_origin_and_a_fork_lists_its_parent() {
    let sandbox = Sandbox::new();
    let mut c = signed_in_reader(&sandbox).await;
    c.routes.push((
        "/repos/wiki/graft".to_owned(),
        200,
        vec![],
        json!({ "full_name": "wiki/graft", "default_branch": "trunk", "parent": { "full_name": "srctool/graft" } }),
    ));
    let repo = sandbox.repo("forked");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    repo.git(&["remote", "add", "origin", "git@github.com:wiki/graft.git"]);
    repo.git(&[
        "remote",
        "add",
        "elsewhere",
        "https://gitlab.com/wiki/graft.git",
    ]);
    c.open(&repo).await;
    let answer = c
        .ok("graft.hosting.repo", json!({ "root": root(&repo) }))
        .await;
    assert_eq!(
        answer["remote"],
        json!({ "host": "github.com", "owner": "wiki", "name": "graft" })
    );
    assert_eq!(answer["target"], ghr());
    assert_eq!(answer["defaultBranch"], "trunk");
    assert!(
        answer["rateLimit"].is_null(),
        "the fake sent no rate limit headers"
    );

    // Signed out: the remote itself stands and nothing is asked of GitHub.
    let mut out = Client::start(&sandbox, SessionConfig::default()).await;
    out.open(&repo).await;
    let answer = out
        .ok("graft.hosting.repo", json!({ "root": root(&repo) }))
        .await;
    assert_eq!(answer["target"], answer["remote"]);
    assert!(answer["defaultBranch"].is_null());

    // No GitHub remote at all.
    let bare = sandbox.repo("bare");
    bare.commit("init", |t| t.file("a.txt", "a\n"));
    out.open(&bare).await;
    let answer = out
        .ok("graft.hosting.repo", json!({ "root": root(&bare) }))
        .await;
    assert!(answer["remote"].is_null() && answer["target"].is_null());
    assert_no_token(&c, &[TOKEN]);
    assert_no_token(&out, &[TOKEN]);
}

#[tokio::test]
async fn the_lists_the_details_the_checks_the_files_and_a_file_at_the_head_all_answer_in_their_schemas(
) {
    let sandbox = Sandbox::new();
    let mut c = signed_in_reader(&sandbox).await;
    let a = json!({ "login": "ana", "avatarUrl": "https://avatars.example/ana" });
    let mut detail = gh_pull(42, "OPEN");
    detail["body"] = json!("Adds preview");
    detail["mergeable"] = json!("MERGEABLE");
    detail["commitCount"] = json!({ "totalCount": 2 });
    detail["timelineItems"] = json!({ "totalCount": 1, "nodes": [
        { "__typename": "PullRequestReview", "author": a, "state": "APPROVED", "body": "", "createdAt": "2026-12-02T11:00:00Z" }] });
    let mut issue = gh_issue(7);
    issue["body"] = json!("A preview, please.");
    issue["timelineItems"] = json!({ "totalCount": 0, "nodes": [] });
    let limit = [
        ("x-ratelimit-limit", "5000"),
        ("x-ratelimit-remaining", "450"),
        ("x-ratelimit-reset", "1766400000"),
    ]
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .to_vec();
    c.routes = vec![
        (
            "\"q\":".to_owned(),
            200,
            limit.clone(),
            json!({ "data": { "search": { "totalCount": 1,
            "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [gh_pull(5, "OPEN")] } } }),
        ),
        (
            "timelineItems(first: 100, itemTypes: [ISSUE_COMMENT, PULL_REQUEST_REVIEW".to_owned(),
            200,
            limit.clone(),
            json!({ "data": { "repository": { "pullRequest": detail } } }),
        ),
        (
            "ISSUE_COMMENT, CLOSED_EVENT, REOPENED_EVENT".to_owned(),
            200,
            limit.clone(),
            json!({ "data": { "repository": { "issue": issue } } }),
        ),
        (
            "statusCheckRollup { state contexts".to_owned(),
            200,
            limit.clone(),
            json!({ "data": { "repository": { "pullRequest": {
            "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "state": "FAILURE", "contexts": { "nodes": [
                { "__typename": "CheckRun", "name": "check", "status": "COMPLETED", "conclusion": "FAILURE",
                  "detailsUrl": "https://github.com/x", "title": "boom", "startedAt": "2026-12-02T09:00:00Z",
                  "completedAt": "2026-12-02T09:03:00Z", "isRequired": true }] } } } }] } } } } }),
        ),
        (
            "pullRequests(states".to_owned(),
            200,
            limit.clone(),
            gh_page(
                "pullRequests",
                vec![gh_pull(8, "OPEN"), gh_pull(7, "MERGED")],
                Some("CUR"),
            ),
        ),
        (
            "issues(states".to_owned(),
            200,
            limit.clone(),
            gh_page("issues", vec![gh_issue(7)], None),
        ),
        (
            "/pulls/42/commits".to_owned(),
            200,
            limit.clone(),
            json!([
            { "sha": "aaa", "commit": { "message": "feat: one", "author": { "date": "2026-12-01T00:00:00Z" } }, "author": { "login": "wiki" } }]),
        ),
        (
            "/pulls/42/files".to_owned(),
            200,
            [("link", "<https://api.github.com/x?page=2>; rel=\"next\"")]
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .to_vec(),
            json!([{ "filename": "README.md", "status": "modified", "additions": 1, "deletions": 1, "patch": "@@ -1 +1 @@\n-a\n+b" }]),
        ),
        (
            "/contents/README.md".to_owned(),
            200,
            vec![],
            json!("# Hello\n"),
        ),
    ];

    let list = c.ok("graft.pulls.list", json!({ "repo": ghr() })).await;
    assert_eq!(list["items"][0]["number"], 8);
    assert_eq!(list["items"][1]["state"], "merged");
    assert_eq!(list["items"][0]["headRepo"]["owner"], "wiki");
    assert_eq!(list["next"], "CUR");
    assert_eq!(
        list["rateLimit"],
        json!({ "limit": 5000, "remaining": 450, "resetsAt": 1_766_400_000_u64 })
    );

    // A filtered list is a search for the signed-in account's login.
    let mine = c
        .ok(
            "graft.pulls.list",
            json!({ "repo": ghr(), "listing": "closed", "filter": "author" }),
        )
        .await;
    assert_eq!(mine["items"][0]["number"], 5);
    let search = c
        .host_calls
        .iter()
        .rev()
        .find(|(m, _)| m == "http.request")
        .unwrap();
    let sent = String::from_utf8(
        base64::engine::general_purpose::STANDARD
            .decode(search.1["body"]["data"].as_str().unwrap())
            .unwrap(),
    )
    .unwrap();
    assert!(sent.contains("is:pr is:closed author:octocat"), "{sent}");

    let got = c
        .ok("graft.pulls.get", json!({ "repo": ghr(), "number": 42 }))
        .await;
    assert_eq!(got["request"]["number"], 42);
    assert_eq!(got["mergeable"], "mergeable");
    assert_eq!(got["commits"], 2);
    assert_eq!(got["timeline"][0]["verdict"], "approved");

    let checks = c
        .ok("graft.pulls.checks", json!({ "repo": ghr(), "number": 42 }))
        .await;
    assert_eq!(checks["summary"]["state"], "failure");
    assert_eq!(checks["checks"][0]["required"], true);

    let commits = c
        .ok(
            "graft.pulls.commits",
            json!({ "repo": ghr(), "number": 42 }),
        )
        .await;
    assert_eq!(commits["items"][0]["headline"], "feat: one");
    let files = c
        .ok("graft.pulls.files", json!({ "repo": ghr(), "number": 42 }))
        .await;
    assert_eq!(files["items"][0]["path"], "README.md");
    assert_eq!(files["next"], "2");
    c.ok(
        "graft.pulls.files",
        json!({ "repo": ghr(), "number": 42, "after": "2" }),
    )
    .await;
    let url = c
        .host_calls
        .iter()
        .rev()
        .find(|(m, _)| m == "http.request")
        .unwrap()
        .1["url"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(url.ends_with("page=2"), "{url}");

    let issues = c.ok("graft.issues.list", json!({ "repo": ghr() })).await;
    assert_eq!(issues["items"][0]["assignees"][0]["login"], "ana");
    let one = c
        .ok("graft.issues.get", json!({ "repo": ghr(), "number": 7 }))
        .await;
    assert_eq!(one["body"], "A preview, please.");

    let file = c
        .ok(
            "graft.hosting.file",
            json!({ "repo": ghr(), "path": "README.md", "ref": "0123456789abcdef" }),
        )
        .await;
    assert_eq!(file["text"], "# Hello\n");
    assert_no_token(&c, &[TOKEN]);
}

#[tokio::test]
async fn a_bad_request_is_refused_before_anything_is_sent_and_signed_out_reads_say_so() {
    let sandbox = Sandbox::new();
    let mut c = signed_in_reader(&sandbox).await;
    for params in [
        json!({ "repo": { "host": "gitlab.com", "owner": "a", "name": "b" } }),
        json!({ "repo": { "host": "github.com", "owner": "a/../b", "name": "b" } }),
        json!({ "repo": { "host": "github.com", "owner": "a b", "name": "b" } }),
        json!({ "repo": ghr(), "listing": "everything" }),
        json!({ "repo": ghr(), "filter": "assigned" }),
    ] {
        let e = c.call_unchecked("graft.pulls.list", params).await;
        assert_eq!(e["data"]["code"], "GRAFT-S-PARAMS-INVALID");
    }
    for path in ["../secret", "/etc/passwd", ""] {
        let e = c
            .call_unchecked(
                "graft.hosting.file",
                json!({ "repo": ghr(), "path": path, "ref": "abc" }),
            )
            .await;
        assert_eq!(e["data"]["code"], "GRAFT-S-PARAMS-INVALID", "{path}");
    }
    let e = c
        .call_unchecked(
            "graft.pulls.files",
            json!({ "repo": ghr(), "number": 1, "after": "abc" }),
        )
        .await;
    assert_eq!(e["data"]["code"], "GRAFT-S-PARAMS-INVALID");
    assert!(
        !c.host_calls
            .iter()
            .any(|(m, _)| m == "http.request" || m == "secrets.get"),
        "nothing was asked of the keychain or GitHub"
    );

    let mut out = Client::start(&sandbox, SessionConfig::default()).await;
    let e = out.err("graft.pulls.list", json!({ "repo": ghr() })).await;
    assert_eq!(e["data"]["code"], "GRAFT-S-HOSTING-SIGNEDOUT");
}

#[tokio::test]
async fn a_token_github_refuses_midway_ends_the_sign_in_and_a_rate_limit_says_when_it_renews() {
    let sandbox = Sandbox::new();
    let mut c = signed_in_reader(&sandbox).await;
    c.routes = vec![(
        "pullRequests(states".to_owned(),
        403,
        [
            ("x-ratelimit-remaining", "0"),
            ("x-ratelimit-reset", "1766400000"),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .to_vec(),
        json!({ "message": "API rate limit exceeded" }),
    )];
    let e = c.err("graft.pulls.list", json!({ "repo": ghr() })).await;
    assert_eq!(e["data"]["code"], "GRAFT-S-HOSTING-RATELIMIT");
    assert_eq!(e["data"]["resetsAt"], 1_766_400_000_u64);
    assert_eq!(
        c.ok("graft.hosting.account", json!({})).await["signedIn"],
        true
    );

    // The token is revoked at GitHub between two reads.
    c.github_tokens.clear();
    let e = c.err("graft.pulls.list", json!({ "repo": ghr() })).await;
    assert_eq!(e["data"]["code"], "GRAFT-S-HOSTING-SIGNEDOUT");
    let account = c.ok("graft.hosting.account", json!({})).await;
    assert_eq!(
        (
            account["signedIn"].as_bool(),
            account["tokenRejected"].as_bool()
        ),
        (Some(false), Some(true))
    );
    let changed = c
        .note(|n| n["method"] == "srctool.graft.hostingChanged")
        .await;
    assert_eq!(changed["params"]["signedIn"], false);
    assert_no_token(&c, &[TOKEN]);
}

#[tokio::test]
async fn an_image_of_the_repository_is_read_as_bytes_and_nothing_else_is() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("images");
    repo.commit("one", |t| {
        t.file("docs/dot.PNG", b"\x89PNG\0one");
        t.file("notes.txt", "secret\n");
    });
    std::fs::write(repo.path().join("docs/dot.PNG"), b"\x89PNG\0two").unwrap();
    client.open(&repo).await;
    let r = root(&repo);
    let read = |side: Value, path: &str| json!({ "root": r, "path": path, "side": side });

    for (side, base64) in [
        (json!("worktree"), "iVBORwB0d28="),
        (json!({ "commit": "HEAD" }), "iVBORwBvbmU="),
    ] {
        let got = client
            .ok("graft.file.image", read(side.clone(), "docs/dot.PNG"))
            .await;
        assert_eq!(got["base64"], base64, "{side}");
        assert_eq!(got["mime"], "image/png");
        assert_eq!(got["size"], 8);
    }
    let text = client
        .err("graft.file.image", read(json!("worktree"), "notes.txt"))
        .await;
    assert_eq!(code(&text), "GRAFT-S-FILE-NOTIMAGE");
    let missing = client
        .err("graft.file.image", read(json!("index"), "nope.png"))
        .await;
    assert_eq!(code(&missing), "GIT-R-FILE-NOTFOUND");
}

#[tokio::test]
async fn an_ignore_file_is_edited_only_while_it_is_as_it_was_opened() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("editor");
    repo.commit("one", |t| t.file("a.txt", "a\n"));
    client.open(&repo).await;
    let r = root(&repo);
    let params = |target: &str| json!({ "root": r, "target": target });

    let bundled = client.ok("graft.ignore.templates", json!({})).await;
    assert!(bundled["names"]
        .as_array()
        .is_some_and(|n| n.contains(&json!("Rust"))));
    let rust = client
        .ok("graft.ignore.template", json!({ "name": "Rust" }))
        .await;
    assert!(rust["content"]
        .as_str()
        .is_some_and(|c| c.contains("target")));

    let empty = client.ok("graft.ignore.read", params("repository")).await;
    assert_eq!(empty["content"], "");
    client
        .ok(
            "graft.ignore.save",
            json!({ "root": r, "target": "repository", "content": "*.log\n", "before": "" }),
        )
        .await;
    assert_eq!(
        std::fs::read_to_string(repo.path().join(".gitignore")).unwrap(),
        "*.log\n"
    );

    std::fs::write(repo.path().join(".gitignore"), "*.tmp\n").unwrap();
    let stale = client
        .err(
            "graft.ignore.save",
            json!({ "root": r, "target": "repository", "content": "x\n", "before": "*.log\n" }),
        )
        .await;
    assert_eq!(code(&stale), "GRAFT-S-IGNORE-CHANGED");
    let kept = client.ok("graft.ignore.read", params("repository")).await;
    assert_eq!(kept["content"], "*.tmp\n");
}

#[tokio::test]
async fn branches_and_tags_are_changed_and_a_deletion_can_be_undone() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("refs");
    repo.commit("one", |t| t.file("a.txt", "a\n"));
    client.open(&repo).await;
    let r = root(&repo);

    client
        .ok("graft.branch.create", json!({ "root": r, "name": "topic" }))
        .await;
    client
        .ok(
            "graft.branch.rename",
            json!({ "root": r, "name": "topic", "to": "feature", "onRemote": false }),
        )
        .await;
    client
        .ok(
            "graft.tag.create",
            json!({ "root": r, "name": "v1", "message": "first", "sign": false }),
        )
        .await;
    let tags = client.ok("graft.tags", json!({ "root": r })).await;
    assert_eq!(tags["tags"][0]["name"], "v1");
    assert_eq!(tags["remotes"], json!([]));

    let gone = client
        .ok(
            "graft.branch.delete",
            json!({ "root": r, "name": "feature", "force": false }),
        )
        .await;
    assert_eq!(gone["deleted"], true);
    client.ok("graft.undo", json!({ "root": r })).await;
    assert!(repo
        .git(&["branch", "--list", "feature"])
        .contains("feature"));

    client
        .ok("graft.tag.checkout", json!({ "root": r, "name": "v1" }))
        .await;
    assert_eq!(repo.git(&["branch", "--show-current"]), "");
    client
        .ok("graft.tag.delete", json!({ "root": r, "name": "v1" }))
        .await;
    assert_eq!(repo.git(&["tag"]), "");
}

#[tokio::test]
async fn a_merge_that_conflicts_is_shown_and_aborted() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("integrate");
    repo.commit("one", |t| t.file("a.txt", "a\n"));
    repo.git(&["switch", "--quiet", "-c", "topic"]);
    repo.commit("theirs", |t| t.file("a.txt", "theirs\n"));
    repo.git(&["switch", "--quiet", "main"]);
    repo.commit("ours", |t| t.file("a.txt", "ours\n"));
    client.open(&repo).await;
    let r = root(&repo);
    let head = repo.git(&["rev-parse", "HEAD"]);

    let stopped = client
        .ok(
            "graft.merge",
            json!({ "root": r, "ref": "refs/heads/topic", "noFf": false, "squash": false }),
        )
        .await;
    assert_eq!(stopped["result"], "conflicts");
    let status = client
        .ok("graft.operation.status", json!({ "root": r }))
        .await;
    assert_eq!(status["progress"]["operation"], "merge");
    assert_eq!(status["progress"]["conflicts"], 1);
    client
        .ok(
            "graft.operation.resume",
            json!({ "root": r, "action": "abort" }),
        )
        .await;
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);

    let leaving = client
        .ok(
            "graft.reset.preview",
            json!({ "root": r, "target": "HEAD~1" }),
        )
        .await;
    assert_eq!(leaving["total"], 1);
    client
        .ok(
            "graft.reset",
            json!({ "root": r, "target": "HEAD~1", "mode": "hard" }),
        )
        .await;
    client.ok("graft.undo", json!({ "root": r })).await;
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
}

#[tokio::test]
async fn each_profile_has_its_own_account_and_loses_it_when_deleted() {
    let sandbox = Sandbox::new();
    let server = Server::new(sandbox.runner().clone(), quick());
    server.keep_profiles(
        sandbox.work_dir().join("graft-config"),
        sandbox.global_config().to_owned(),
    );
    let mut c = Client::serving(server, None);
    c.github_tokens
        .insert(TOKEN.to_owned(), "octocat".to_owned());
    c.github_tokens
        .insert(OTHER_TOKEN.to_owned(), "ada".to_owned());
    let repo = sandbox.repo("accounts");
    repo.commit("init", |t| t.file("a.txt", "one\n"));
    c.places.insert(CROFT_ROOT.to_owned(), root(&repo));
    c.ok("graft.open", json!({ "root": CROFT_ROOT })).await;
    let at = json!({ "root": CROFT_ROOT });

    c.ok(
        "graft.hosting.signIn",
        json!({ "root": CROFT_ROOT, "token": TOKEN }),
    )
    .await;
    assert_eq!(c.vault.get("github-token").map(String::as_str), Some(TOKEN));

    let profile = json!({
        "name": "Work", "userName": "Ada", "userEmail": "ada@acme.example", "rules": [],
    });
    c.ok(
        "graft.profile.save",
        json!({ "root": CROFT_ROOT, "profile": profile }),
    )
    .await;
    c.ok(
        "graft.profile.pin",
        json!({ "root": CROFT_ROOT, "id": "work" }),
    )
    .await;
    // The pinned profile has no account yet; the Default's is not lent to it.
    let work = c.ok("graft.hosting.account", at.clone()).await;
    assert_eq!(work["signedIn"], false);
    let signed = c
        .ok(
            "graft.hosting.signIn",
            json!({ "root": CROFT_ROOT, "token": OTHER_TOKEN }),
        )
        .await;
    assert_eq!(signed["login"], "ada");
    let stored: Value = serde_json::from_str(&c.vault["github-token"]).unwrap();
    assert_eq!(stored, json!({ "default": TOKEN, "work": OTHER_TOKEN }));

    c.ok("graft.profile.pin", json!({ "root": CROFT_ROOT }))
        .await;
    assert_eq!(
        c.ok("graft.hosting.account", at.clone()).await["login"],
        "octocat"
    );
    c.ok(
        "graft.profile.delete",
        json!({ "root": CROFT_ROOT, "id": "work" }),
    )
    .await;
    assert_eq!(c.vault.get("github-token").map(String::as_str), Some(TOKEN));
    assert_no_token(&c, &[TOKEN, OTHER_TOKEN]);
}

#[tokio::test]
async fn an_agent_worktree_is_made_and_listed_with_its_work() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("agents");
    repo.commit("init", |t| t.file("a.txt", "one\n"));
    client.open(&repo).await;
    let r = root(&repo);

    let made = client
        .ok(
            "graft.agents.new",
            json!({ "root": r, "base": "main", "branch": "agent/one" }),
        )
        .await;
    let folder = std::path::PathBuf::from(made["path"].as_str().unwrap());
    std::fs::write(folder.join("a.txt"), "one\ntwo\n").unwrap();

    let list = client.ok("graft.agents.list", json!({ "root": r })).await;
    let agent = &list["agents"][0];
    assert_eq!(agent["branch"], "agent/one");
    assert_eq!(agent["base"], "main");
    assert_eq!(agent["commits"], 0);
    assert_eq!(agent["files"][0]["path"], "a.txt");
    assert_eq!(agent["files"][0]["additions"], 1);
    assert_eq!(agent["files"][0]["overlaps"], false);
}

#[tokio::test]
async fn a_review_rejects_hunks_and_keeps_comments() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("review");
    let base: String = (1..=30).map(|i| format!("line {i}\n")).collect();
    repo.commit("init", |t| t.file("a.txt", &base));
    client.open(&repo).await;
    let r = root(&repo);
    let made = client
        .ok(
            "graft.agents.new",
            json!({ "root": r, "base": "main", "branch": "agent/one" }),
        )
        .await;
    let tree = made["path"].as_str().unwrap().to_owned();
    let folder = std::path::PathBuf::from(&tree);
    client.ok("graft.open", json!({ "root": tree })).await;

    // One hunk committed by the agent, another not.
    std::fs::write(folder.join("a.txt"), base.replace("line 2\n", "two\n")).unwrap();
    sandbox.git(&folder, &["commit", "-qam", "two"]);
    let both = base
        .replace("line 2\n", "two\n")
        .replace("line 28\n", "twenty-eight\n");
    std::fs::write(folder.join("a.txt"), &both).unwrap();

    let since = made["agents"][0]["mergeBase"].as_str().unwrap();
    let committed = client
        .ok(
            "graft.diff",
            json!({ "root": tree, "path": "a.txt", "side": { "since": since } }),
        )
        .await;
    let hunk = committed["hunks"][0]["id"].as_str().unwrap();
    client
        .ok(
            "graft.hunk.revert",
            json!({ "root": tree, "path": "a.txt", "hunk": hunk, "since": since }),
        )
        .await;
    let now = std::fs::read_to_string(folder.join("a.txt")).unwrap();
    assert!(
        now.contains("line 2\n") && now.contains("twenty-eight\n"),
        "{now}"
    );

    let loose = client
        .ok(
            "graft.diff",
            json!({ "root": tree, "path": "a.txt", "side": "worktree" }),
        )
        .await;
    let second = loose["hunks"][1]["id"].as_str().unwrap();
    client
        .ok(
            "graft.hunk.revert",
            json!({ "root": tree, "path": "a.txt", "hunk": second }),
        )
        .await;
    let now = std::fs::read_to_string(folder.join("a.txt")).unwrap();
    assert_eq!(now, base);

    let added = client
        .ok(
            "graft.review.add",
            json!({ "root": r, "branch": "agent/one", "path": "a.txt", "line": 2, "text": "why?" }),
        )
        .await;
    assert_eq!(added["comments"][0]["text"], "why?");
    // The worktree reads the same list: it is in the common git folder.
    let seen = client
        .ok("graft.review.list", json!({ "root": tree }))
        .await;
    assert_eq!(seen["comments"][0]["id"], 1);
    let done = client
        .ok("graft.review.resolve", json!({ "root": r, "id": 1 }))
        .await;
    assert_eq!(done["comments"][0]["resolved"], true);
}

#[tokio::test]
async fn pipelines_are_listed_opened_and_acted_on() {
    let sandbox = Sandbox::new();
    let mut c = signed_in_reader(&sandbox).await;
    let run = json!({ "id": 9, "name": "CI", "display_title": "Add preview", "run_number": 4,
        "head_branch": "feat/x", "head_sha": "abc", "event": "push", "actor": { "login": "wiki" },
        "status": "completed", "conclusion": "failure", "html_url": "https://github.com/srctool/graft/actions/runs/9",
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:01:00Z" });
    let route = |needle: &str, body: Value| (needle.to_owned(), 200, vec![], body);
    c.routes.extend([
        route(
            "/check-runs/7/annotations",
            json!([{ "annotation_level": "failure", "path": "src/a.rs", "start_line": 3, "message": "boom" }]),
        ),
        route(
            "/actions/runs/9/jobs",
            json!({ "jobs": [{ "id": 7, "name": "test", "status": "completed", "conclusion": "failure",
                "started_at": "2026-01-01T00:00:00Z", "completed_at": "2026-01-01T00:00:30Z",
                "html_url": "https://github.com/x", "steps": [{ "name": "cargo test", "status": "completed",
                "conclusion": "failure" }] }] }),
        ),
        route("/actions/runs/9/rerun-failed-jobs", json!({})),
        route("/actions/runs/9", run.clone()),
        route(
            "/actions/runs?per_page=30&branch=feat%2Fx",
            json!({ "workflow_runs": [run] }),
        ),
        route(
            "/actions/workflows/2/dispatches",
            json!({}),
        ),
        route(
            "/actions/workflows?",
            json!({ "workflows": [{ "id": 2, "name": "CI", "path": ".github/workflows/ci.yml" }] }),
        ),
        route(
            "/contents/.github/workflows/ci.yml",
            json!("on:\n  workflow_dispatch:\n    inputs:\n      target:\n        required: true\n"),
        ),
    ]);

    let list = c
        .ok(
            "graft.pipelines.list",
            json!({ "repo": ghr(), "branch": "feat/x" }),
        )
        .await;
    assert_eq!(list["pipelines"][0]["state"], "failure");
    assert_eq!(list["workflows"][0]["id"], 2);
    let got = c
        .ok("graft.pipelines.get", json!({ "repo": ghr(), "id": 9 }))
        .await;
    assert_eq!(got["jobs"][0]["seconds"], 30);
    assert_eq!(got["annotations"][0]["line"], 3);
    c.ok(
        "graft.pipelines.act",
        json!({ "repo": ghr(), "id": 9, "action": "rerunFailed" }),
    )
    .await;
    let inputs = c
        .ok(
            "graft.pipelines.inputs",
            json!({ "repo": ghr(), "path": ".github/workflows/ci.yml", "ref": "main" }),
        )
        .await;
    assert_eq!(inputs["inputs"][0]["name"], "target");
    c.ok(
        "graft.pipelines.dispatch",
        json!({ "repo": ghr(), "workflow": 2, "ref": "main", "inputs": { "target": "here" } }),
    )
    .await;
}

#[tokio::test]
async fn blame_and_file_history_follow_a_rename() {
    let sandbox = Sandbox::new();
    let mut client = Client::start(&sandbox, quick()).await;
    let repo = sandbox.repo("blame");
    repo.commit("one", |t| t.file("old.txt", "a\nb\nc\n"));
    repo.git(&["mv", "old.txt", "new.txt"]);
    repo.git(&["commit", "-qm", "two"]);
    repo.commit("three", |t| t.file("new.txt", "a\nb\nC\n"));
    repo.commit("bin", |t| t.file("bin", b"a\0b".as_slice()));
    client.open(&repo).await;
    let r = root(&repo);

    let blame = client
        .ok("graft.blame", json!({ "root": r, "path": "new.txt" }))
        .await;
    check(&client.schema, "BlameResult", &blame, "blame");
    assert_eq!(blame["lines"][0]["path"], "old.txt");
    assert_eq!(blame["lines"][2]["previous"]["path"], "new.txt");
    assert_eq!(blame["commits"][0]["subject"], "one");

    let history = client
        .ok("graft.fileHistory", json!({ "root": r, "path": "new.txt" }))
        .await;
    check(&client.schema, "FileHistoryResult", &history, "history");
    assert_eq!(history["commits"].as_array().unwrap().len(), 3);
    assert_eq!(history["commits"][1]["status"], "R");
    assert_eq!(history["commits"][1]["previousPath"], "old.txt");

    let binary = client
        .err("graft.blame", json!({ "root": r, "path": "bin" }))
        .await;
    assert_eq!(binary["data"]["code"], "GRAFT-S-FILE-BINARY");
    let unknown = client
        .err(
            "graft.blame",
            json!({ "root": r, "path": "new.txt", "rev": "nope" }),
        )
        .await;
    assert_eq!(unknown["data"]["code"], "GIT-R-REF-NOTFOUND");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clone_and_a_new_repository_take_the_chosen_profile() {
    let sandbox = Sandbox::new();
    let server = Server::new(sandbox.runner().clone(), quick());
    server.keep_profiles(
        sandbox.home().join(".config/graft"),
        sandbox.global_config().to_owned(),
    );
    let mut client = Client::serving(server, None);
    let origin = sandbox.repo("origin");
    origin.commit("one", |t| t.file("a.txt", "a\n"));
    let at = root(&origin);
    client.open(&origin).await;
    let profile = json!({
        "name": "Work", "userName": "Work Person", "userEmail": "work@example.invalid",
        "cloneFolder": "~/work",
    });
    client
        .ok(
            "graft.profile.save",
            json!({ "root": at, "profile": profile }),
        )
        .await;

    let start = client.ok("graft.clone.defaults", json!({})).await;
    assert_eq!(start["profiles"][0]["cloneFolder"], "~/work");
    assert!(start["gitignores"].as_array().unwrap().len() > 10);

    let email = |folder: &Path| {
        let args = ["config", "--local", "--get", "include.path"];
        let command = graft_core::git::GitCommand::read(args);
        let out = sandbox
            .runner()
            .run(&command, folder, &graft_core::git::CancelToken::new())
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    let copy = sandbox.work_dir().join("copy");
    let made = client
        .ok(
            "graft.clone",
            json!({ "url": origin.path(), "folder": copy, "profile": "work" }),
        )
        .await;
    assert_eq!(made["folder"], json!(copy));
    assert!(email(&copy).contains("profile.gitconfig"));

    let new = sandbox.work_dir().join("new");
    let options = json!({ "readme": true, "firstCommit": true });
    client
        .ok(
            "graft.init",
            json!({ "folder": new, "profile": "work", "options": options }),
        )
        .await;
    let args = ["log", "--format=%ae"];
    let out = sandbox
        .runner()
        .run(
            &graft_core::git::GitCommand::read(args),
            &new,
            &graft_core::git::CancelToken::new(),
        )
        .unwrap();
    assert_eq!(out.stdout, b"work@example.invalid\n");

    let taken = client
        .err(
            "graft.clone",
            json!({ "url": origin.path(), "folder": copy }),
        )
        .await;
    assert_eq!(code(&taken), "GIT-R-CLONE-NOTEMPTY");
    let secret = "https://me:hunter2@127.0.0.1:1/x";
    let failed = client
        .err(
            "graft.clone",
            json!({ "url": secret, "folder": sandbox.work_dir().join("no") }),
        )
        .await;
    assert!(!failed.to_string().contains("hunter2"), "{failed}");
}
