// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! GitHub's JSON mapped to the neutral types. The objects are built by hand from GitHub's documented GraphQL
//! and REST shapes: no recorded session, no token, no network.

use graft_hosting::github::{account, change_request, checks, issue, repo_info};
use graft_hosting::http::{HttpClient, HttpError, HttpRequest};
use graft_hosting::model::{ChangeState, CheckState, HostedRepo, IssueState, ReviewState};
use graft_hosting::testing::RecordedHttp;
use serde_json::json;

fn pull() -> serde_json::Value {
    json!({
        "number": 42,
        "title": "Add Markdown preview",
        "state": "OPEN",
        "isDraft": false,
        "url": "https://github.com/srctool/graft/pull/42",
        "createdAt": "2026-12-01T08:00:00Z",
        "updatedAt": "2026-12-02T09:30:00Z",
        "author": { "login": "wiki", "avatarUrl": "https://avatars.githubusercontent.com/u/1" },
        "headRefName": "feat/markdown",
        "baseRefName": "main",
        "headRefOid": "0123456789abcdef0123456789abcdef01234567",
        "isCrossRepository": false,
        "headRepository": { "nameWithOwner": "srctool/graft" },
        "reviewDecision": "APPROVED",
        "comments": { "totalCount": 3 },
        "labels": { "nodes": [{ "name": "ui", "color": "1d76db" }] },
        "commits": { "nodes": [{ "commit": { "statusCheckRollup": { "state": "SUCCESS" } } }] }
    })
}

#[test]
fn a_pull_request_row_is_a_change_request() {
    let cr = change_request(&pull()).unwrap();
    assert_eq!((cr.number, cr.title.as_str()), (42, "Add Markdown preview"));
    assert_eq!(cr.state, ChangeState::Open);
    assert!(!cr.draft);
    assert_eq!(cr.author.as_ref().unwrap().login, "wiki");
    assert_eq!(
        (cr.head_ref.as_str(), cr.base_ref.as_str()),
        ("feat/markdown", "main")
    );
    assert_eq!(
        cr.head_sha.as_deref(),
        Some("0123456789abcdef0123456789abcdef01234567")
    );
    assert_eq!(
        cr.head_repo, None,
        "a branch in the same repository names no other one"
    );
    assert_eq!(cr.review, ReviewState::Approved);
    assert_eq!(cr.checks.unwrap().state, CheckState::Success);
    assert_eq!(cr.comments, 3);
    assert_eq!(cr.labels[0].name, "ui");
    assert_eq!(cr.url, "https://github.com/srctool/graft/pull/42");
}

#[test]
fn a_fork_names_its_head_repository_and_a_deleted_one_names_none() {
    let mut node = pull();
    node["isCrossRepository"] = json!(true);
    node["headRepository"] = json!({ "nameWithOwner": "someone/graft" });
    assert_eq!(
        change_request(&node).unwrap().head_repo,
        Some(HostedRepo::new("github.com", "someone", "graft"))
    );
    node["headRepository"] = json!(null);
    assert_eq!(change_request(&node).unwrap().head_repo, None);
}

#[test]
fn every_state_review_and_check_rollup_maps() {
    for (state, want) in [
        ("OPEN", ChangeState::Open),
        ("CLOSED", ChangeState::Closed),
        ("MERGED", ChangeState::Merged),
    ] {
        let mut node = pull();
        node["state"] = json!(state);
        assert_eq!(change_request(&node).unwrap().state, want, "{state}");
    }
    for (decision, want) in [
        (json!("APPROVED"), ReviewState::Approved),
        (json!("CHANGES_REQUESTED"), ReviewState::ChangesRequested),
        (json!("REVIEW_REQUIRED"), ReviewState::ReviewRequired),
        (json!(null), ReviewState::None),
        (json!("SOMETHING_NEW"), ReviewState::None),
    ] {
        let mut node = pull();
        node["reviewDecision"] = decision.clone();
        assert_eq!(change_request(&node).unwrap().review, want, "{decision}");
    }
    for (rollup, want) in [
        ("SUCCESS", Some(CheckState::Success)),
        ("FAILURE", Some(CheckState::Failure)),
        ("ERROR", Some(CheckState::Failure)),
        ("PENDING", Some(CheckState::Running)),
        ("EXPECTED", Some(CheckState::Running)),
        ("SOMETHING_NEW", None),
    ] {
        let mut node = pull();
        node["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"] = json!(rollup);
        assert_eq!(
            change_request(&node).unwrap().checks.map(|c| c.state),
            want,
            "{rollup}"
        );
    }
}

