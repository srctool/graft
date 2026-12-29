// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! GitHub's API, read only: GraphQL for the lists and details (one round trip per screen), REST for what
//! GraphQL lacks (a pull request's patches, a file at a commit). Every request goes through an
//! [`HttpClient`]; in the sidecar that is Croft's `http.request`, so Croft's per-host approval applies.
//!
//! What lives between requests is in [`GitHubState`], which the caller keeps for the whole run: the answers
//! GitHub sent with an `ETag` (a repeat of the same REST request is conditional, and GitHub does not count a
//! `304` against the rate limit) and the rate limit read from the headers. [`GitHubState::clear`] forgets the
//! answers when the account changes, because they belong to the account that asked.
//!
//! The token is a parameter of one client, sent only as the `Authorization` header; no error, log or Debug
//! text holds it, a header or a URL.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{json, Value};

use crate::error::HostError;
use crate::github::{self, MapError};
use crate::http::{HttpClient, HttpRequest, HttpResponse};
use crate::model::{
    BranchPull, ChangeDetail, ChangeRequest, ChangedFile, Check, ChecksSummary, Commit, FileStatus,
    HostedRepo, Issue, IssueDetail, Page, RateLimit,
};

const API: &str = "https://api.github.com";
const VERSION: &str = "2022-11-28";
/// Answers kept for conditional requests; past it the oldest are forgotten all at once.
const CACHE_LIMIT: usize = 256;
/// The largest file Graft reads from the contents API (the Markdown view's own limit).
pub const MAX_FILE_BYTES: usize = 1024 * 1024;
/// Items per page of a GraphQL list (GitHub allows 100; a screen shows fewer).
pub const PAGE: u32 = 30;
const FILES_PER_PAGE: u32 = 100;

#[derive(Clone)]
struct Cached {
    etag: String,
    body: Vec<u8>,
    headers: Vec<(String, String)>,
}

/// What is kept between requests; share one for the whole run.
#[derive(Default)]
pub struct GitHubState {
    cache: Mutex<HashMap<String, Cached>>,
    rate: Mutex<Option<RateLimit>>,
}

impl GitHubState {
    /// Forgets every cached answer (after a sign-in or sign-out: the answers belong to the old account).
    pub fn clear(&self) {
        self.cache.lock().unwrap().clear();
        *self.rate.lock().unwrap() = None;
    }

    /// The allowance as of the last answer, `None` before any.
    pub fn rate_limit(&self) -> Option<RateLimit> {
        *self.rate.lock().unwrap()
    }
}

/// The states a list can ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listing {
    Open,
    Closed,
    All,
}

impl Listing {
    fn pull_states(self) -> Value {
        match self {
            Self::Open => json!(["OPEN"]),
            Self::Closed => json!(["CLOSED", "MERGED"]),
            Self::All => json!(["OPEN", "CLOSED", "MERGED"]),
        }
    }

    fn issue_states(self) -> Value {
        match self {
            Self::Open => json!(["OPEN"]),
            Self::Closed => json!(["CLOSED"]),
            Self::All => json!(["OPEN", "CLOSED"]),
        }
    }
}

/// Whose items a list shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    /// Opened by the signed-in account.
    Author,
    /// Pull requests that ask the signed-in account for a review.
    ReviewRequested,
    /// Issues assigned to the signed-in account.
    Assigned,
}

/// What a list asks for: which state, whose, and where to continue.
#[derive(Clone, Copy, Debug)]
pub struct ListOptions<'a> {
    pub listing: Listing,
    pub filter: Filter,
    /// The signed-in account's login, for the filters that name it.
    pub login: Option<&'a str>,
    /// The `next` of the page before.
    pub after: Option<&'a str>,
}

impl<'a> ListOptions<'a> {
    pub fn new(listing: Listing) -> Self {
        Self {
            listing,
            filter: Filter::All,
            login: None,
            after: None,
        }
    }

    /// The search words for a filtered list, or `None` for the plain connection.
    fn search(&self, repo: &HostedRepo, kind: &str) -> Result<Option<String>, HostError> {
        let qualifier = match self.filter {
            Filter::All => return Ok(None),
            Filter::Author => "author",
            Filter::ReviewRequested => "review-requested",
            Filter::Assigned => "assignee",
        };
        // Words that go into a search string are only ever plain names.
        let plain = |t: &str| {
            !t.is_empty()
                && t.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        };
        let login = self
            .login
            .filter(|l| plain(l))
            .ok_or(HostError::SignedOut)?;
        if !plain(&repo.owner) || !plain(&repo.name) {
            return Err(HostError::NotFound);
        }
        let state = match (self.listing, kind) {
            (Listing::Open, _) => " is:open",
            (Listing::Closed, _) => " is:closed",
            (Listing::All, _) => "",
        };
        Ok(Some(format!(
            "repo:{}/{} is:{kind}{state} {qualifier}:{login} sort:updated-desc",
            repo.owner, repo.name
        )))
    }
}

