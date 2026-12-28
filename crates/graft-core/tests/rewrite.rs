// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The backups a rewrite is made under, on real repositories. The rewrite itself needs `git filter-repo`, which
//! is not on every machine: that test says so and passes without it.

use graft_core::git::CancelToken;
use graft_core::rewrite::{Operation, Rewrite, RewriteError};
use graft_core::testing::{Repo, Sandbox};

fn with<T>(sandbox: &Sandbox, repo: &Repo<'_>, job: impl FnOnce(&Rewrite<'_>) -> T) -> T {
    let cancel = CancelToken::new();
    job(&Rewrite {
        runner: sandbox.runner(),
        cwd: repo.path(),
        git_dir: &repo.path().join(".git"),
        cancel: &cancel,
    })
}

#[test]
fn every_ref_is_backed_up_put_back_and_forgotten() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("backed");
    repo.commit("one", |t| t.file("a.txt", "one\n"));
    repo.git(&["tag", "v1"]);
    repo.git(&["branch", "side"]);
    let first = repo.git(&["rev-parse", "HEAD"]);

    let id = with(&sandbox, &repo, |r| r.backup(100)).unwrap();
    assert_eq!(id, "100");
    assert_eq!(with(&sandbox, &repo, |r| r.backup(100)).unwrap(), "100-2");
    assert_eq!(with(&sandbox, &repo, |r| r.backups()).unwrap().len(), 2);

    repo.commit("two", |t| t.file("a.txt", "two\n"));
    repo.git(&["branch", "-f", "side", "HEAD"]);
    repo.git(&["tag", "-d", "v1"]);

    std::fs::write(repo.path().join("a.txt"), "unsaved\n").unwrap();
    assert!(matches!(
        with(&sandbox, &repo, |r| r.restore(&id)),
        Err(RewriteError::Dirty)
    ));
    repo.git(&["checkout", "-q", "a.txt"]);

    with(&sandbox, &repo, |r| r.restore(&id)).unwrap();
    for name in ["HEAD", "side", "v1"] {
        assert_eq!(repo.git(&["rev-parse", name]), first, "{name}");
    }
    assert_eq!(
        std::fs::read_to_string(repo.path().join("a.txt")).unwrap(),
        "one\n"
    );

    with(&sandbox, &repo, |r| r.forget(&id)).unwrap();
    assert_eq!(with(&sandbox, &repo, |r| r.backups()).unwrap().len(), 1);
    assert!(with(&sandbox, &repo, |r| r.restore("../x")).is_err());
}

#[test]
fn a_preview_counts_and_a_removed_path_is_gone_with_the_backup_left() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("removed");
    repo.commit("one", |t| t.file("a.txt", "one\n"));
    repo.commit("two", |t| t.file("secret.txt", "s\n"));
    let remove = Operation::RemovePath {
        path: "secret.txt".to_owned(),
    };
    let preview = with(&sandbox, &repo, |r| r.preview(&remove)).unwrap();
    assert_eq!(preview.commits, Some(1));

    if !with(&sandbox, &repo, |r| r.installed()) {
        assert!(matches!(
            with(&sandbox, &repo, |r| r.run(&remove, 1)),
            Err(RewriteError::NotInstalled)
        ));
        eprintln!("git filter-repo is not installed: the rewrite itself is not tested");
        return;
    }
    let id = with(&sandbox, &repo, |r| r.run(&remove, 1)).unwrap();
    assert!(!repo.path().join("secret.txt").exists());
    assert_eq!(repo.git(&["status", "--porcelain"]), "");
    assert_eq!(repo.git(&["log", "--branches", "--", "secret.txt"]), "");
    with(&sandbox, &repo, |r| r.restore(&id)).unwrap();
    assert!(repo.path().join("secret.txt").exists());
}
