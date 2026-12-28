// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The hosting account: who is signed in to GitHub, and how.
//!
//! The token lives in Croft's keychain (`secrets`, the name `github-token`) and nowhere else: Graft keeps no
//! file with it, and it goes into no method result, no event, no error and no log line (Threat Model T8). It
//! is read back from the keychain once per run, kept in memory as a [`Secret`] that prints nothing, and sent
//! only in the `Authorization` header of a request to `api.github.com` that Croft makes for us (`http.request`).
//!
//! Two ways to sign in, both ending in the same keychain entry: a personal access token the user types once, or
//! the token of the GitHub CLI (`gh auth token`) when `gh` is installed and signed in. Either is checked with
//! `GET /user` before it is stored.
//!
//! Each profile has its own account: the one in use is that of the profile git applies to the repository a view
//! asks about. The one keychain entry holds the Default's token as it is, or, once another profile signs in, a
//! JSON object of profile id to token.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use graft_core::git::{CancelToken, GitCommand};
use graft_core::profile::Repository;
use graft_hosting::error::HostError;
use graft_hosting::github;
use graft_hosting::github_client::{Filter, GitHubClient, GitHubState, ListOptions, Listing};
use graft_hosting::http::{HttpClient, HttpError, HttpRequest, HttpResponse};
use graft_hosting::model::Person;
use graft_hosting::model::{HostedRepo, RateLimit};
use graft_hosting::remote::choose_remote;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{RpcError, HOSTING_UNUSABLE};
use crate::methods::read;
use crate::server::{Context, HostFailure, Server, TOPIC_PREFIX};

/// The keychain name the manifest declares in `permissions.secrets`.
pub(crate) const SECRET: &str = "github-token";
/// The profile without a profile file: the user's own git identity.
const DEFAULT: &str = "default";
const API: &str = "https://api.github.com";
/// A request to GitHub may take a while; Croft's own limit is 30 s.
const HTTP_TIMEOUT: Duration = Duration::from_secs(40);

/// A token. It has no `Debug` text, no `Display` and no `Serialize`, so it cannot reach a message by accident.
pub(crate) struct Secret(String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

impl Secret {
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

#[derive(Default)]
struct State {
    /// The keychain was read this run.
    loaded: bool,
    token: Option<Secret>,
    account: Option<Person>,
    /// A token is stored but GitHub refused it (revoked or expired).
    rejected: bool,
    /// Whether `gh` is installed and signed in; looked at once, again after a sign-out.
    gh_available: Option<bool>,
}

#[derive(Default)]
pub(crate) struct Hosting {
    state: Mutex<State>,
    /// The profile whose account `state` is, and the others' as they were left.
    profiles: Mutex<(Option<String>, HashMap<String, State>)>,
    /// What the GitHub client keeps between requests (cached answers, the rate limit).
    pub(crate) github: GitHubState,
    /// The GitHub CLI to run; `gh` unless a test says another.
    gh: Mutex<Option<PathBuf>>,
}

impl Server {
    /// Names the program that stands for `gh`. For tests; the sidecar runs `gh` from the search path otherwise.
    #[doc(hidden)]
    pub fn set_gh_program(&self, program: PathBuf) {
        *self.hosting.gh.lock().unwrap() = Some(program);
    }

    fn gh_program(&self) -> PathBuf {
        self.hosting
            .gh
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| PathBuf::from("gh"))
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SignInParams {
    /// A personal access token typed by the user.
    #[serde(default)]
    pub token: Option<String>,
    /// `gh`: take the token of the GitHub CLI instead.
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub root: Option<String>,
}

/// The repository a view asks about, which picks the profile; none keeps the one in use.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct AccountParams {
    #[serde(default)]
    pub root: Option<String>,
}

/// The tokens in the keychain entry, by profile.
fn tokens(stored: &str) -> BTreeMap<String, String> {
    if stored.starts_with('{') {
        serde_json::from_str(stored).unwrap_or_default()
    } else if stored.is_empty() {
        BTreeMap::new()
    } else {
        BTreeMap::from([(DEFAULT.to_owned(), stored.to_owned())])
    }
}

fn unusable(code: &str, message: &str) -> RpcError {
    RpcError::new(HOSTING_UNUSABLE, code, message)
}

/// A token is letters, digits, `_` and `-`, between 20 and 255 of them: every shape GitHub issues (`ghp_…`,
/// `github_pat_…`, the 40 hex digits of a classic one, `gho_…`). Anything else is not sent anywhere.
fn well_formed(token: &str) -> bool {
    (20..=255).contains(&token.len())
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// GitHub's API through the host. It makes no request of its own.
pub(crate) struct HostHttp<'a>(pub(crate) &'a Server);

impl HttpClient for HostHttp<'_> {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
        let mut params = json!({
            "method": request.method,
            "url": request.url,
            "headers": request.headers.iter().cloned().collect::<std::collections::BTreeMap<_, _>>(),
            "timeoutMs": HTTP_TIMEOUT.as_millis() as u64,
        });
        if let Some(body) = &request.body {
            params["body"] = json!({ "data": STANDARD.encode(body), "encoding": "base64" });
        }
        let reply = self
            .0
            .host_request(
                "http.request",
                params,
                HTTP_TIMEOUT + Duration::from_secs(5),
            )
            .await
            .map_err(|failure| match failure.code {
                // Croft's own words: the host is not allowed, or the user said no.
                Some(-32000) => HttpError::Denied("Croft did not allow the request".to_owned()),
                Some(-32800) => HttpError::Cancelled,
                // The message may say why (timeout, TLS); it never holds what we sent.
                _ => HttpError::Network(failure.message),
            })?;
        let status = reply
            .get("status")
            .and_then(Value::as_u64)
            .and_then(|s| u16::try_from(s).ok())
            .ok_or_else(|| HttpError::Network("the host's answer has no status".to_owned()))?;
        let headers = reply
            .get("headers")
            .and_then(Value::as_object)
            .map(|map| {
                map.iter()
                    .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_owned())))
                    .collect()
            })
            .unwrap_or_default();
        let body = match reply.get("body") {
            Some(body) if body.get("encoding").and_then(Value::as_str) == Some("base64") => {
                STANDARD
                    .decode(body.get("data").and_then(Value::as_str).unwrap_or(""))
                    .map_err(|_| HttpError::Network("the host's body is not base64".to_owned()))?
            }
            Some(body) => body
                .get("data")
                .and_then(Value::as_str)
                .unwrap_or("")
                .as_bytes()
                .to_vec(),
            None => Vec::new(),
        };
        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}

