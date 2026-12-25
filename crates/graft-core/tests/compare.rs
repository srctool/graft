// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Comparing two branches, on real git in a sandbox.

use graft_core::compare::{compare, file_patch, CompareError};
use graft_core::git::CancelToken;
use graft_core::testing::Sandbox;
use graft_core::text::GitPath;

fn subjects(commits: &[graft_core::compare::Commit]) -> Vec<&str> {
    commits.iter().map(|c| c.subject.as_str()).collect()
}

#[test]
fn two_branches_show_their_own_commits_their_files_and_their_conflicts() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("compare");
    let cancel = CancelToken::new();
    repo.commit("start", |t| t.file("a.txt", "one\n"));
    repo.git(&["switch", "-q", "-c", "feature"]);
    repo.commit("add b", |t| t.file("b.txt", "b\n"));
    repo.git(&["switch", "-q", "main"]);
    repo.commit("main moves", |t| t.file("c.txt", "c\n"));
    let run = |base: &str, target: &str, direct: bool| {
        compare(sandbox.runner(), repo.path(), base, target, direct, &cancel)
    };

    let found = run("main", "feature", false).unwrap();
    assert_eq!((found.ahead, found.behind), (1, 1));
    assert_eq!(subjects(&found.ahead_commits), ["add b"]);
    assert_eq!(subjects(&found.behind_commits), ["main moves"]);
    let paths = |files: &[graft_core::diff::ChangedFile]| {
        files
            .iter()
            .map(|f| f.path.display().into_owned())
            .collect::<Vec<_>>()
    };
    // From the merge base, what `main` did since is not a change of `feature`'s.
    assert_eq!(paths(&found.files), ["b.txt"]);
    assert_eq!(found.conflicts, Some(vec![]));
    assert_eq!(
        paths(&run("main", "feature", true).unwrap().files),
        ["b.txt", "c.txt"]
    );
    let patch = file_patch(
        sandbox.runner(),
        repo.path(),
        "main",
        "feature",
        false,
        &GitPath::from_bytes("b.txt"),
        None,
        &cancel,
    )
    .unwrap();
    assert!(patch.contains("\n+b\n"), "{patch}");

    repo.git(&["switch", "-q", "feature"]);
    repo.commit("feature edits a", |t| t.file("a.txt", "feature\n"));
    repo.git(&["switch", "-q", "main"]);
    repo.commit("main edits a", |t| t.file("a.txt", "main\n"));
    let head = repo.git(&["rev-parse", "HEAD"]);
    let found = run("main", "feature", false).unwrap();
    assert_eq!(found.conflicts, Some(vec![GitPath::from_bytes("a.txt")]));
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(repo.git(&["status", "--porcelain"]), "");

    assert!(matches!(
        run("main", "--all", false),
        Err(CompareError::NoCommit(_))
    ));
}

#[test]
fn unrelated_histories_have_no_merge_base_and_no_merge_to_try() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("unrelated");
    let cancel = CancelToken::new();
    repo.commit("start", |t| t.file("a.txt", "a\n"));
    repo.git(&["switch", "-q", "--orphan", "apart"]);
    repo.commit("apart", |t| t.file("z.txt", "z\n"));
    let found = compare(
        sandbox.runner(),
        repo.path(),
        "main",
        "apart",
        false,
        &cancel,
    )
    .unwrap();
    assert_eq!(found.merge_base, None);
    assert_eq!(found.conflicts, None);
    assert_eq!((found.ahead, found.behind), (1, 1));
}