#[test]
fn a_draft_with_no_author_labels_checks_or_comments_still_maps() {
    let node = json!({
        "number": 7, "title": "wip", "state": "OPEN", "isDraft": true,
        "url": "https://github.com/o/r/pull/7",
        "createdAt": "2026-01-01T00:00:00Z", "updatedAt": "2026-01-01T00:00:00Z",
        "author": null, "headRefName": "wip", "baseRefName": "main",
        "commits": { "nodes": [{ "commit": { "statusCheckRollup": null } }] }
    });
    let cr = change_request(&node).unwrap();
    assert!(cr.draft);
    assert_eq!(cr.author, None, "a deleted account");
    assert_eq!(cr.checks, None, "no checks ran");
    assert!(cr.labels.is_empty());
    assert_eq!(
        (cr.comments, cr.review, cr.head_sha),
        (0, ReviewState::None, None)
    );
}

#[test]
fn what_cannot_be_a_row_is_an_error_not_a_guess() {
    assert!(change_request(&json!({ "title": "no number" })).is_err());
    let mut node = pull();
    node["state"] = json!("DELETED");
    let error = change_request(&node).unwrap_err();
    assert!(error.0.contains("DELETED"), "{error}");
    assert!(change_request(&json!(null)).is_err());
    assert!(issue(&json!({ "number": 1 })).is_err());
}

#[test]
fn an_issue_row_is_an_issue() {
    let node = json!({
        "number": 9, "title": "It crashes", "state": "CLOSED",
        "url": "https://github.com/o/r/issues/9",
        "createdAt": "2026-02-01T00:00:00Z", "updatedAt": "2026-02-03T00:00:00Z",
        "author": { "login": "reporter" },
        "labels": { "nodes": [{ "name": "bug", "color": "d73a4a" }, { "name": "p1", "color": "b60205" }] },
        "assignees": { "nodes": [{ "login": "wiki", "avatarUrl": null }] },
        "comments": { "totalCount": 12 }
    });
    let i = issue(&node).unwrap();
    assert_eq!((i.number, i.state, i.comments), (9, IssueState::Closed, 12));
    assert_eq!(i.labels.len(), 2);
    assert_eq!(i.assignees[0].login, "wiki");
    assert_eq!(i.author.unwrap().avatar_url, None);
    let mut open = node.clone();
    open["state"] = json!("OPEN");
    assert_eq!(issue(&open).unwrap().state, IssueState::Open);
}

#[test]
fn check_runs_and_commit_statuses_become_checks() {
    let contexts = json!({ "nodes": [
        { "__typename": "CheckRun", "name": "build (ubuntu)", "status": "COMPLETED", "conclusion": "SUCCESS",
          "detailsUrl": "https://github.com/o/r/actions/runs/1", "title": "Build passed",
          "startedAt": "2026-03-01T10:00:00Z", "completedAt": "2026-03-01T10:02:00Z", "isRequired": true },
        { "__typename": "CheckRun", "name": "build (windows)", "status": "COMPLETED", "conclusion": "TIMED_OUT" },
        { "__typename": "CheckRun", "name": "lint", "status": "IN_PROGRESS", "conclusion": null,
          "startedAt": "2026-03-01T10:00:00Z" },
        { "__typename": "CheckRun", "name": "deploy", "status": "QUEUED" },
        { "__typename": "CheckRun", "name": "optional", "status": "COMPLETED", "conclusion": "NEUTRAL" },
        { "__typename": "CheckRun", "name": "docs", "status": "COMPLETED", "conclusion": "SKIPPED" },
        { "__typename": "CheckRun", "name": "e2e", "status": "COMPLETED", "conclusion": "CANCELLED" },
        { "__typename": "CheckRun", "name": "gate", "status": "COMPLETED", "conclusion": "ACTION_REQUIRED" },
        { "__typename": "StatusContext", "context": "ci/legacy", "state": "FAILURE",
          "targetUrl": "https://ci.example/1", "description": "Build failed", "createdAt": "2026-03-01T09:00:00Z" },
        { "__typename": "StatusContext", "context": "ci/waiting", "state": "PENDING" },
        { "__typename": "SomethingGithubAddsLater", "id": "x" }
    ]});
    let got = checks(&contexts).unwrap();
    let states: Vec<_> = got.iter().map(|c| (c.name.as_str(), c.state)).collect();
    assert_eq!(
        states,
        vec![
            ("build (ubuntu)", CheckState::Success),
            ("build (windows)", CheckState::Failure),
            ("lint", CheckState::Running),
            ("deploy", CheckState::Queued),
            ("optional", CheckState::Neutral),
            ("docs", CheckState::Skipped),
            ("e2e", CheckState::Cancelled),
            ("gate", CheckState::ActionRequired),
            ("ci/legacy", CheckState::Failure),
            ("ci/waiting", CheckState::Running),
        ]
    );
    let first = &got[0];
    assert!(first.required);
    assert_eq!(first.summary.as_deref(), Some("Build passed"));
    assert_eq!(
        first.url.as_deref(),
        Some("https://github.com/o/r/actions/runs/1")
    );
    assert_eq!(first.completed_at.as_deref(), Some("2026-03-01T10:02:00Z"));
    assert!(!got[1].required);
    assert_eq!(got[8].summary.as_deref(), Some("Build failed"));
    assert_eq!(
        got[9].completed_at, None,
        "a pending status has not finished"
    );
    assert!(got[1].state.is_failure() && got[2].state.is_pending() && !got[0].state.is_failure());
    assert_eq!(checks(&json!({ "nodes": [] })).unwrap(), vec![]);
    assert_eq!(checks(&json!(null)).unwrap(), vec![]);
}