/// One client for one request or a few: the transport, the token and the state kept for the run.
pub struct GitHubClient<'a, H: HttpClient> {
    http: &'a H,
    token: Option<&'a str>,
    state: &'a GitHubState,
}

impl<H: HttpClient> std::fmt::Debug for GitHubClient<'_, H> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GitHubClient(..)")
    }
}

const PULL_FIELDS: &str = "number title state isDraft url createdAt updatedAt \
    author { login avatarUrl } headRefName baseRefName headRefOid isCrossRepository \
    headRepository { nameWithOwner } reviewDecision comments { totalCount } \
    labels(first: 10) { nodes { name color } } \
    commits(last: 1) { nodes { commit { statusCheckRollup { state } } } }";

const ISSUE_FIELDS: &str = "number title state url createdAt updatedAt author { login avatarUrl } \
    comments { totalCount } labels(first: 10) { nodes { name color } } \
    assignees(first: 10) { nodes { login avatarUrl } }";

const ACTOR: &str = "login avatarUrl";

fn timeline_fields(pull: bool) -> String {
    let review = if pull {
        format!(
            "... on PullRequestReview {{ author {{ {ACTOR} }} state body createdAt }} \
             ... on MergedEvent {{ actor {{ {ACTOR} }} createdAt }} \
             ... on ReadyForReviewEvent {{ actor {{ {ACTOR} }} createdAt }} \
             ... on ConvertToDraftEvent {{ actor {{ {ACTOR} }} createdAt }}"
        )
    } else {
        String::new()
    };
    let types = if pull {
        "ISSUE_COMMENT, PULL_REQUEST_REVIEW, CLOSED_EVENT, MERGED_EVENT, REOPENED_EVENT, READY_FOR_REVIEW_EVENT, \
         CONVERT_TO_DRAFT_EVENT, LABELED_EVENT, UNLABELED_EVENT"
    } else {
        "ISSUE_COMMENT, CLOSED_EVENT, REOPENED_EVENT, LABELED_EVENT, UNLABELED_EVENT"
    };
    format!(
        "timelineItems(first: 100, itemTypes: [{types}]) {{ totalCount nodes {{ __typename \
         ... on IssueComment {{ author {{ {ACTOR} }} body createdAt }} {review} \
         ... on ClosedEvent {{ actor {{ {ACTOR} }} createdAt }} \
         ... on ReopenedEvent {{ actor {{ {ACTOR} }} createdAt }} \
         ... on LabeledEvent {{ actor {{ {ACTOR} }} label {{ name }} createdAt }} \
         ... on UnlabeledEvent {{ actor {{ {ACTOR} }} label {{ name }} createdAt }} }} }}"
    )
}

impl<'a, H: HttpClient> GitHubClient<'a, H> {
    pub fn new(http: &'a H, token: Option<&'a str>, state: &'a GitHubState) -> Self {
        Self { http, token, state }
    }

    // ---------------------------------------------------------------- the lists and details

    /// `GET /repos/{owner}/{repo}`: the repository, its parent when it is a fork, its default branch.
    pub async fn repo_info(&self, repo: &HostedRepo) -> Result<github::RepoInfo, HostError> {
        let path = format!("/repos/{}/{}", seg(&repo.owner), seg(&repo.name));
        let answer = self.rest(&path, "application/vnd.github+json").await?;
        let json: Value =
            serde_json::from_slice(&answer.body).map_err(|_| HostError::Unexpected)?;
        Ok(github::repo_info(&json)?)
    }

    /// A page of pull requests, the most recently updated first.
    pub async fn pull_requests(
        &self,
        repo: &HostedRepo,
        options: ListOptions<'_>,
    ) -> Result<Page<ChangeRequest>, HostError> {
        if let Some(words) = options.search(repo, "pr")? {
            let query = format!(
                "query($q: String!, $first: Int!, $after: String) {{ search(query: $q, type: ISSUE, first: $first, \
                 after: $after) {{ totalCount: issueCount pageInfo {{ hasNextPage endCursor }} \
                 nodes {{ ... on PullRequest {{ {PULL_FIELDS} }} }} }} }}"
            );
            let data = self
                .graphql(
                    &query,
                    json!({ "q": words, "first": PAGE, "after": options.after }),
                )
                .await?;
            return page(&data["search"], github::change_request);
        }
        let query = format!(
            "query($owner: String!, $name: String!, $states: [PullRequestState!], $first: Int!, $after: String) {{ \
             repository(owner: $owner, name: $name) {{ pullRequests(states: $states, first: $first, after: $after, \
             orderBy: {{field: UPDATED_AT, direction: DESC}}) {{ totalCount pageInfo {{ hasNextPage endCursor }} \
             nodes {{ {PULL_FIELDS} }} }} }} }}"
        );
        let data = self
            .graphql(
                &query,
                json!({ "owner": repo.owner, "name": repo.name, "states": options.listing.pull_states(),
                        "first": PAGE, "after": options.after }),
            )
            .await?;
        page(&data["repository"]["pullRequests"], github::change_request)
    }

