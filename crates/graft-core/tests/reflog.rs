// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The reflog timeline, lost commits and putting a branch back, on real git in a sandbox.

use graft_core::git::CancelToken;
use graft_core::reflog::{
    checkout_detached, lost_commits, read_reflog, restore_branch, ReflogError,
};
use graft_core::testing::{Repo, Sandbox};

fn head(repo: &Repo<'_>, reference: &str) -> String {
    repo.git(&["rev-parse", reference]).trim().to_owned()
}

#[test]
fn a_reset_is_on_the_timeline_and_the_branch_can_go_back() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("reflog");
    let cancel = CancelToken::new();
    repo.commit("one", |t| t.file("a.txt", "1\n"));
    let one = head(&repo, "HEAD");
    repo.commit("two", |t| t.file("a.txt", "2\n"));
    let two = head(&repo, "HEAD");
    repo.git(&["reset", "-q", "--hard", &one]);

    let entries = read_reflog(sandbox.runner(), repo.path(), None, &cancel).unwrap();
    let main: Vec<_> = entries
        .iter()
        .filter(|e| e.reference == "refs/heads/main")
        .collect();
    assert_eq!(main[0].new, one);
    assert_eq!(main[0].old.as_deref(), Some(two.as_str()));
    assert!(main[0].message.starts_with("reset: moving to"), "{main:?}");
    assert_eq!(main.last().unwrap().old, None);
    assert!(entries.iter().any(|e| e.reference == "HEAD"));
    assert!(entries.windows(2).all(|w| w[0].time >= w[1].time));
    let only = read_reflog(
        sandbox.runner(),
        repo.path(),
        Some("refs/heads/main"),
        &cancel,
    )
    .unwrap();
    assert_eq!(only.len(), main.len());

    std::fs::write(repo.path().join("new.txt"), "kept\n").unwrap();
    restore_branch(sandbox.runner(), repo.path(), "main", &two, &cancel).unwrap();
    assert_eq!(head(&repo, "main"), two);
    assert_eq!(
        std::fs::read_to_string(repo.path().join("new.txt")).unwrap(),
        "kept\n"
    );

    // A branch that is not checked out moves without touching the working tree.
    repo.git(&["branch", "other", &two]);
    restore_branch(sandbox.runner(), repo.path(), "other", &one, &cancel).unwrap();
    assert_eq!(head(&repo, "other"), one);
    assert_eq!(head(&repo, "HEAD"), two);

    checkout_detached(sandbox.runner(), repo.path(), &one, &cancel).unwrap();
    assert_eq!(head(&repo, "HEAD"), one);
    assert_eq!(head(&repo, "main"), two);

    assert!(matches!(
        restore_branch(sandbox.runner(), repo.path(), "gone", &one, &cancel),
        Err(ReflogError::NoBranch(_))
    ));
    assert!(matches!(
        restore_branch(sandbox.runner(), repo.path(), "main", "--all", &cancel),
        Err(ReflogError::NoCommit(_))
    ));
}

#[test]
fn a_deleted_branch_is_found_again() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("lost");
    let cancel = CancelToken::new();
    repo.commit("start", |t| t.file("a.txt", "1\n"));
    repo.git(&["switch", "-q", "-c", "side"]);
    repo.commit("work nobody merged", |t| t.file("b.txt", "2\n"));
    let lost = head(&repo, "HEAD");
    repo.git(&["switch", "-q", "main"]);
    assert_eq!(
        lost_commits(sandbox.runner(), repo.path(), 10, &cancel).unwrap(),
        []
    );
    repo.git(&["branch", "-q", "-D", "side"]);
    let found = lost_commits(sandbox.runner(), repo.path(), 10, &cancel).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, lost);
    assert_eq!(found[0].subject, "work nobody merged");
}

#[test]
fn a_repository_with_no_commit_has_an_empty_timeline() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("empty");
    let cancel = CancelToken::new();
    let entries = read_reflog(sandbox.runner(), repo.path(), None, &cancel).unwrap();
    assert_eq!(entries, []);
}
