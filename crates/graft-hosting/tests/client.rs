// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The GitHub client on hand-built answers (GitHub's documented shapes): lists, pages, checks, patches, file
//! contents, the `ETag` cache, the rate limit, and every error status. No network, no real token.

use graft_hosting::error::HostError;
use graft_hosting::github_client::{GitHubClient, GitHubState, Listing};
use graft_hosting::http::{HttpError, HttpRequest};
use graft_hosting::model::{ChangeState, CheckState, FileStatus, HostedRepo, IssueState};
use graft_hosting::testing::RecordedHttp;
use serde_json::{json, Value};

const TOKEN: &str = "ghp_FakeTokenForTestsOnly000000000000000000";

fn repo() -> HostedRepo {
    HostedRepo::new("github.com", "srctool", "graft")
}

fn pull(number: u64) -> Value {
    json!({
        "number": number, "title": format!("PR {number}"), "state": "OPEN", "isDraft": false,
        "url": format!("https://github.com/srctool/graft/pull/{number}"),
        "createdAt": "2026-12-01T08:00:00Z", "updatedAt": "2026-12-02T09:30:00Z",
        "author": { "login": "wiki", "avatarUrl": "https://avatars.githubusercontent.com/u/1" },
        "headRefName": "feat/x", "baseRefName": "main", "headRefOid": "0123456789abcdef0123456789abcdef01234567",
        "isCrossRepository": false, "headRepository": { "nameWithOwner": "srctool/graft" },
        "reviewDecision": null, "comments": { "totalCount": 0 }, "labels": { "nodes": [] },
        "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "state": "PENDING" } } }] }
    })
}

fn body_of(request: &HttpRequest) -> Value {
    serde_json::from_slice(request.body.as_ref().unwrap()).unwrap()
}

fn header<'a>(request: &'a HttpRequest, name: &str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

#[tokio::test]
async fn a_pull_request_list_is_one_graphql_request_with_its_cursor_and_the_next_one_continues() {
    let http = RecordedHttp::new()
        .respond_with(
            200,
            &[
                ("x-ratelimit-limit", "5000"),
                ("x-ratelimit-remaining", "4990"),
                ("x-ratelimit-reset", "1766400000"),
            ],
            &json!({ "data": { "repository": { "pullRequests": {
                "totalCount": 31, "pageInfo": { "hasNextPage": true, "endCursor": "CUR1" },
                "nodes": [pull(7), pull(6)] } } } }),
        )
        .respond_json(
            200,
            &json!({ "data": { "repository": { "pullRequests": {
                "totalCount": 31, "pageInfo": { "hasNextPage": false, "endCursor": "CUR2" },
                "nodes": [pull(1)] } } } }),
        );
    let state = GitHubState::default();
    let client = GitHubClient::new(&http, Some(TOKEN), &state);

    let first = client
        .pull_requests(&repo(), Listing::Open, None)
        .await
        .unwrap();
    assert_eq!(
        first.items.iter().map(|p| p.number).collect::<Vec<_>>(),
        [7, 6]
    );
    assert_eq!(first.items[0].state, ChangeState::Open);
    assert_eq!(first.next.as_deref(), Some("CUR1"));
    assert_eq!(first.total, Some(31));
    let limit = state.rate_limit().unwrap();
    assert_eq!(
        (limit.limit, limit.remaining, limit.resets_at),
        (5000, 4990, 1_766_400_000)
    );
    assert!(!limit.is_low());

    let second = client
        .pull_requests(&repo(), Listing::Open, first.next.as_deref())
        .await
        .unwrap();
    assert_eq!(second.items.len(), 1);
    assert_eq!(second.next, None);

    let sent = http.requests();
    assert_eq!(sent[0].url, "https://api.github.com/graphql");
    assert_eq!(sent[0].method, "POST");
    let variables = &body_of(&sent[0])["variables"];
    assert_eq!(variables["owner"], "srctool");
    assert_eq!(variables["states"], json!(["OPEN"]));
    assert_eq!(variables["after"], Value::Null);
    assert_eq!(body_of(&sent[1])["variables"]["after"], "CUR1");
    assert_eq!(
        header(&sent[0], "authorization"),
        Some(&*format!("Bearer {TOKEN}"))
    );
}

