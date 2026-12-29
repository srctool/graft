// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Fetch and pull across repositories, on real git in a sandbox.

use std::path::{Path, PathBuf};

use graft_core::git::CancelToken;
use graft_core::many::{pull_one, repo_state, Pulled, RepoState};
use graft_core::testing::Sandbox;

fn pull(sandbox: &Sandbox, at: &Path) -> Pulled {
    pull_one(sandbox.runner(), at, &at.join(".git"), &CancelToken::new()).unwrap()
}

fn state(sandbox: &Sandbox, at: &Path) -> RepoState {
    repo_state(sandbox.runner(), at, &at.join(".git"), &CancelToken::new()).unwrap()
}

#[test]
fn only_a_clean_repository_that_is_behind_is_fast_forwarded() {
    let sandbox = Sandbox::new();
    let origin = sandbox.repo("origin");
    origin.commit("one", |t| t.file("a.txt", "a\n"));
    let work = sandbox.work_dir();
    let clone = |name: &str| -> PathBuf {
        let folder = work.join(name);
        sandbox.git(
            &work,
            &["clone", "-q", origin.path().to_str().unwrap(), name],
        );
        folder
    };
    let (behind, dirty, ahead, lone) = (
        clone("behind"),
        clone("dirty"),
        clone("ahead"),
        clone("lone"),
    );
    origin.commit("two", |t| t.file("a.txt", "b\n"));
    std::fs::write(dirty.join("a.txt"), "mine\n").unwrap();
    std::fs::write(behind.join("new.txt"), "untracked\n").unwrap();
    sandbox.git(&ahead, &["commit", "-q", "--allow-empty", "-m", "local"]);
    sandbox.git(&lone, &["branch", "--unset-upstream"]);

    assert_eq!(pull(&sandbox, &behind), Pulled::Pulled);
    assert_eq!(
        std::fs::read_to_string(behind.join("a.txt")).unwrap(),
        "b\n"
    );
    assert_eq!(pull(&sandbox, &behind), Pulled::UpToDate);
    assert_eq!(state(&sandbox, &behind).changes, 1);
    assert!(matches!(pull(&sandbox, &dirty), Pulled::Skipped(why) if why.contains("uncommitted")));
    assert_eq!(
        std::fs::read_to_string(dirty.join("a.txt")).unwrap(),
        "mine\n"
    );
    assert!(matches!(pull(&sandbox, &ahead), Pulled::Skipped(why) if why.contains("diverged")));
    assert!(matches!(pull(&sandbox, &lone), Pulled::Skipped(why) if why.contains("no upstream")));
    assert_eq!(state(&sandbox, &dirty).behind, 1);
}
