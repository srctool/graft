// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Branch and tag actions against real git in a sandbox with a local bare remote.

use std::path::PathBuf;

use graft_core::branch::BranchError;
use graft_core::git::CancelToken;
use graft_core::refs::{
    checkout_tag, create_tag, delete_branch, delete_tag, rename_branch, set_upstream, CreateTag,
    Deleted,
};
use graft_core::sync::{push, PushRequest, PushTarget};
use graft_core::testing::Sandbox;

fn cancel() -> CancelToken {
    CancelToken::new()
}

/// A clone of a bare `origin` with `main` pushed.
fn world(sandbox: &Sandbox) -> (PathBuf, PathBuf) {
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
    sandbox.git(&work, &["clone", "--quiet", origin.to_str().unwrap(), "a"]);
    let a = work.join("a");
    sandbox.git(&a, &["commit", "--quiet", "--allow-empty", "-m", "first"]);
    sandbox.git(&a, &["push", "--quiet", "-u", "origin", "main"]);
    (a, origin)
}

#[test]
fn a_branch_with_its_own_commits_is_listed_before_it_is_deleted() {
    let sandbox = Sandbox::new();
    let (a, _) = world(&sandbox);
    let run = sandbox.runner();
    sandbox.git(&a, &["switch", "--quiet", "-c", "topic"]);
    sandbox.git(
        &a,
        &["commit", "--quiet", "--allow-empty", "-m", "only here"],
    );
    sandbox.git(&a, &["switch", "--quiet", "main"]);

    rename_branch(run, &a, "topic", "feature", &cancel()).unwrap();
    assert!(matches!(
        rename_branch(run, &a, "feature", "main", &cancel()),
        Err(BranchError::AlreadyExists(_))
    ));
    assert!(matches!(
        rename_branch(run, &a, "feature", "a..b", &cancel()),
        Err(BranchError::InvalidName(_))
    ));
    let Deleted::Unmerged(lost) = delete_branch(run, &a, "feature", false, &cancel()).unwrap()
    else {
        panic!("deleted without asking");
    };
    assert_eq!(lost.len(), 1);
    assert_eq!(lost[0].subject, "only here");
    assert_eq!(
        delete_branch(run, &a, "feature", true, &cancel()).unwrap(),
        Deleted::Done
    );
    assert!(delete_branch(run, &a, "main", false, &cancel()).is_err());
    assert!(delete_branch(run, &a, "--all", true, &cancel()).is_err());
}

#[test]
fn an_upstream_is_set_and_unset() {
    let sandbox = Sandbox::new();
    let (a, _) = world(&sandbox);
    let run = sandbox.runner();
    sandbox.git(&a, &["branch", "--no-track", "loose"]);
    set_upstream(run, &a, "loose", Some("origin/main"), &cancel()).unwrap();
    assert_eq!(
        sandbox
            .git(&a, &["rev-parse", "--abbrev-ref", "loose@{u}"])
            .trim(),
        "origin/main"
    );
    set_upstream(run, &a, "loose", None, &cancel()).unwrap();
    assert_eq!(
        sandbox
            .git(&a, &["config", "--default", "", "branch.loose.merge"])
            .trim(),
        ""
    );
}

#[test]
fn tags_are_made_pushed_checked_out_and_deleted() {
    let sandbox = Sandbox::new();
    let (a, origin) = world(&sandbox);
    let run = sandbox.runner();
    let tag = |name: &str, message: Option<&str>| CreateTag {
        name: name.to_owned(),
        message: message.map(str::to_owned),
        ..CreateTag::default()
    };
    create_tag(run, &a, &tag("light", None), &cancel()).unwrap();
    create_tag(run, &a, &tag("v1", Some("-first release")), &cancel()).unwrap();
    assert_eq!(
        sandbox.git(&a, &["cat-file", "-t", "light"]).trim(),
        "commit"
    );
    assert_eq!(sandbox.git(&a, &["cat-file", "-t", "v1"]).trim(), "tag");
    assert!(matches!(
        create_tag(run, &a, &tag("v1", None), &cancel()),
        Err(BranchError::AlreadyExists(_))
    ));
    assert!(matches!(
        create_tag(run, &a, &tag("a..b", None), &cancel()),
        Err(BranchError::InvalidName(_))
    ));
    let unsigned = CreateTag {
        sign: true,
        ..tag("s", None)
    };
    assert!(matches!(
        create_tag(run, &a, &unsigned, &cancel()),
        Err(BranchError::TagMessage)
    ));

    let mut request = PushRequest::branch("origin");
    request.target = PushTarget::AllTags;
    push(run, &a, &request, &cancel(), None).unwrap();
    assert_eq!(sandbox.git(&origin, &["tag"]), "light\nv1\n");
    request.target = PushTarget::DeleteTag("light".to_owned());
    push(run, &a, &request, &cancel(), None).unwrap();
    assert_eq!(sandbox.git(&origin, &["tag"]), "v1\n");

    checkout_tag(run, &a, "v1", &cancel()).unwrap();
    assert_eq!(sandbox.git(&a, &["branch", "--show-current"]), "");
    delete_tag(run, &a, "v1", &cancel()).unwrap();
    assert_eq!(sandbox.git(&a, &["tag"]), "light\n");
}

#[test]
fn a_remote_branch_that_moved_is_not_deleted() {
    let sandbox = Sandbox::new();
    let (a, origin) = world(&sandbox);
    let run = sandbox.runner();
    let old = sandbox.git(&a, &["rev-parse", "HEAD"]).trim().to_owned();
    sandbox.git(&a, &["push", "--quiet", "origin", "main:topic"]);
    sandbox.git(&a, &["commit", "--quiet", "--allow-empty", "-m", "more"]);
    sandbox.git(&a, &["push", "--quiet", "origin", "main:topic"]);
    let mut request = PushRequest::branch("origin");
    request.target = PushTarget::DeleteBranch("topic".to_owned());
    request.expected = Some(old);
    assert!(push(run, &a, &request, &cancel(), None).is_err());
    request.expected = Some(
        sandbox
            .git(&origin, &["rev-parse", "topic"])
            .trim()
            .to_owned(),
    );
    push(run, &a, &request, &cancel(), None).unwrap();
    assert_eq!(sandbox.git(&origin, &["branch", "--list", "topic"]), "");
}