    /// A page of issues, the most recently updated first.
    pub async fn issues(
        &self,
        repo: &HostedRepo,
        options: ListOptions<'_>,
    ) -> Result<Page<Issue>, HostError> {
        if let Some(words) = options.search(repo, "issue")? {
            let query = format!(
                "query($q: String!, $first: Int!, $after: String) {{ search(query: $q, type: ISSUE, first: $first, \
                 after: $after) {{ totalCount: issueCount pageInfo {{ hasNextPage endCursor }} \
                 nodes {{ ... on Issue {{ {ISSUE_FIELDS} }} }} }} }}"
            );
            let data = self
                .graphql(
                    &query,
                    json!({ "q": words, "first": PAGE, "after": options.after }),
                )
                .await?;
            return page(&data["search"], github::issue);
        }
        let query = format!(
            "query($owner: String!, $name: String!, $states: [IssueState!], $first: Int!, $after: String) {{ \
             repository(owner: $owner, name: $name) {{ issues(states: $states, first: $first, after: $after, \
             orderBy: {{field: UPDATED_AT, direction: DESC}}) {{ totalCount pageInfo {{ hasNextPage endCursor }} \
             nodes {{ {ISSUE_FIELDS} }} }} }} }}"
        );
        let data = self
            .graphql(
                &query,
                json!({ "owner": repo.owner, "name": repo.name, "states": options.listing.issue_states(),
                        "first": PAGE, "after": options.after }),
            )
            .await?;
        page(&data["repository"]["issues"], github::issue)
    }

    /// One pull request, with the same fields as a row of the list.
    pub async fn pull_request(
        &self,
        repo: &HostedRepo,
        number: u64,
    ) -> Result<ChangeRequest, HostError> {
        let query = format!(
            "query($owner: String!, $name: String!, $number: Int!) {{ repository(owner: $owner, name: $name) {{ \
             pullRequest(number: $number) {{ {PULL_FIELDS} }} }} }}"
        );
        let data = self
            .graphql(
                &query,
                json!({ "owner": repo.owner, "name": repo.name, "number": number }),
            )
            .await?;
        let node = &data["repository"]["pullRequest"];
        if node.is_null() {
            return Err(HostError::NotFound);
        }
        Ok(github::change_request(node)?)
    }

    /// One pull request opened: its description, reviewers, milestone, the issues it closes and the first
    /// hundred entries of its conversation.
    pub async fn pull_request_detail(
        &self,
        repo: &HostedRepo,
        number: u64,
    ) -> Result<ChangeDetail, HostError> {
        let timeline = timeline_fields(true);
        let query = format!(
            "query($owner: String!, $name: String!, $number: Int!) {{ repository(owner: $owner, name: $name) {{ \
             pullRequest(number: $number) {{ {PULL_FIELDS} body mergeable additions deletions changedFiles \
             commitCount: commits {{ totalCount }} milestone {{ title }} \
             reviewRequests(first: 20) {{ nodes {{ requestedReviewer {{ ... on User {{ {ACTOR} }} ... on Team {{ login: name }} }} }} }} \
             assignees(first: 10) {{ nodes {{ {ACTOR} }} }} \
             closingIssuesReferences(first: 10) {{ nodes {{ number title url }} }} {timeline} }} }} }}"
        );
        let data = self
            .graphql(
                &query,
                json!({ "owner": repo.owner, "name": repo.name, "number": number }),
            )
            .await?;
        let node = &data["repository"]["pullRequest"];
        if node.is_null() {
            return Err(HostError::NotFound);
        }
        Ok(github::change_detail(node)?)
    }

    /// One issue opened.
    pub async fn issue_detail(
        &self,
        repo: &HostedRepo,
        number: u64,
    ) -> Result<IssueDetail, HostError> {
        let timeline = timeline_fields(false);
        let query = format!(
            "query($owner: String!, $name: String!, $number: Int!) {{ repository(owner: $owner, name: $name) {{ \
             issue(number: $number) {{ {ISSUE_FIELDS} body milestone {{ title }} {timeline} }} }} }}"
        );
        let data = self
            .graphql(
                &query,
                json!({ "owner": repo.owner, "name": repo.name, "number": number }),
            )
            .await?;
        let node = &data["repository"]["issue"];
        if node.is_null() {
            return Err(HostError::NotFound);
        }
        Ok(github::issue_detail(node)?)
    }

    /// One page of a pull request's commits (REST, 100 a page, oldest first).
    pub async fn pull_commits(
        &self,
        repo: &HostedRepo,
        number: u64,
        page: u32,
    ) -> Result<Page<Commit>, HostError> {
        let path = format!(
            "/repos/{}/{}/pulls/{number}/commits?per_page={FILES_PER_PAGE}&page={page}",
            seg(&repo.owner),
            seg(&repo.name)
        );
        let answer = self.rest(&path, "application/vnd.github+json").await?;
        let list: Vec<Value> =
            serde_json::from_slice(&answer.body).map_err(|_| HostError::Unexpected)?;
        let items = list
            .iter()
            .map(github::commit)
            .collect::<Result<Vec<_>, MapError>>()?;
        let next = link_has_next(&answer.headers).then(|| (page + 1).to_string());
        Ok(Page {
            items,
            next,
            total: None,
        })
    }

