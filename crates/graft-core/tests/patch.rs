// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Patches on real repositories: commits travel with their authors, changes come out and go back in.

use graft_core::git::CancelToken;
use graft_core::integrate::{Integrate, Resume};
use graft_core::patch::{Applied, Kind, PatchError, Patches};
use graft_core::session::{detect_operation, Operation};
use graft_core::testing::{Repo, Sandbox};

fn read(repo: &Repo<'_>, name: &str) -> String {
    std::fs::read_to_string(repo.path().join(name)).unwrap_or_default()
}

fn with<T>(sandbox: &Sandbox, repo: &Repo<'_>, job: impl FnOnce(&Patches<'_>) -> T) -> T {
    let cancel = CancelToken::new();
    let git_dir = repo.path().join(".git");
    job(&Patches {
        runner: sandbox.runner(),
        cwd: repo.path(),
        git_dir: &git_dir,
        cancel: &cancel,
    })
}

#[test]
fn commits_make_a_patch_that_keeps_their_author_and_message() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("patches");
    repo.commit("init", |t| t.file("a.txt", "one\n"));
    repo.git(&["switch", "-q", "-c", "topic"]);
    std::fs::write(repo.path().join("a.txt"), "one\ntwo\n").unwrap();
    repo.git(&[
        "commit",
        "-qam",
        "add two",
        "--author=Ada <ada@example.com>",
    ]);
    repo.commit("add b", |t| t.file("b.bin", "\0\u{1}\u{2}"));

    let patch = with(&sandbox, &repo, |p| p.of_range("main", "topic", true)).unwrap();
    repo.git(&["switch", "-q", "main"]);
    let preview = with(&sandbox, &repo, |p| p.preview(&patch)).unwrap();
    assert_eq!(preview.kind, Kind::Mail);
    assert_eq!(preview.subjects, ["add two", "add b"]);
    assert_eq!(preview.files.len(), 2);
    assert!(preview.clean);

    assert_eq!(
        with(&sandbox, &repo, |p| p.commit(&patch)).unwrap(),
        Applied::Done
    );
    let log = repo.git(&["log", "--format=%an %s", "-2"]);
    assert_eq!(log.lines().nth(1), Some("Ada add two"));
    assert_eq!(repo.git(&["status", "--porcelain"]), "");
}

#[test]
fn changes_new_files_included_come_out_without_touching_the_index_and_go_back_in() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("changes");
    repo.commit("init", |t| {
        t.file("a.txt", "one\n");
        t.file("c.txt", "c\n");
    });
    std::fs::write(repo.path().join("a.txt"), "one\ntwo\n").unwrap();
    std::fs::write(repo.path().join("c.txt"), "changed\n").unwrap();
    std::fs::write(repo.path().join("new.txt"), "n\n").unwrap();
    let before = repo.git(&["status", "--porcelain"]);

    let all = with(&sandbox, &repo, |p| p.of_changes(&[])).unwrap();
    let one = with(&sandbox, &repo, |p| p.of_changes(&["a.txt".into()])).unwrap();
    assert_eq!(repo.git(&["status", "--porcelain"]), before);
    assert!(!String::from_utf8_lossy(&one).contains("c.txt"));

    repo.git(&["checkout", "-q", "."]);
    std::fs::remove_file(repo.path().join("new.txt")).unwrap();
    // A pasted patch often loses its last newline.
    let pasted = &all[..all.len() - 1];
    assert_eq!(
        with(&sandbox, &repo, |p| p.apply(pasted)).unwrap(),
        Applied::Done
    );
    assert_eq!(
        (
            read(&repo, "a.txt").as_str(),
            read(&repo, "new.txt").as_str()
        ),
        ("one\ntwo\n", "n\n")
    );
    assert!(matches!(
        with(&sandbox, &repo, |p| p.apply(b"hello")),
        Err(PatchError::NotAPatch)
    ));
    assert!(matches!(
        with(&sandbox, &repo, |p| p.of_range("HEAD", "HEAD", false)),
        Err(PatchError::Nothing)
    ));
}

#[test]
fn a_patch_that_clashes_stops_as_an_am_that_can_be_aborted() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("clash");
    repo.commit("init", |t| t.file("a.txt", "one\n"));
    repo.commit("theirs", |t| t.file("a.txt", "theirs\n"));
    let patch = with(&sandbox, &repo, |p| p.of_commits(&["HEAD".to_owned()])).unwrap();
    repo.git(&["reset", "-q", "--hard", "HEAD~1"]);
    repo.commit("mine", |t| t.file("a.txt", "mine\n"));

    assert!(!with(&sandbox, &repo, |p| p.preview(&patch)).unwrap().clean);
    assert_eq!(
        with(&sandbox, &repo, |p| p.commit(&patch)).unwrap(),
        Applied::Conflicts
    );
    let git_dir = repo.path().join(".git");
    assert_eq!(detect_operation(&git_dir), Some(Operation::Am));
    assert!(matches!(
        with(&sandbox, &repo, |p| p.apply(&patch)),
        Err(PatchError::Busy)
    ));
    let cancel = CancelToken::new();
    Integrate {
        runner: sandbox.runner(),
        cwd: repo.path(),
        git_dir: &git_dir,
        cancel: &cancel,
    }
    .resume(Resume::Abort)
    .unwrap();
    assert_eq!(detect_operation(&git_dir), None);
    assert_eq!(read(&repo, "a.txt"), "mine\n");
}