fn account_json(state: &State) -> Value {
    json!({
        "signedIn": state.account.is_some(),
        "login": state.account.as_ref().map(|a| a.login.clone()),
        "avatarUrl": state.account.as_ref().and_then(|a| a.avatar_url.clone()),
        "tokenRejected": state.rejected,
        "ghAvailable": state.gh_available.unwrap_or(false),
    })
}

impl Server {
    /// `GET /user` with `token`: who it belongs to.
    async fn verify(&self, token: &Secret) -> Result<Person, RpcError> {
        let request = HttpRequest::get(&format!("{API}/user"))
            .with_header("Authorization", &format!("Bearer {}", token.expose()))
            .with_header("Accept", "application/vnd.github+json")
            .with_header("X-GitHub-Api-Version", "2022-11-28")
            .with_header("User-Agent", "Graft");
        let response = HostHttp(self)
            .send(request)
            .await
            .map_err(|error| match error {
                HttpError::Denied(_) => unusable(
                    "GRAFT-S-HOSTING-DENIED",
                    "Croft did not allow Graft to reach api.github.com.",
                ),
                HttpError::Cancelled => RpcError::cancelled(),
                HttpError::Network(_) => unusable(
                    "GRAFT-S-HOSTING-NETWORK",
                    "Could not reach GitHub. Check the connection and try again.",
                ),
            })?;
        match response.status {
            200 => {
                let json = response.json().map_err(|_| {
                    unusable(
                        "GRAFT-S-HOSTING-GITHUB",
                        "GitHub answered with something Graft did not understand.",
                    )
                })?;
                github::account(&json).map_err(|_| {
                    unusable(
                        "GRAFT-S-HOSTING-GITHUB",
                        "GitHub answered with something Graft did not understand.",
                    )
                })
            }
            401 => Err(unusable(
                "GRAFT-S-HOSTING-BADTOKEN",
                "GitHub did not accept that token. It may be wrong, expired or revoked.",
            )),
            status => Err(unusable(
                "GRAFT-S-HOSTING-GITHUB",
                &format!("GitHub answered with status {status}."),
            )
            .with("status", json!(status))),
        }
    }

