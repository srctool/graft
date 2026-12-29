// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Blame and file history, on real git in a sandbox.

use graft_core::blame::{blame, file_history, Blame, BlameError};
use graft_core::git::CancelToken;
use graft_core::testing::{Repo, Sandbox};
use graft_core::text::GitPath;

fn head(repo: &Repo<'_>) -> String {
    repo.git(&["rev-parse", "HEAD"]).trim().to_owned()
}

/// Each line's text and the subject of the commit that wrote it.
fn written(found: &Blame) -> Vec<(&str, &str)> {
    found
        .lines
        .iter()
        .map(|l| (l.text.as_str(), found.commits[l.commit].subject.as_str()))
        .collect()
}

#[test]
fn lines_keep_their_author_through_a_rename() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("blame");
    let cancel = CancelToken::new();
    // Where the system allows it, a name git has to quote in porcelain output. Windows has none.
    let old = if cfg!(windows) {
        "old name.txt"
    } else {
        "old \"name\".txt"
    };
    repo.commit("one", |t| t.file(old, "a\nb\nc\nd\ne\n"));
    let one = head(&repo);
    repo.git(&["mv", old, "new.txt"]);
    repo.git(&["commit", "-qm", "two"]);
    repo.commit("three", |t| t.file("new.txt", "a\nb\nc\nd\nE\n"));
    let three = head(&repo);
    std::fs::write(repo.path().join("new.txt"), "a\nb\nc\nd\nE\nnot yet\n").unwrap();

    let path = GitPath::from("new.txt");
    let found = blame(sandbox.runner(), repo.path(), &path, None, &cancel).unwrap();
    assert_eq!(
        written(&found)[..5],
        [
            ("a", "one"),
            ("b", "one"),
            ("c", "one"),
            ("d", "one"),
            ("E", "three")
        ]
    );
    assert_eq!(found.lines[0].path, GitPath::from(old));
    assert_eq!(found.lines[4].previous.as_ref().unwrap().path, path);
    assert!(found.commits[found.lines[5].commit].is_uncommitted());
    assert_eq!(found.lines[5].final_line, 6);

    let at_one = blame(
        sandbox.runner(),
        repo.path(),
        &GitPath::from(old),
        Some(&one),
        &cancel,
    )
    .unwrap();
    assert_eq!(at_one.lines.len(), 5);
    assert_eq!(at_one.commits.len(), 1);

    let history = file_history(sandbox.runner(), repo.path(), &path, None, 100, &cancel).unwrap();
    let seen: Vec<_> = history
        .iter()
        .map(|c| (c.subject.as_str(), c.status))
        .collect();
    assert_eq!(seen, [("three", 'M'), ("two", 'R'), ("one", 'A')]);
    assert_eq!(history[0].id, three);
    assert_eq!(history[1].previous_path, Some(GitPath::from(old)));
    assert_eq!(history[2].path, GitPath::from(old));
    let two = file_history(sandbox.runner(), repo.path(), &path, None, 2, &cancel).unwrap();
    assert_eq!(two.len(), 2);
}

#[test]
fn a_listed_reformatting_is_looked_past() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("ignore-revs");
    let cancel = CancelToken::new();
    repo.commit("one", |t| t.file("a.txt", "x=1\n"));
    repo.commit("reformat", |t| t.file("a.txt", "x = 1;\n"));
    let reformat = head(&repo);
    std::fs::write(
        repo.path().join(".git-blame-ignore-revs"),
        format!("{reformat}\n"),
    )
    .unwrap();

    let found = blame(
        sandbox.runner(),
        repo.path(),
        &GitPath::from("a.txt"),
        None,
        &cancel,
    )
    .unwrap();
    assert_eq!(written(&found), [("x = 1;", "one")]);
}

#[test]
fn what_cannot_be_blamed_is_refused() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("refused");
    let cancel = CancelToken::new();
    repo.commit("one", |t| {
        t.file("bin", b"a\0b".as_slice());
        t.file("a.txt", "a\n");
    });
    let run = |path: &str, rev: Option<&str>| {
        blame(
            sandbox.runner(),
            repo.path(),
            &GitPath::from(path),
            rev,
            &cancel,
        )
    };

    assert!(matches!(run("bin", None), Err(BlameError::Binary)));
    assert!(matches!(run("gone.txt", None), Err(BlameError::File(_))));
    assert!(matches!(run("../a.txt", None), Err(BlameError::File(_))));
    assert!(matches!(
        run("a.txt", Some("--output=x")),
        Err(BlameError::NoCommit(_))
    ));
}

#[test]
fn a_name_that_looks_like_a_pattern_is_only_a_name() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("literal");
    let cancel = CancelToken::new();
    repo.commit("one", |t| {
        t.file("[ab].txt", "pattern\n");
        t.file("a.txt", "a\n");
    });
    repo.commit("two", |t| t.file("a.txt", "b\n"));

    let history = file_history(
        sandbox.runner(),
        repo.path(),
        &GitPath::from("[ab].txt"),
        None,
        100,
        &cancel,
    )
    .unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].subject, "one");
}