    /// The checks of a pull request's head commit, and their rollup.
    pub async fn pull_request_checks(
        &self,
        repo: &HostedRepo,
        number: u64,
    ) -> Result<(Option<ChecksSummary>, Vec<Check>), HostError> {
        let query = "query($owner: String!, $name: String!, $number: Int!) { repository(owner: $owner, name: $name) { \
             pullRequest(number: $number) { commits(last: 1) { nodes { commit { statusCheckRollup { state \
             contexts(first: 100) { nodes { __typename \
             ... on CheckRun { name status conclusion detailsUrl title startedAt completedAt isRequired(pullRequestNumber: $number) } \
             ... on StatusContext { context state targetUrl description createdAt isRequired(pullRequestNumber: $number) } } } } } } } } } }";
        let data = self
            .graphql(
                query,
                json!({ "owner": repo.owner, "name": repo.name, "number": number }),
            )
            .await?;
        let pull = &data["repository"]["pullRequest"];
        if pull.is_null() {
            return Err(HostError::NotFound);
        }
        let rollup = &pull["commits"]["nodes"][0]["commit"]["statusCheckRollup"];
        if rollup.is_null() {
            return Ok((None, Vec::new()));
        }
        let list = github::checks(&rollup["contexts"])?;
        // The rollup's own state reaches the summary the way a list row's does.
        let summary = github::change_request_checks(rollup)?;
        Ok((summary, list))
    }

    /// One page of a pull request's files with their patches (REST; GitHub pages them 100 at a time, up to
    /// 3000 files). `page` starts at 1; `next` of the answer is the number to ask for next, as text.
    pub async fn pull_files(
        &self,
        repo: &HostedRepo,
        number: u64,
        page: u32,
    ) -> Result<Page<ChangedFile>, HostError> {
        let path = format!(
            "/repos/{}/{}/pulls/{number}/files?per_page={FILES_PER_PAGE}&page={page}",
            seg(&repo.owner),
            seg(&repo.name)
        );
        let answer = self.rest(&path, "application/vnd.github+json").await?;
        let list: Vec<Value> =
            serde_json::from_slice(&answer.body).map_err(|_| HostError::Unexpected)?;
        let items = list
            .iter()
            .map(changed_file)
            .collect::<Result<Vec<_>, MapError>>()?;
        let next = link_has_next(&answer.headers).then(|| (page + 1).to_string());
        Ok(Page {
            items,
            next,
            total: None,
        })
    }

    /// A file's text at a commit or branch (`reference`). Answers `NotText` for a file that is not UTF-8 and
    /// `TooLarge` past [`MAX_FILE_BYTES`].
    pub async fn file_at(
        &self,
        repo: &HostedRepo,
        path: &str,
        reference: &str,
    ) -> Result<String, HostError> {
        let route = format!(
            "/repos/{}/{}/contents/{}?ref={}",
            seg(&repo.owner),
            seg(&repo.name),
            path.split('/').map(seg).collect::<Vec<_>>().join("/"),
            seg(reference)
        );
        let answer = self.rest(&route, "application/vnd.github.raw+json").await?;
        if answer.body.len() > MAX_FILE_BYTES {
            return Err(HostError::TooLarge);
        }
        String::from_utf8(answer.body).map_err(|_| HostError::NotText)
    }

    /// The patch of a pull request or a commit, one mail per commit. `route` is `pulls/<n>` or `commits/<id>`.
    pub async fn patch_of(&self, repo: &HostedRepo, route: &str) -> Result<Vec<u8>, HostError> {
        let route = format!("/repos/{}/{}/{route}", seg(&repo.owner), seg(&repo.name));
        let answer = self.rest(&route, "application/vnd.github.patch").await?;
        if answer.body.len() > MAX_FILE_BYTES {
            return Err(HostError::TooLarge);
        }
        Ok(answer.body)
    }

    // ------------------------------------------------------------------ transport

    fn authorised(&self, request: HttpRequest, accept: &str) -> Result<HttpRequest, HostError> {
        let token = self.token.ok_or(HostError::SignedOut)?;
        Ok(request
            .with_header("Authorization", &format!("Bearer {token}"))
            .with_header("Accept", accept)
            .with_header("X-GitHub-Api-Version", VERSION)
            .with_header("User-Agent", "Graft"))
    }