    async fn keychain(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        self.host_request(method, params, Duration::from_secs(10))
            .await
            .map_err(|_: HostFailure| {
                unusable(
                    "GRAFT-S-HOSTING-NOKEYCHAIN",
                    "Graft could not reach the system keychain.",
                )
            })
    }

    /// The profile whose account is in use.
    fn profile(&self) -> String {
        let profiles = self.hosting.profiles.lock().unwrap();
        profiles.0.clone().unwrap_or_else(|| DEFAULT.to_owned())
    }

    /// Makes the account of the profile git applies in `root` the one in use.
    pub(crate) async fn use_account_of(&self, root: Option<&str>) -> Result<(), RpcError> {
        let Some(root) = root else {
            return Ok(());
        };
        let folder = self.resolve_root(root).await?;
        let Some(store) = self.profiles.get().cloned() else {
            return Ok(());
        };
        let runner = self.sessions.runner().clone();
        let id = tokio::task::spawn_blocking(move || {
            store.with(|profiles| {
                let cancel = CancelToken::new();
                let repository = Repository {
                    runner: &runner,
                    cwd: &folder,
                    cancel: &cancel,
                };
                repository.identity(profiles).profile
            })
        })
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| DEFAULT.to_owned());
        let mut profiles = self.hosting.profiles.lock().unwrap();
        let current = profiles.0.clone().unwrap_or_else(|| DEFAULT.to_owned());
        if current != id {
            let mut state = self.hosting.state.lock().unwrap();
            let next = profiles.1.remove(&id).unwrap_or_default();
            let left = std::mem::replace(&mut *state, next);
            profiles.1.insert(current, left);
            profiles.0 = Some(id);
            self.hosting.github.clear();
        }
        Ok(())
    }

    async fn stored_tokens(&self) -> Result<BTreeMap<String, String>, RpcError> {
        let stored = self
            .keychain("secrets.get", json!({ "name": SECRET }))
            .await?;
        Ok(tokens(
            stored.get("value").and_then(Value::as_str).unwrap_or(""),
        ))
    }

    /// Stores or removes one profile's token, leaving the others'.
    async fn keep_token(&self, profile: &str, token: Option<&Secret>) -> Result<(), RpcError> {
        let mut all = self.stored_tokens().await?;
        match token {
            Some(token) => all.insert(profile.to_owned(), token.expose().to_owned()),
            None => all.remove(profile),
        };
        if all.is_empty() {
            self.keychain("secrets.delete", json!({ "name": SECRET }))
                .await?;
            return Ok(());
        }
        let value = match all.get(DEFAULT) {
            // Alone, the Default's stays as earlier versions wrote it.
            Some(only) if all.len() == 1 => only.clone(),
            _ => serde_json::to_string(&all).map_err(|_| RpcError::internal("hosting tokens"))?,
        };
        self.keychain("secrets.set", json!({ "name": SECRET, "value": value }))
            .await?;
        Ok(())
    }

    /// A deleted profile's token goes with it.
    pub(crate) async fn forget_account(&self, profile: &str) -> Result<(), RpcError> {
        self.hosting.profiles.lock().unwrap().1.remove(profile);
        if self.stored_tokens().await?.contains_key(profile) {
            self.keep_token(profile, None).await?;
        }
        Ok(())
    }

    /// Reads the keychain once per run, and checks what it holds.
    async fn load_account(&self) -> Result<(), RpcError> {
        if self.hosting.state.lock().unwrap().loaded {
            return Ok(());
        }
        let profile = self.profile();
        let token = self.stored_tokens().await?.remove(&profile).map(Secret);
        let (account, rejected) = match &token {
            None => (None, false),
            Some(token) => match self.verify(token).await {
                Ok(person) => (Some(person), false),
                Err(error) if error.data["code"] == "GRAFT-S-HOSTING-BADTOKEN" => (None, true),
                // Offline or refused: not loaded, so the next look tries again.
                Err(error) => return Err(error),
            },
        };
        let gh = self.probe_gh().await;
        let mut state = self.hosting.state.lock().unwrap();
        state.loaded = true;
        state.token = if rejected { None } else { token };
        state.account = account;
        state.rejected = rejected;
        state.gh_available = Some(gh);
        Ok(())
    }

    /// Whether the GitHub CLI is installed and has a token for github.com. `gh auth token` answers from its own
    /// files with no network (`gh auth status` asks GitHub, which can hang offline); the output is looked at for
    /// being there and dropped at once, never kept, logged or sent.
    async fn probe_gh(&self) -> bool {
        let program = self.gh_program();
        tokio::task::spawn_blocking(move || {
            gh_command(&program, &["auth", "token", "--hostname", "github.com"])
                .map(|out| out.status.success() && !out.stdout.iter().all(u8::is_ascii_whitespace))
                .unwrap_or(false)
        })
        .await
        .unwrap_or(false)
    }

    pub(crate) async fn hosting_account(
        self: &Arc<Self>,
        p: AccountParams,
    ) -> Result<Value, RpcError> {
        self.use_account_of(p.root.as_deref()).await?;
        self.load_account().await?;
        Ok(account_json(&self.hosting.state.lock().unwrap()))
    }

    pub(crate) async fn hosting_sign_in(
        self: &Arc<Self>,
        p: SignInParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.use_account_of(p.root.as_deref()).await?;
        let token = match (p.source.as_deref(), p.token) {
            (Some("gh"), _) => {
                let program = self.gh_program();
                let from_gh = tokio::task::spawn_blocking(move || {
                    gh_command(&program, &["auth", "token", "--hostname", "github.com"])
                })
                .await
                .ok()
                .and_then(Result::ok)
                .filter(|out| out.status.success())
                .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_owned());
                match from_gh {
                    Some(token) if well_formed(&token) => Secret(token),
                    _ => {
                        return Err(unusable(
                            "GRAFT-S-HOSTING-NOGH",
                            "The GitHub CLI is not installed or is not signed in to github.com. Run `gh auth login`, or paste a token.",
                        ))
                    }
                }
            }
            (Some(other), _) => {
                return Err(RpcError::params(format!("source is gh, not {other}")));
            }
            (None, Some(token)) => {
                let token = token.trim().to_owned();
                if !well_formed(&token) {
                    // Not echoed: what was typed may be half a token.
                    return Err(unusable(
                        "GRAFT-S-HOSTING-BADTOKEN",
                        "That does not look like a GitHub token. Paste the whole token, with no spaces.",
                    ));
                }
                Secret(token)
            }
            (None, None) => return Err(RpcError::params("a token or a source is needed")),
        };
        let person = self.verify(&token).await?;
        self.keep_token(&self.profile(), Some(&token)).await?;
        let gh = self.probe_gh().await;
        let result = {
            let mut state = self.hosting.state.lock().unwrap();
            *state = State {
                loaded: true,
                token: Some(token),
                account: Some(person),
                rejected: false,
                gh_available: Some(gh),
            };
            account_json(&state)
        };
        self.hosting.github.clear();
        self.publish_hosting(ctx, &result);
        Ok(result)
    }

    pub(crate) async fn hosting_sign_out(
        self: &Arc<Self>,
        p: AccountParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.use_account_of(p.root.as_deref()).await?;
        self.keep_token(&self.profile(), None).await?;
        let gh = self.probe_gh().await;
        let result = {
            let mut state = self.hosting.state.lock().unwrap();
            *state = State {
                loaded: true,
                gh_available: Some(gh),
                ..State::default()
            };
            account_json(&state)
        };
        self.hosting.github.clear();
        self.publish_hosting(ctx, &result);
        Ok(result)
    }

    /// Tells the views the account changed, so each reads it again.
    fn publish_hosting(&self, ctx: &Context, account: &Value) {
        let payload = json!({
            "signedIn": account["signedIn"],
            "login": account["login"],
        });
        ctx.notify_request(
            "events.publish",
            json!({ "topic": format!("{TOPIC_PREFIX}hostingChanged"), "payload": payload }),
        );
    }

    /// The signed-in token, for the GitHub client: `None` when signed out.
    pub(crate) fn hosting_token(&self) -> Option<String> {
        self.hosting
            .state
            .lock()
            .unwrap()
            .token
            .as_ref()
            .map(|t| t.expose().to_owned())
    }
}

