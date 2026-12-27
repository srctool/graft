// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The worktree actions against real git.

use graft_core::git::CancelToken;
use graft_core::testing::Sandbox;
use graft_core::worktree::{Checkout, WorktreeError, Worktrees};

#[test]
fn a_worktree_is_made_locked_moved_and_removed_without_losing_changes() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("main");
    repo.commit("init", |t| t.file("a.txt", "one\n"));
    let cancel = CancelToken::new();
    let trees = Worktrees {
        runner: sandbox.runner(),
        cwd: repo.path(),
        cancel: &cancel,
    };
    let folder = trees
        .add(
            &Checkout::NewBranch {
                name: "feat/x".into(),
                start: "main".into(),
            },
            None,
        )
        .unwrap();
    assert!(folder.ends_with("main.worktrees/feat-x"));
    let listed = trees.list().unwrap();
    assert_eq!(listed[1].branch.as_deref(), Some("feat/x"));
    assert_eq!(trees.standing(&listed[1]).changes, Some(0));
    let path = listed[1].path.clone();

    assert!(matches!(
        trees.remove(&listed[0].path, true),
        Err(WorktreeError::Invalid(_))
    ));
    trees.lock(&path, Some("on a stick")).unwrap();
    assert_eq!(
        trees.list().unwrap()[1].locked.as_deref(),
        Some("on a stick")
    );
    assert!(matches!(
        trees.remove(&path, true),
        Err(WorktreeError::Invalid(_))
    ));
    trees.lock(&path, None).unwrap();

    trees.move_to(&path, "moved").unwrap();
    let path = trees.list().unwrap()[1].path.clone();
    assert!(path.ends_with("moved"));

    std::fs::write(std::path::Path::new(&path).join("new.txt"), "keep me\n").unwrap();
    assert!(matches!(
        trees.remove(&path, false),
        Err(WorktreeError::Dirty)
    ));
    trees.remove(&path, true).unwrap();
    assert_eq!(trees.list().unwrap().len(), 1);
    let stashed = sandbox.git(
        repo.path(),
        &[
            "stash",
            "show",
            "--include-untracked",
            "--name-only",
            "stash@{0}",
        ],
    );
    assert_eq!(stashed.trim(), "new.txt");

    // The branch is still there, so it can get a tree again; a gone folder is pruned.
    let again = trees
        .add(&Checkout::Existing("feat/x".into()), Some("../again"))
        .unwrap();
    std::fs::remove_dir_all(&again).unwrap();
    trees.prune().unwrap();
    assert_eq!(trees.list().unwrap().len(), 1);
    assert!(matches!(
        trees.add(&Checkout::Detached("--force".into()), None),
        Err(WorktreeError::Invalid(_))
    ));
}