    pub(crate) async fn graphql(&self, query: &str, variables: Value) -> Result<Value, HostError> {
        let request = HttpRequest::post_json(
            &format!("{API}/graphql"),
            &json!({ "query": query, "variables": variables }),
        );
        let request = self.authorised(request, "application/json")?;
        let response = self.http.send(request).await?;
        self.note_rate_limit(&response);
        check_status(&response)?;
        let body: Value = response.json().map_err(|_| HostError::Unexpected)?;
        if let Some(errors) = body.get("errors").and_then(Value::as_array) {
            if let Some(error) = graphql_error(errors, &response) {
                return Err(error);
            }
        }
        body.get("data")
            .filter(|d| !d.is_null())
            .cloned()
            .ok_or(HostError::Unexpected)
    }

    /// A change on the host. It is never retried or answered from the cache.
    pub(crate) async fn write(
        &self,
        method: &str,
        route: &str,
        body: &Value,
    ) -> Result<Value, HostError> {
        let mut request = HttpRequest::post_json(&format!("{API}{route}"), body);
        request.method = method.to_owned();
        let request = self.authorised(request, "application/vnd.github+json")?;
        let response = self.http.send(request).await?;
        self.note_rate_limit(&response);
        check_status(&response)?;
        // What was read before may no longer be so.
        self.state.cache.lock().unwrap().clear();
        Ok(response.json().unwrap_or(Value::Null))
    }

    /// Approves, asks for changes or comments: `event` is `APPROVE`, `REQUEST_CHANGES` or `COMMENT`.
    pub async fn submit_review(
        &self,
        repo: &HostedRepo,
        number: u64,
        event: &str,
        text: &str,
    ) -> Result<(), HostError> {
        let route = format!(
            "/repos/{}/{}/pulls/{number}/reviews",
            seg(&repo.owner),
            seg(&repo.name)
        );
        self.write("POST", &route, &json!({ "event": event, "body": text }))
            .await?;
        Ok(())
    }

    /// Merges, only if the head is still `sha`: what was not looked at is not merged.
    pub async fn merge_pull(
        &self,
        repo: &HostedRepo,
        number: u64,
        method: &str,
        sha: &str,
    ) -> Result<(), HostError> {
        let route = format!(
            "/repos/{}/{}/pulls/{number}/merge",
            seg(&repo.owner),
            seg(&repo.name)
        );
        self.write(
            "PUT",
            &route,
            &json!({ "merge_method": method, "sha": sha }),
        )
        .await?;
        Ok(())
    }

    /// Deletes a branch on the host, after its pull request was merged.
    pub async fn delete_branch(&self, repo: &HostedRepo, branch: &str) -> Result<(), HostError> {
        let name: Vec<String> = branch.split('/').map(seg).collect();
        let route = format!(
            "/repos/{}/{}/git/refs/heads/{}",
            seg(&repo.owner),
            seg(&repo.name),
            name.join("/")
        );
        self.write("DELETE", &route, &json!({})).await?;
        Ok(())
    }

    /// Opens a pull request and returns its number. `head` is a branch, or `owner:branch` from a fork.
    pub async fn create_pull(
        &self,
        repo: &HostedRepo,
        title: &str,
        head: &str,
        base: &str,
        text: &str,
        draft: bool,
    ) -> Result<u64, HostError> {
        let route = format!("/repos/{}/{}/pulls", seg(&repo.owner), seg(&repo.name));
        let answer = self
            .write(
                "POST",
                &route,
                &json!({ "title": title, "head": head, "base": base, "body": text, "draft": draft }),
            )
            .await?;
        answer["number"].as_u64().ok_or(HostError::Unexpected)
    }

    /// The newest pull request whose head is `owner:branch`, in any state.
    pub async fn pull_of_branch(
        &self,
        repo: &HostedRepo,
        owner: &str,
        branch: &str,
    ) -> Result<Option<BranchPull>, HostError> {
        let route = format!(
            "/repos/{}/{}/pulls?state=all&sort=created&direction=desc&per_page=1&head={}",
            seg(&repo.owner),
            seg(&repo.name),
            seg(&format!("{owner}:{branch}"))
        );
        let answer = self.rest(&route, "application/vnd.github+json").await?;
        let list: Value =
            serde_json::from_slice(&answer.body).map_err(|_| HostError::Unexpected)?;
        let Some(pull) = list.as_array().ok_or(HostError::Unexpected)?.first() else {
            return Ok(None);
        };
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        let state = match (pull["state"].as_str(), pull["merged_at"].is_null()) {
            (Some("open"), _) => "open",
            (_, false) => "merged",
            _ => "closed",
        };
        Ok(Some(BranchPull {
            number: pull["number"].as_u64().ok_or(HostError::Unexpected)?,
            state: state.to_owned(),
            base: text(&pull["base"]["ref"]),
            url: text(&pull["html_url"]),
            body: text(&pull["body"]),
        }))
    }

    /// Changes a pull request's base branch and description.
    pub async fn update_pull(
        &self,
        repo: &HostedRepo,
        number: u64,
        base: &str,
        body: &str,
    ) -> Result<(), HostError> {
        let route = format!(
            "/repos/{}/{}/pulls/{number}",
            seg(&repo.owner),
            seg(&repo.name)
        );
        self.write("PATCH", &route, &json!({ "base": base, "body": body }))
            .await?;
        Ok(())
    }

