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

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use graft_hosting::error::HostError;
use graft_hosting::github;
use graft_hosting::github_client::GitHubState;
use graft_hosting::http::{HttpClient, HttpError, HttpRequest, HttpResponse};
use graft_hosting::model::Person;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{RpcError, HOSTING_UNUSABLE};
use crate::server::{Context, HostFailure, Server, TOPIC_PREFIX};

/// The keychain name the manifest declares in `permissions.secrets`.
pub(crate) const SECRET: &str = "github-token";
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
    /// What the GitHub client keeps between requests (cached answers, the rate limit).
    #[allow(dead_code)] // read by the methods of S1b-10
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
}

/// An empty parameter object (`{}`) or none.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct NoParams {}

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

    /// Reads the keychain once per run, and checks what it holds.
    async fn load_account(&self) -> Result<(), RpcError> {
        if self.hosting.state.lock().unwrap().loaded {
            return Ok(());
        }
        let stored = self
            .keychain("secrets.get", json!({ "name": SECRET }))
            .await?;
        let token = stored
            .get("value")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .map(|t| Secret(t.to_owned()));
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

    /// Whether the GitHub CLI is installed and signed in to github.com. It prints no token for this.
    async fn probe_gh(&self) -> bool {
        let program = self.gh_program();
        tokio::task::spawn_blocking(move || {
            gh_command(&program, &["auth", "status", "--hostname", "github.com"])
                .map(|out| out.status.success())
                .unwrap_or(false)
        })
        .await
        .unwrap_or(false)
    }

    pub(crate) async fn hosting_account(self: &Arc<Self>, _p: NoParams) -> Result<Value, RpcError> {
        self.load_account().await?;
        Ok(account_json(&self.hosting.state.lock().unwrap()))
    }

    pub(crate) async fn hosting_sign_in(
        self: &Arc<Self>,
        p: SignInParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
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
        self.keychain(
            "secrets.set",
            json!({ "name": SECRET, "value": token.expose() }),
        )
        .await?;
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
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        self.keychain("secrets.delete", json!({ "name": SECRET }))
            .await?;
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

    /// The signed-in token, for the GitHub client (S1b-9): `None` when signed out.
    #[allow(dead_code)]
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
#[allow(dead_code)] // used by the methods of S1b-10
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