#[test]
fn a_fork_lists_its_parent() {
    let fork = json!({
        "full_name": "me/graft", "fork": true, "default_branch": "develop",
        "parent": { "full_name": "srctool/graft" }
    });
    let info = repo_info(&fork).unwrap();
    assert_eq!(info.repo, HostedRepo::new("github.com", "me", "graft"));
    assert_eq!(
        info.target(),
        &HostedRepo::new("github.com", "srctool", "graft"),
        "the parent wins"
    );
    assert_eq!(info.default_branch, "develop");
    let plain = json!({ "full_name": "srctool/graft" });
    let info = repo_info(&plain).unwrap();
    assert_eq!(info.target(), &info.repo);
    assert_eq!(info.default_branch, "main");
    assert!(repo_info(&json!({ "name": "x" })).is_err());
}

#[test]
fn the_account_keeps_a_login_and_an_avatar_and_nothing_else() {
    let user = json!({ "login": "wiki", "id": 1, "avatar_url": "https://a/1", "email": "private@example.invalid",
        "name": "Wiki", "plan": { "name": "pro" } });
    let who = account(&user).unwrap();
    assert_eq!(who.login, "wiki");
    let shown = format!("{who:?}");
    assert!(
        !shown.contains("private@") && !shown.contains("pro"),
        "{shown}"
    );
    assert!(account(&json!({})).is_err());
}

#[tokio::test]
async fn the_fake_client_answers_in_order_and_remembers_what_it_was_asked() {
    let http = RecordedHttp::new()
        .respond_json(200, &json!({ "login": "wiki" }))
        .respond(Err(HttpError::Denied(
            "api.github.com is not allowed".to_owned(),
        )));
    let first = http
        .send(
            HttpRequest::get("https://api.github.com/user")
                .with_header("Authorization", "Bearer secret"),
        )
        .await
        .unwrap();
    assert_eq!(first.status, 200);
    assert_eq!(first.header("content-type"), Some("application/json"));
    assert_eq!(first.json().unwrap()["login"], "wiki");
    let second = http
        .send(HttpRequest::get("https://api.github.com/x"))
        .await;
    assert!(matches!(second, Err(HttpError::Denied(_))));
    let third = http
        .send(HttpRequest::get("https://api.github.com/y"))
        .await;
    assert!(
        matches!(third, Err(HttpError::Network(_))),
        "an unscripted request is an error, not a hang"
    );
    let seen = http.requests();
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[0].url, "https://api.github.com/user");
    let body = HttpRequest::post_json(
        "https://api.github.com/graphql",
        &json!({ "query": "{ viewer { login } }" }),
    );
    assert_eq!(body.method, "POST");
    assert!(String::from_utf8(body.body.unwrap())
        .unwrap()
        .contains("viewer"));
}