    /// Opens an issue and returns its number.
    pub async fn create_issue(
        &self,
        repo: &HostedRepo,
        title: &str,
        text: &str,
    ) -> Result<u64, HostError> {
        let route = format!("/repos/{}/{}/issues", seg(&repo.owner), seg(&repo.name));
        let answer = self
            .write("POST", &route, &json!({ "title": title, "body": text }))
            .await?;
        answer["number"].as_u64().ok_or(HostError::Unexpected)
    }

    /// A comment on an issue or a pull request.
    pub async fn comment(
        &self,
        repo: &HostedRepo,
        number: u64,
        text: &str,
    ) -> Result<(), HostError> {
        let route = format!(
            "/repos/{}/{}/issues/{number}/comments",
            seg(&repo.owner),
            seg(&repo.name)
        );
        self.write("POST", &route, &json!({ "body": text })).await?;
        Ok(())
    }

    /// Changes what is given: title, body, `open` or `closed`.
    pub async fn update_issue(
        &self,
        repo: &HostedRepo,
        number: u64,
        changes: &Value,
    ) -> Result<(), HostError> {
        let route = format!(
            "/repos/{}/{}/issues/{number}",
            seg(&repo.owner),
            seg(&repo.name)
        );
        self.write("PATCH", &route, changes).await?;
        Ok(())
    }

    pub async fn assign(
        &self,
        repo: &HostedRepo,
        number: u64,
        login: &str,
    ) -> Result<(), HostError> {
        let route = format!(
            "/repos/{}/{}/issues/{number}/assignees",
            seg(&repo.owner),
            seg(&repo.name)
        );
        self.write("POST", &route, &json!({ "assignees": [login] }))
            .await?;
        Ok(())
    }

    /// What needs the user, across every repository: one GraphQL request with a search per section.
    pub async fn my_work(&self) -> Result<Value, HostError> {
        const FIELDS: &str = "__typename ... on PullRequest { number title url updatedAt isDraft reviewDecision \
            repository { nameWithOwner } author { login } \
            commits(last: 1) { nodes { commit { statusCheckRollup { state } } } } } \
            ... on Issue { number title url updatedAt repository { nameWithOwner } author { login } }";
        const SECTIONS: [(&str, &str); 4] = [
            ("review", "is:open is:pr review-requested:@me"),
            ("mine", "is:open is:pr author:@me"),
            ("assigned", "is:open is:issue assignee:@me"),
            ("mentioned", "is:open mentions:@me"),
        ];
        let searches: Vec<String> = SECTIONS
            .iter()
            .map(|(name, words)| {
                format!(
                    "{name}: search(query: \"{words} archived:false sort:updated-desc\", type: ISSUE, first: 30) \
                     {{ nodes {{ {FIELDS} }} }}"
                )
            })
            .collect();
        let data = self
            .graphql(&format!("query {{ {} }}", searches.join(" ")), json!({}))
            .await?;
        let mut out = serde_json::Map::new();
        for (name, _) in SECTIONS {
            let items: Vec<Value> = data[name]["nodes"]
                .as_array()
                .map(|nodes| nodes.iter().filter_map(work_item).collect())
                .unwrap_or_default();
            out.insert(name.to_owned(), Value::Array(items));
        }
        Ok(Value::Object(out))
    }

    /// The unread notifications, newest first.
    pub async fn notifications(&self) -> Result<Vec<Value>, HostError> {
        let answer = self
            .rest("/notifications?per_page=50", "application/vnd.github+json")
            .await?;
        let body: Value =
            serde_json::from_slice(&answer.body).map_err(|_| HostError::Unexpected)?;
        let list = body.as_array().ok_or(HostError::Unexpected)?;
        Ok(list.iter().filter_map(notification).collect())
    }

    pub async fn mark_read(&self, id: u64) -> Result<(), HostError> {
        self.write("PATCH", &format!("/notifications/threads/{id}"), &json!({}))
            .await?;
        Ok(())
    }

    /// A conditional GET: the `ETag` of the last answer to the same route goes back as `If-None-Match`, and a
    /// `304` gives the kept body.
    pub(crate) async fn rest(&self, route: &str, accept: &str) -> Result<RestAnswer, HostError> {
        let url = format!("{API}{route}");
        let kept = self
            .state
            .cache
            .lock()
            .unwrap()
            .get(&cache_key(&url, accept))
            .cloned();
        let mut request = self.authorised(HttpRequest::get(&url), accept)?;
        if let Some(kept) = &kept {
            request = request.with_header("If-None-Match", &kept.etag);
        }
        let response = self.http.send(request).await?;
        self.note_rate_limit(&response);
        if response.status == 304 {
            return match kept {
                Some(kept) => Ok(RestAnswer {
                    body: kept.body,
                    headers: kept.headers,
                }),
                // A 304 to a request that was not conditional: nothing to show.
                None => Err(HostError::Unexpected),
            };
        }
        check_status(&response)?;
        if let Some(etag) = response.header("etag") {
            let mut cache = self.state.cache.lock().unwrap();
            if cache.len() >= CACHE_LIMIT {
                cache.clear();
            }
            cache.insert(
                cache_key(&url, accept),
                Cached {
                    etag: etag.to_owned(),
                    body: response.body.clone(),
                    headers: response.headers.clone(),
                },
            );
        }
        Ok(RestAnswer {
            body: response.body,
            headers: response.headers,
        })
    }