/// A hosting failure as the error a view receives: one code family, a sentence that says what to do, and the
/// moment the allowance renews when GitHub said. It holds nothing of the request.
pub(crate) fn host_error(error: &HostError) -> RpcError {
    if matches!(error, HostError::Cancelled) {
        return RpcError::cancelled();
    }
    let mut out = unusable(error.code(), &error.message());
    match error {
        HostError::RateLimited {
            resets_at: Some(at),
        } => out = out.with("resetsAt", json!(at)),
        HostError::Forbidden { sso } => out = out.with("sso", json!(sso)),
        HostError::Status(status) => out = out.with("status", json!(status)),
        _ => {}
    }
    out
}

/// Runs the GitHub CLI with a cleaned environment: where its own sign-in lives (`HOME`, its config folder) and
/// nothing else, no prompt, no color, and no token variable of ours.
fn gh_command(program: &PathBuf, args: &[&str]) -> std::io::Result<std::process::Output> {
    let mut command = Command::new(program);
    command
        .args(args)
        .env_clear()
        .env("GH_PROMPT_DISABLED", "1")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for name in [
        "PATH",
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_CONFIG_HOME",
        "GH_CONFIG_DIR",
        "SYSTEMROOT",
        "TMPDIR",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command.output()
}

// ------------------------------------------------------------------------------------- reading GitHub

/// A repository as a request names it. Only github.com and plain names are served.
#[derive(Debug, Deserialize)]
pub(crate) struct RepoParam {
    host: String,
    owner: String,
    name: String,
}

impl RepoParam {
    pub(crate) fn resolve(&self) -> Result<HostedRepo, RpcError> {
        let plain = |t: &str| {
            !t.is_empty()
                && t.len() <= 100
                && t.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        };
        if !self.host.eq_ignore_ascii_case(github::HOST)
            || !plain(&self.owner)
            || !plain(&self.name)
        {
            return Err(RpcError::params(
                "repo is a github.com repository: host, owner, name",
            ));
        }
        Ok(HostedRepo::new(&self.host, &self.owner, &self.name))
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct RootOnly {
    root: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListParams {
    repo: RepoParam,
    #[serde(default)]
    listing: Option<String>,
    #[serde(default)]
    filter: Option<String>,
    #[serde(default)]
    after: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RepoParams {
    repo: RepoParam,
}

#[derive(Debug, Deserialize)]
pub(crate) struct BoardParams {
    repo: RepoParam,
    id: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct NumberParams {
    repo: RepoParam,
    number: u64,
}

#[derive(Debug, Deserialize)]
pub(crate) struct PagedParams {
    repo: RepoParam,
    number: u64,
    #[serde(default)]
    after: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct HostedFileParams {
    repo: RepoParam,
    path: String,
    #[serde(rename = "ref")]
    reference: String,
}

fn listing_of(text: Option<&str>) -> Result<Listing, RpcError> {
    match text.unwrap_or("open") {
        "open" => Ok(Listing::Open),
        "closed" => Ok(Listing::Closed),
        "all" => Ok(Listing::All),
        _ => Err(RpcError::params("listing is open, closed or all")),
    }
}

fn filter_of(text: Option<&str>, pulls: bool) -> Result<Filter, RpcError> {
    match (text.unwrap_or("all"), pulls) {
        ("all", _) => Ok(Filter::All),
        ("author", _) => Ok(Filter::Author),
        ("reviewRequested", true) => Ok(Filter::ReviewRequested),
        ("assigned", false) => Ok(Filter::Assigned),
        _ => Err(RpcError::params(if pulls {
            "filter is all, author or reviewRequested"
        } else {
            "filter is all, author or assigned"
        })),
    }
}

/// The page number a request continues from: the `next` of the page before, or the first.
fn page_of(after: Option<&str>) -> Result<u32, RpcError> {
    match after {
        None => Ok(1),
        Some(text) => text
            .parse::<u32>()
            .ok()
            .filter(|n| (1..=1000).contains(n))
            .ok_or_else(|| RpcError::params("after is a page number")),
    }
}

fn rate_json(rate: Option<RateLimit>) -> Value {
    rate.map_or(
        Value::Null,
        |r| json!({ "limit": r.limit, "remaining": r.remaining, "resetsAt": r.resets_at }),
    )
}

impl Server {
    /// The token for a read, after the keychain was looked at: `SignedOut` when there is none.
    pub(crate) async fn reading_token(&self) -> Result<String, RpcError> {
        self.load_account().await?;
        self.hosting_token()
            .ok_or_else(|| host_error(&HostError::SignedOut))
    }

    /// A failed read as the error a view gets. A token GitHub refuses ends the sign-in: the account reads as
    /// signed out with `tokenRejected`, and the views are told.
    pub(crate) fn read_failed(&self, error: &HostError, ctx: &Context) -> RpcError {
        if matches!(error, HostError::SignedOut) {
            let changed = {
                let mut state = self.hosting.state.lock().unwrap();
                let had = state.token.is_some();
                if had {
                    state.token = None;
                    state.account = None;
                    state.rejected = true;
                }
                had
            };
            if changed {
                self.hosting.github.clear();
                let result = account_json(&self.hosting.state.lock().unwrap());
                self.publish_hosting(ctx, &result);
            }
        }
        host_error(error)
    }

    pub(crate) fn login(&self) -> Option<String> {
        self.hosting
            .state
            .lock()
            .unwrap()
            .account
            .as_ref()
            .map(|a| a.login.clone())
    }

    /// An answer with the allowance as of the last request beside it.
    pub(crate) fn with_rate<T: serde::Serialize>(&self, value: &T) -> Result<Value, RpcError> {
        let mut out =
            serde_json::to_value(value).map_err(|_| RpcError::internal("hosting answer"))?;
        out["rateLimit"] = rate_json(self.hosting.github.rate_limit());
        Ok(out)
    }

    pub(crate) async fn hosting_repo(
        self: &Arc<Self>,
        p: RootOnly,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        self.use_account_of(Some(&p.root)).await?;
        let urls = read(session, ctx, |w| {
            // No remotes at all makes `git config` exit 1: that is an empty list.
            let out = w.run(&GitCommand::read([
                "config",
                "-z",
                "--get-regexp",
                r"^remote\..*\.url$",
            ]));
            Ok(out
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                .unwrap_or_default())
        })
        .await?;
        let remotes: Vec<(String, String)> = urls
            .split('\0')
            .filter_map(|entry| {
                let (key, url) = entry.split_once('\n')?;
                let name = key.strip_prefix("remote.")?.strip_suffix(".url")?;
                Some((name.to_owned(), url.to_owned()))
            })
            .collect();
        let remote = choose_remote(
            remotes.iter().map(|(n, u)| (n.as_str(), u.as_str())),
            github::HOST,
        );
        let mut target = remote.clone();
        let mut default_branch = None;
        if let Some(remote) = &remote {
            // A fork lists its parent's pull requests. Signed out, or offline, the remote itself stands.
            if let Ok(token) = self.reading_token().await {
                let http = HostHttp(self);
                let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
                match client.repo_info(remote).await {
                    Ok(info) => {
                        target = Some(info.target().clone());
                        default_branch = Some(info.default_branch);
                    }
                    Err(HostError::SignedOut) => {
                        return Err(self.read_failed(&HostError::SignedOut, ctx))
                    }
                    Err(_) => {}
                }
            }
        }
        let mut out = self.with_rate(&json!({ "remote": remote, "target": target }))?;
        out["defaultBranch"] = json!(default_branch);
        Ok(out)
    }

    pub(crate) async fn pulls_list(
        self: &Arc<Self>,
        p: ListParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let repo = p.repo.resolve()?;
        let listing = listing_of(p.listing.as_deref())?;
        let filter = filter_of(p.filter.as_deref(), true)?;
        let token = self.reading_token().await?;
        let login = self.login();
        let http = HostHttp(self);
        let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
        let options = ListOptions {
            listing,
            filter,
            login: login.as_deref(),
            after: p.after.as_deref(),
        };
        let page = client
            .pull_requests(&repo, options)
            .await
            .map_err(|e| self.read_failed(&e, ctx))?;
        self.with_rate(&page)
    }

    pub(crate) async fn issues_list(
        self: &Arc<Self>,
        p: ListParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let repo = p.repo.resolve()?;
        let listing = listing_of(p.listing.as_deref())?;
        let filter = filter_of(p.filter.as_deref(), false)?;
        let token = self.reading_token().await?;
        let login = self.login();
        let http = HostHttp(self);
        let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
        let options = ListOptions {
            listing,
            filter,
            login: login.as_deref(),
            after: p.after.as_deref(),
        };
        let page = client
            .issues(&repo, options)
            .await
            .map_err(|e| self.read_failed(&e, ctx))?;
        self.with_rate(&page)
    }

    pub(crate) async fn projects_list(
        self: &Arc<Self>,
        p: RepoParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let repo = p.repo.resolve()?;
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        let projects = GitHubClient::new(&http, Some(&token), &self.hosting.github)
            .projects(&repo)
            .await
            .map_err(|e| self.projects_failed(&e, ctx))?;
        self.with_rate(&json!({ "projects": projects }))
    }

    pub(crate) async fn projects_board(
        self: &Arc<Self>,
        p: BoardParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        p.repo.resolve()?;
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        let board = GitHubClient::new(&http, Some(&token), &self.hosting.github)
            .board(&p.id)
            .await
            .map_err(|e| self.projects_failed(&e, ctx))?;
        self.with_rate(&board)
    }

    /// Projects need a permission nothing else does: a refusal says which.
    fn projects_failed(&self, error: &HostError, ctx: &Context) -> RpcError {
        let mut failure = self.read_failed(error, ctx);
        if matches!(error, HostError::Forbidden { sso: false }) {
            failure.message = "Your token may not read projects. It needs the read:project permission: \
                for the GitHub CLI run `gh auth refresh -s read:project`, or use a token that has it."
                .to_owned();
        }
        failure
    }

    pub(crate) async fn pulls_get(
        self: &Arc<Self>,
        p: NumberParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let repo = p.repo.resolve()?;
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
        let detail = client
            .pull_request_detail(&repo, p.number)
            .await
            .map_err(|e| self.read_failed(&e, ctx))?;
        self.with_rate(&detail)
    }

    pub(crate) async fn issues_get(
        self: &Arc<Self>,
        p: NumberParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let repo = p.repo.resolve()?;
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
        let detail = client
            .issue_detail(&repo, p.number)
            .await
            .map_err(|e| self.read_failed(&e, ctx))?;
        self.with_rate(&detail)
    }

    pub(crate) async fn pulls_commits(
        self: &Arc<Self>,
        p: PagedParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let repo = p.repo.resolve()?;
        let page = page_of(p.after.as_deref())?;
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
        let commits = client
            .pull_commits(&repo, p.number, page)
            .await
            .map_err(|e| self.read_failed(&e, ctx))?;
        self.with_rate(&commits)
    }

    pub(crate) async fn pulls_files(
        self: &Arc<Self>,
        p: PagedParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let repo = p.repo.resolve()?;
        let page = page_of(p.after.as_deref())?;
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
        let files = client
            .pull_files(&repo, p.number, page)
            .await
            .map_err(|e| self.read_failed(&e, ctx))?;
        self.with_rate(&files)
    }

    pub(crate) async fn pulls_checks(
        self: &Arc<Self>,
        p: NumberParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let repo = p.repo.resolve()?;
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
        let (summary, checks) = client
            .pull_request_checks(&repo, p.number)
            .await
            .map_err(|e| self.read_failed(&e, ctx))?;
        self.with_rate(&json!({ "summary": summary, "checks": checks }))
    }

    pub(crate) async fn hosting_file(
        self: &Arc<Self>,
        p: HostedFileParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let repo = p.repo.resolve()?;
        if p.path.is_empty() || p.path.starts_with('/') || p.path.split('/').any(|s| s == "..") {
            return Err(RpcError::params("path is a path inside the repository"));
        }
        if p.reference.is_empty() || p.reference.contains(['\0', '\n']) {
            return Err(RpcError::params("ref is a commit or branch"));
        }
        let token = self.reading_token().await?;
        let http = HostHttp(self);
        let client = GitHubClient::new(&http, Some(&token), &self.hosting.github);
        let text = client
            .file_at(&repo, &p.path, &p.reference)
            .await
            .map_err(|e| self.read_failed(&e, ctx))?;
        let size = text.len();
        self.with_rate(&json!({ "text": text, "size": size }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hosting_failure_keeps_its_code_and_its_extra_facts_and_nothing_else() {
        let limited = host_error(&HostError::RateLimited {
            resets_at: Some(1_766_400_000),
        });
        assert_eq!(limited.code, HOSTING_UNUSABLE);
        assert_eq!(limited.data["code"], "GRAFT-S-HOSTING-RATELIMIT");
        assert_eq!(limited.data["resetsAt"], 1_766_400_000_u64);
        let sso = host_error(&HostError::Forbidden { sso: true });
        assert_eq!(sso.data["sso"], true);
        assert_eq!(
            host_error(&HostError::SignedOut).data["code"],
            "GRAFT-S-HOSTING-SIGNEDOUT"
        );
        assert_eq!(host_error(&HostError::Status(502)).data["status"], 502);
    }
}