#[tokio::test]
async fn the_closed_listing_asks_for_closed_and_merged_pull_requests_and_closed_issues() {
    let empty_pulls = json!({ "data": { "repository": { "pullRequests": {
        "totalCount": 0, "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [] } } } });
    let issue = json!({ "number": 5, "title": "Bug", "state": "CLOSED", "url": "https://github.com/srctool/graft/issues/5",
        "createdAt": "2026-11-01T00:00:00Z", "updatedAt": "2026-11-02T00:00:00Z", "author": null,
        "comments": { "totalCount": 2 }, "labels": { "nodes": [] }, "assignees": { "nodes": [] } });
    let http = RecordedHttp::new().respond_json(200, &empty_pulls).respond_json(
        200,
        &json!({ "data": { "repository": { "issues": {
            "totalCount": 1, "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [issue] } } } }),
    );
    let state = GitHubState::default();
    let client = GitHubClient::new(&http, Some(TOKEN), &state);
    client
        .pull_requests(&repo(), Listing::Closed, None)
        .await
        .unwrap();
    let issues = client.issues(&repo(), Listing::Closed, None).await.unwrap();
    assert_eq!(issues.items[0].state, IssueState::Closed);
    let sent = http.requests();
    assert_eq!(
        body_of(&sent[0])["variables"]["states"],
        json!(["CLOSED", "MERGED"])
    );
    assert_eq!(body_of(&sent[1])["variables"]["states"], json!(["CLOSED"]));
}

#[tokio::test]
async fn the_checks_of_a_pull_request_are_its_head_commit_s_contexts_and_their_rollup() {
    let http = RecordedHttp::new().respond_json(
        200,
        &json!({ "data": { "repository": { "pullRequest": { "commits": { "nodes": [{ "commit": {
            "statusCheckRollup": { "state": "FAILURE", "contexts": { "nodes": [
                { "__typename": "CheckRun", "name": "check (ubuntu)", "status": "COMPLETED", "conclusion": "SUCCESS",
                  "detailsUrl": "https://github.com/srctool/graft/actions/runs/1", "title": null,
                  "startedAt": "2026-12-02T09:00:00Z", "completedAt": "2026-12-02T09:03:00Z", "isRequired": true },
                { "__typename": "StatusContext", "context": "ci/legacy", "state": "FAILURE",
                  "targetUrl": null, "description": "Build failed", "createdAt": "2026-12-02T09:01:00Z", "isRequired": false }
            ] } } } }] } } } } }),
    );
    let state = GitHubState::default();
    let client = GitHubClient::new(&http, Some(TOKEN), &state);
    let (summary, list) = client.pull_request_checks(&repo(), 42).await.unwrap();
    assert_eq!(summary.unwrap().state, CheckState::Failure);
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].state, CheckState::Success);
    assert!(list[0].required);
    assert_eq!(list[1].state, CheckState::Failure);
    assert_eq!(body_of(&http.requests()[0])["variables"]["number"], 42);
}

#[tokio::test]
async fn a_pull_request_with_no_checks_has_no_summary() {
    let http = RecordedHttp::new().respond_json(
        200,
        &json!({ "data": { "repository": { "pullRequest": { "commits": { "nodes": [{ "commit": { "statusCheckRollup": null } }] } } } } }),
    );
    let state = GitHubState::default();
    let client = GitHubClient::new(&http, Some(TOKEN), &state);
    let (summary, list) = client.pull_request_checks(&repo(), 42).await.unwrap();
    assert!(summary.is_none() && list.is_empty());
}

#[tokio::test]
async fn a_pull_request_that_is_not_there_is_not_found_in_both_ways_github_says_it() {
    // GraphQL: `pullRequest: null` and, for a repository the account cannot see, a NOT_FOUND error.
    let http = RecordedHttp::new()
        .respond_json(200, &json!({ "data": { "repository": { "pullRequest": null } } }))
        .respond_json(
            200,
            &json!({ "data": { "repository": null },
                     "errors": [{ "type": "NOT_FOUND", "path": ["repository"], "message": "Could not resolve to a Repository" }] }),
        );
    let state = GitHubState::default();
    let client = GitHubClient::new(&http, Some(TOKEN), &state);
    assert_eq!(
        client.pull_request(&repo(), 9).await.unwrap_err(),
        HostError::NotFound
    );
    assert_eq!(
        client
            .pull_requests(&repo(), Listing::Open, None)
            .await
            .unwrap_err(),
        HostError::NotFound
    );
}

#[tokio::test]
async fn files_come_with_their_patches_and_the_link_header_says_whether_a_page_follows() {
    let files = json!([
        { "filename": "README.md", "status": "modified", "additions": 3, "deletions": 1, "changes": 4,
          "patch": "@@ -1 +1,3 @@\n-old\n+new\n+more\n+lines" },
        { "filename": "img/logo.png", "status": "added", "additions": 0, "deletions": 0, "changes": 0 },
        { "filename": "docs/b.md", "previous_filename": "docs/a.md", "status": "renamed", "additions": 0, "deletions": 0, "changes": 0 }
    ]);
    let http = RecordedHttp::new()
        .respond_with(
            200,
            &[("link", "<https://api.github.com/repositories/1/pulls/3/files?page=2>; rel=\"next\", <https://api.github.com/repositories/1/pulls/3/files?page=2>; rel=\"last\"")],
            &files,
        )
        .respond_with(200, &[], &json!([]));
    let state = GitHubState::default();
    let client = GitHubClient::new(&http, Some(TOKEN), &state);
    let first = client.pull_files(&repo(), 3, 1).await.unwrap();
    assert_eq!(first.items.len(), 3);
    assert_eq!(first.items[0].status, FileStatus::Modified);
    assert!(first.items[0]
        .patch
        .as_deref()
        .unwrap()
        .starts_with("@@ -1"));
    assert_eq!(first.items[1].patch, None);
    assert_eq!(first.items[2].status, FileStatus::Renamed);
    assert_eq!(first.items[2].previous_path.as_deref(), Some("docs/a.md"));
    assert_eq!(first.next.as_deref(), Some("2"));
    let last = client.pull_files(&repo(), 3, 2).await.unwrap();
    assert_eq!(last.next, None);
    assert_eq!(
        http.requests()[0].url,
        "https://api.github.com/repos/srctool/graft/pulls/3/files?per_page=100&page=1"
    );
}

#[tokio::test]
async fn a_file_at_a_commit_is_read_raw_with_its_path_encoded_and_refused_when_not_text_or_too_large(
) {
    let http = RecordedHttp::new()
        .respond_bytes(200, &[], "# Titel für Müller\n".as_bytes())
        .respond_bytes(200, &[], &[0xff, 0xfe, 0x00])
        .respond_bytes(200, &[], &vec![b'a'; 1024 * 1024 + 1]);
    let state = GitHubState::default();
    let client = GitHubClient::new(&http, Some(TOKEN), &state);
    let text = client
        .file_at(&repo(), "docs/my notes/README.md", "feat/x")
        .await
        .unwrap();
    assert_eq!(text, "# Titel für Müller\n");
    assert_eq!(
        client.file_at(&repo(), "a.bin", "abc").await.unwrap_err(),
        HostError::NotText
    );
    assert_eq!(
        client.file_at(&repo(), "big.md", "abc").await.unwrap_err(),
        HostError::TooLarge
    );
    let sent = http.requests();
    assert_eq!(
        sent[0].url,
        "https://api.github.com/repos/srctool/graft/contents/docs/my%20notes/README.md?ref=feat%2Fx"
    );
    assert_eq!(
        header(&sent[0], "accept"),
        Some("application/vnd.github.raw+json")
    );
}

#[tokio::test]
async fn a_repeated_rest_request_is_conditional_and_a_304_serves_the_kept_answer() {
    let info = json!({ "full_name": "me/graft", "default_branch": "main",
                       "parent": { "full_name": "srctool/graft" } });
    let http = RecordedHttp::new()
        .respond_with(200, &[("etag", "W/\"abc123\"")], &info)
        .respond_with(304, &[("etag", "W/\"abc123\"")], &Value::Null);
    let state = GitHubState::default();
    let client = GitHubClient::new(&http, Some(TOKEN), &state);
    let first = client
        .repo_info(&HostedRepo::new("github.com", "me", "graft"))
        .await
        .unwrap();
    let second = client
        .repo_info(&HostedRepo::new("github.com", "me", "graft"))
        .await
        .unwrap();
    assert_eq!(first, second);
    assert_eq!(first.target().full_name(), "srctool/graft");
    let sent = http.requests();
    assert_eq!(header(&sent[0], "if-none-match"), None);
    assert_eq!(header(&sent[1], "if-none-match"), Some("W/\"abc123\""));

    // After the account changes nothing is served from the old one.
    state.clear();
    assert!(state.rate_limit().is_none());
    let http = RecordedHttp::new().respond_with(200, &[("etag", "W/\"def\"")], &info);
    let client = GitHubClient::new(&http, Some(TOKEN), &state);
    client
        .repo_info(&HostedRepo::new("github.com", "me", "graft"))
        .await
        .unwrap();
    assert_eq!(header(&http.requests()[0], "if-none-match"), None);
}

#[tokio::test]
async fn every_error_status_has_its_own_error_and_none_shows_the_token_a_header_or_a_url() {
    type Case<'a> = (u16, Vec<(&'a str, &'a str)>, HostError);
    let cases: Vec<Case> = vec![
        (401, vec![], HostError::SignedOut),
        (404, vec![], HostError::NotFound),
        (
            403,
            vec![
                ("x-ratelimit-remaining", "0"),
                ("x-ratelimit-reset", "1766400000"),
            ],
            HostError::RateLimited {
                resets_at: Some(1_766_400_000),
            },
        ),
        (
            429,
            vec![("retry-after", "30")],
            HostError::RateLimited { resets_at: None },
        ),
        (
            403,
            vec![(
                "x-github-sso",
                "required; url=https://github.com/orgs/x/sso?authorization_request=SECRET",
            )],
            HostError::Forbidden { sso: true },
        ),
        (
            403,
            vec![("x-ratelimit-remaining", "10")],
            HostError::Forbidden { sso: false },
        ),
        (502, vec![], HostError::Status(502)),
    ];
    let state = GitHubState::default();
    for (status, headers, expected) in cases {
        let http = RecordedHttp::new().respond_with(
            status,
            &headers,
            &json!({ "message": "Bad credentials" }),
        );
        let client = GitHubClient::new(&http, Some(TOKEN), &state);
        let error = client.repo_info(&repo()).await.unwrap_err();
        assert_eq!(error, expected, "status {status}");
        let shown = format!("{error} {error:?} {}", error.message());
        for secret in [TOKEN, "SECRET", "api.github.com", "Bearer"] {
            assert!(!shown.contains(secret), "{shown}");
        }
        assert!(error.code().starts_with("GRAFT-S-HOSTING-"));
    }
}

#[tokio::test]
async fn graphql_reports_a_rate_limit_inside_a_200_and_an_unknown_error_without_data_is_unexpected()
{
    let http = RecordedHttp::new()
        .respond_with(
            200,
            &[("x-ratelimit-reset", "1766400000")],
            &json!({ "data": null, "errors": [{ "type": "RATE_LIMITED", "message": "API rate limit exceeded" }] }),
        )
        .respond_json(200, &json!({ "data": null, "errors": [{ "message": "boom" }] }))
        // An error beside usable data (a field the account may not see) does not fail the screen.
        .respond_json(
            200,
            &json!({ "data": { "repository": { "pullRequest": pull(1) } },
                     "errors": [{ "type": "FORBIDDEN", "message": "a field" }] }),
        );
    let state = GitHubState::default();
    let client = GitHubClient::new(&http, Some(TOKEN), &state);
    assert_eq!(
        client.pull_request(&repo(), 1).await.unwrap_err(),
        HostError::RateLimited {
            resets_at: Some(1_766_400_000)
        }
    );
    assert_eq!(
        client.pull_request(&repo(), 1).await.unwrap_err(),
        HostError::Unexpected
    );
    // FORBIDDEN is named, so it is an error even with data: the account was refused something it asked for.
    assert_eq!(
        client.pull_request(&repo(), 1).await.unwrap_err(),
        HostError::Forbidden { sso: false }
    );
}

#[tokio::test]
async fn without_a_token_nothing_is_sent_and_a_failed_connection_is_a_network_error() {
    let http = RecordedHttp::new();
    let state = GitHubState::default();
    let signed_out = GitHubClient::new(&http, None, &state);
    assert_eq!(
        signed_out
            .pull_requests(&repo(), Listing::Open, None)
            .await
            .unwrap_err(),
        HostError::SignedOut
    );
    assert!(http.requests().is_empty());

    let http = RecordedHttp::new()
        .respond(Err(HttpError::Network(format!(
            "tls failure for Bearer {TOKEN}"
        ))))
        .respond(Err(HttpError::Denied("not allowed".to_owned())))
        .respond(Err(HttpError::Cancelled));
    let client = GitHubClient::new(&http, Some(TOKEN), &state);
    let network = client.repo_info(&repo()).await.unwrap_err();
    assert_eq!(network, HostError::Network);
    assert!(!format!("{network:?} {}", network.message()).contains(TOKEN));
    assert_eq!(
        client.repo_info(&repo()).await.unwrap_err(),
        HostError::Denied
    );
    assert_eq!(
        client.repo_info(&repo()).await.unwrap_err(),
        HostError::Cancelled
    );
}

#[test]
fn a_low_allowance_is_less_than_a_tenth() {
    use graft_hosting::model::RateLimit;
    let rate = |remaining| RateLimit {
        limit: 5000,
        remaining,
        resets_at: 0,
    };
    assert!(rate(499).is_low());
    assert!(!rate(500).is_low());
}