    fn note_rate_limit(&self, response: &HttpResponse) {
        let number = |name: &str| {
            response
                .header(name)
                .and_then(|v| v.trim().parse::<u64>().ok())
        };
        if let (Some(limit), Some(remaining), Some(reset)) = (
            number("x-ratelimit-limit"),
            number("x-ratelimit-remaining"),
            number("x-ratelimit-reset"),
        ) {
            *self.state.rate.lock().unwrap() = Some(RateLimit {
                limit: u32::try_from(limit).unwrap_or(u32::MAX),
                remaining: u32::try_from(remaining).unwrap_or(u32::MAX),
                resets_at: reset,
            });
        }
    }
}

pub(crate) struct RestAnswer {
    pub(crate) body: Vec<u8>,
    headers: Vec<(String, String)>,
}

/// One search result as the neutral work item; `None` for a node that lacks what a row needs.
fn work_item(node: &Value) -> Option<Value> {
    let pull = node["__typename"] == "PullRequest";
    Some(json!({
        "kind": if pull { "pull" } else { "issue" },
        "repo": node["repository"]["nameWithOwner"].as_str()?,
        "number": node["number"].as_u64()?,
        "title": node["title"].as_str()?,
        "url": node["url"].as_str()?,
        "author": node["author"]["login"].as_str(),
        "updatedAt": node["updatedAt"].as_str()?,
        "draft": node["isDraft"].as_bool().unwrap_or(false),
        "checks": node["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"].as_str(),
        "review": node["reviewDecision"].as_str(),
    }))
}

/// One notification. The page it points to is worked out from the API address of its subject.
fn notification(node: &Value) -> Option<Value> {
    let repo = node["repository"]["full_name"].as_str()?;
    let number = node["subject"]["url"]
        .as_str()
        .and_then(|url| url.rsplit('/').next())
        .and_then(|last| last.parse::<u64>().ok());
    let url = match (node["subject"]["type"].as_str(), number) {
        (Some("PullRequest"), Some(n)) => format!("https://github.com/{repo}/pull/{n}"),
        (Some("Issue"), Some(n)) => format!("https://github.com/{repo}/issues/{n}"),
        _ => format!("https://github.com/{repo}"),
    };
    Some(json!({
        "id": node["id"].as_str()?,
        "reason": node["reason"].as_str()?,
        "title": node["subject"]["title"].as_str()?,
        "repo": repo,
        "url": url,
        "updatedAt": node["updated_at"].as_str()?,
    }))
}

fn cache_key(url: &str, accept: &str) -> String {
    format!("{accept} {url}")
}

/// The error a status stands for, or `Ok` for a 2xx.
fn check_status(response: &HttpResponse) -> Result<(), HostError> {
    let status = response.status;
    if (200..300).contains(&status) {
        return Ok(());
    }
    let remaining_zero = response.header("x-ratelimit-remaining").map(str::trim) == Some("0");
    let resets_at = response
        .header("x-ratelimit-reset")
        .and_then(|v| v.trim().parse::<u64>().ok());
    Err(match status {
        401 => HostError::SignedOut,
        429 => HostError::RateLimited { resets_at },
        403 if remaining_zero || response.header("retry-after").is_some() => {
            HostError::RateLimited { resets_at }
        }
        403 => HostError::Forbidden {
            sso: response.header("x-github-sso").is_some(),
        },
        404 => HostError::NotFound,
        other => HostError::Status(other),
    })
}

/// GraphQL answers `200` with an `errors` list. A `NOT_FOUND` for the repository or the pull request, a rate
/// limit, a refusal. Other errors with data beside them (a field the account may not see) are ignored: the
/// data that came is what the screen shows.
fn graphql_error(errors: &[Value], response: &HttpResponse) -> Option<HostError> {
    let kinds: Vec<&str> = errors
        .iter()
        .filter_map(|e| e.get("type").and_then(Value::as_str))
        .collect();
    if kinds.contains(&"RATE_LIMITED") {
        let resets_at = response
            .header("x-ratelimit-reset")
            .and_then(|v| v.trim().parse::<u64>().ok());
        return Some(HostError::RateLimited { resets_at });
    }
    if kinds.contains(&"NOT_FOUND") {
        return Some(HostError::NotFound);
    }
    if kinds.contains(&"FORBIDDEN") || kinds.contains(&"INSUFFICIENT_SCOPES") {
        return Some(HostError::Forbidden {
            sso: response.header("x-github-sso").is_some(),
        });
    }
    let has_data = response
        .json()
        .ok()
        .and_then(|b| b.get("data").cloned())
        .is_some_and(|d| !d.is_null());
    if has_data {
        None
    } else {
        Some(HostError::Unexpected)
    }
}

