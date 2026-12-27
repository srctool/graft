// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The agent worktrees against real git.

use graft_core::agents::Agents;
use graft_core::git::CancelToken;
use graft_core::testing::Sandbox;

#[test]
fn agents_are_listed_with_their_work_and_what_overlaps() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("main");
    repo.commit("init", |t| {
        t.file("a.txt", "one\n");
        t.file("b.txt", "two\n");
    });
    let cancel = CancelToken::new();
    let agents = Agents {
        runner: sandbox.runner(),
        cwd: repo.path(),
        cancel: &cancel,
    };
    let first = agents.create("main", "agent/first").unwrap();
    assert_eq!(
        repo.git(&["config", "--get", "branch.agent/first.graftBase"])
            .trim(),
        "main"
    );
    // The second is made outside Graft: it has no recorded base.
    let second = first.with_file_name("by-hand");
    let at = second.to_string_lossy().into_owned();
    repo.git(&["worktree", "add", "-q", "-b", "by-hand", &at]);
    // The base moves on; what it did is not the agents' work.
    repo.commit("later", |t| t.file("later.txt", "x\n"));

    std::fs::write(first.join("a.txt"), "one\nmore\n").unwrap();
    sandbox.git(&first, &["commit", "-qam", "grow a"]);
    std::fs::write(first.join("new.txt"), "n\nm\n").unwrap();
    std::fs::write(second.join("a.txt"), "ONE\n").unwrap();

    let list = agents.list().unwrap();
    assert_eq!(list.len(), 2, "{list:?}");
    let of = |name: &str| {
        list.iter()
            .find(|a| a.branch.as_deref() == Some(name))
            .unwrap()
    };
    let one = of("agent/first");
    assert_eq!((one.base.as_str(), one.commits), ("main", 1));
    let paths: Vec<&str> = one.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["a.txt", "new.txt"]);
    assert!(one.files[0].overlaps && !one.files[1].overlaps);
    assert!(one.files[1].untracked);
    assert_eq!(one.files[1].additions, Some(2));
    assert!(one.changed_at.is_some());
    let other = of("by-hand");
    assert_eq!((other.base.as_str(), other.commits), ("main", 0));
    assert!(other.files.iter().all(|f| f.path == "a.txt" && f.overlaps));
}

#[test]
fn a_branch_name_git_would_read_as_an_option_is_refused() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("main");
    repo.commit("init", |t| t.file("a.txt", "one\n"));
    let cancel = CancelToken::new();
    let agents = Agents {
        runner: sandbox.runner(),
        cwd: repo.path(),
        cancel: &cancel,
    };
    assert!(agents.create("main", "--force").is_err());
    assert!(agents.create("--all", "agent/x").is_err());
    assert!(agents.list().unwrap().is_empty());
}

#[test]
fn head_as_a_base_is_remembered_as_what_it_points_to() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("main");
    repo.commit("init", |t| t.file("a.txt", "one\n"));
    let cancel = CancelToken::new();
    let agents = Agents {
        runner: sandbox.runner(),
        cwd: repo.path(),
        cancel: &cancel,
    };
    let folder = agents.create("HEAD", "agent/x").unwrap();
    sandbox.git(&folder, &["commit", "-qm", "work", "--allow-empty"]);
    let list = agents.list().unwrap();
    assert_eq!((list[0].base.as_str(), list[0].commits), ("main", 1));
}