fn page<T>(
    connection: &Value,
    map: impl Fn(&Value) -> Result<T, MapError>,
) -> Result<Page<T>, HostError> {
    if connection.is_null() {
        // `repository` was null with no error: the repository is not there for this account.
        return Err(HostError::NotFound);
    }
    let nodes = connection
        .get("nodes")
        .and_then(Value::as_array)
        .ok_or(HostError::Unexpected)?;
    let items = nodes.iter().map(&map).collect::<Result<Vec<_>, _>>()?;
    let info = &connection["pageInfo"];
    let next = (info["hasNextPage"].as_bool() == Some(true))
        .then(|| info["endCursor"].as_str().map(str::to_owned))
        .flatten();
    let total = connection["totalCount"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok());
    Ok(Page { items, next, total })
}

fn changed_file(node: &Value) -> Result<ChangedFile, MapError> {
    let path = node
        .get("filename")
        .and_then(Value::as_str)
        .ok_or_else(|| MapError("a file with no name".to_owned()))?;
    let status = match node.get("status").and_then(Value::as_str) {
        Some("added") => FileStatus::Added,
        Some("removed") => FileStatus::Removed,
        Some("renamed") => FileStatus::Renamed,
        Some("copied") => FileStatus::Copied,
        // modified, changed, unchanged and anything new
        _ => FileStatus::Modified,
    };
    let count = |key: &str| {
        node.get(key)
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(0)
    };
    Ok(ChangedFile {
        path: path.to_owned(),
        previous_path: node
            .get("previous_filename")
            .and_then(Value::as_str)
            .map(str::to_owned),
        status,
        additions: count("additions"),
        deletions: count("deletions"),
        patch: node.get("patch").and_then(Value::as_str).map(str::to_owned),
    })
}

/// One of the account's repositories, as far as cloning it needs.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoChoice {
    pub full_name: String,
    pub description: String,
    pub private: bool,
    pub clone_url: String,
    pub ssh_url: String,
}

/// A page of [`RepoChoice`]s. `truncated`: a search stopped before the account's last repository.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoChoices {
    pub items: Vec<RepoChoice>,
    pub next: Option<u32>,
    pub truncated: bool,
}

const REPOS_PER_PAGE: u32 = 50;
/// A search reads the whole list, so it stops somewhere.
const SEARCH_PAGES: u32 = 10;

impl<H: HttpClient> GitHubClient<'_, H> {
    /// The repositories the account can reach, the last pushed first. GitHub can't search this list, so with
    /// `query` it is read page by page (up to 1,000 repositories) and matched by name here.
    pub async fn user_repos(
        &self,
        query: Option<&str>,
        page: u32,
    ) -> Result<RepoChoices, HostError> {
        let needle = query.map(|q| q.trim().to_lowercase()).unwrap_or_default();
        let (first, last, per_page) = if needle.is_empty() {
            (page.max(1), page.max(1), REPOS_PER_PAGE)
        } else {
            (1, SEARCH_PAGES, 100)
        };
        let mut items = Vec::new();
        let mut more = false;
        for page in first..=last {
            let route = format!("/user/repos?sort=pushed&per_page={per_page}&page={page}");
            let answer = self.rest(&route, "application/vnd.github+json").await?;
            let list: Value =
                serde_json::from_slice(&answer.body).map_err(|_| HostError::Unexpected)?;
            for repo in list.as_array().ok_or(HostError::Unexpected)? {
                let choice = repo_choice(repo).ok_or(HostError::Unexpected)?;
                if choice.full_name.to_lowercase().contains(&needle) {
                    items.push(choice);
                }
            }
            more = link_has_next(&answer.headers);
            if !more {
                break;
            }
        }
        let searching = !needle.is_empty();
        Ok(RepoChoices {
            items,
            next: (more && !searching).then(|| first + 1),
            truncated: more && searching,
        })
    }
}

fn repo_choice(node: &Value) -> Option<RepoChoice> {
    let text = |key: &str| node[key].as_str().map(str::to_owned);
    Some(RepoChoice {
        full_name: text("full_name")?,
        description: text("description").unwrap_or_default(),
        private: node["private"].as_bool().unwrap_or(false),
        clone_url: text("clone_url")?,
        ssh_url: text("ssh_url")?,
    })
}

/// Whether a `Link` header names a next page.
fn link_has_next(headers: &[(String, String)]) -> bool {
    headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("link"))
        .any(|(_, v)| v.split(',').any(|part| part.contains("rel=\"next\"")))
}

/// Percent-encodes one path segment or query value: everything but unreserved characters.
pub(crate) fn seg(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}
