// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Commit and amend against real git in a sandbox: the message, sign-off, amend with and without a new
//! message, hooks and `--no-verify`, and the refusals.

use graft_core::commit::{commit, CommitError, CommitRequest};
use graft_core::git::CancelToken;
use graft_core::testing::{Repo, Sandbox};

fn write(repo: &Repo, path: &str, content: &str) {
    std::fs::write(repo.path().join(path), content).unwrap();
}

fn run(sandbox: &Sandbox, repo: &Repo, request: &CommitRequest) -> Result<String, CommitError> {
    commit(sandbox.runner(), repo.path(), request, &CancelToken::new())
}

fn message(repo: &Repo) -> String {
    repo.git(&["log", "-1", "--format=%B"])
}

fn say(text: &str) -> CommitRequest {
    CommitRequest {
        message: Some(text.to_owned()),
        ..CommitRequest::default()
    }
}

#[test]
fn a_commit_takes_the_message_exactly_and_returns_the_new_head() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("plain");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    write(&repo, "a.txt", "b\n");
    repo.git(&["add", "a.txt"]);
    // A `#` line stays (it is not an editor buffer), blank lines inside stay, trailing space is trimmed.
    let text = "feat: change é 日本\n\nBody line\n# not a comment\n\nlast   \n\n";
    let id = run(&sandbox, &repo, &say(text)).unwrap();
    assert_eq!(id, repo.git(&["rev-parse", "HEAD"]).trim());
    assert_eq!(
        message(&repo),
        "feat: change é 日本\n\nBody line\n# not a comment\n\nlast\n\n"
    );
    assert_eq!(repo.git(&["rev-list", "--count", "HEAD"]).trim(), "2");
}

#[test]
fn the_first_commit_in_an_empty_repository() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("unborn");
    write(&repo, "first.txt", "hello\n");
    repo.git(&["add", "first.txt"]);
    let id = run(&sandbox, &repo, &say("first")).unwrap();
    assert_eq!(id, repo.git(&["rev-parse", "HEAD"]).trim());
}

#[test]
fn sign_off_adds_the_trailer_and_nothing_else_does() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("signoff");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    write(&repo, "a.txt", "b\n");
    repo.git(&["add", "a.txt"]);
    run(&sandbox, &repo, &say("no trailer")).unwrap();
    assert!(!message(&repo).contains("Signed-off-by"));

    write(&repo, "a.txt", "c\n");
    repo.git(&["add", "a.txt"]);
    run(
        &sandbox,
        &repo,
        &CommitRequest {
            sign_off: true,
            ..say("with trailer")
        },
    )
    .unwrap();
    let text = message(&repo);
    assert!(
        text.starts_with("with trailer\n\nSigned-off-by: "),
        "{text}"
    );
}

#[test]
fn amend_with_a_message_replaces_it_and_takes_what_is_staged() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("amend");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    repo.commit("old message", |t| t.file("b.txt", "b\n"));
    let before = repo.git(&["rev-parse", "HEAD"]);
    write(&repo, "c.txt", "c\n");
    repo.git(&["add", "c.txt"]);
    let id = run(
        &sandbox,
        &repo,
        &CommitRequest {
            amend: true,
            ..say("new message")
        },
    )
    .unwrap();
    assert_ne!(id, before.trim());
    assert_eq!(message(&repo), "new message\n\n");
    assert_eq!(repo.git(&["rev-list", "--count", "HEAD"]).trim(), "2");
    assert_eq!(
        repo.git(&["show", "--name-only", "--format=", "HEAD"]),
        "b.txt\nc.txt\n"
    );
}

#[test]
fn amend_without_a_message_keeps_the_old_one_and_can_sign_off() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("amend-keep");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    repo.commit("keep me", |t| t.file("b.txt", "b\n"));
    let id = run(
        &sandbox,
        &repo,
        &CommitRequest {
            message: None,
            amend: true,
            sign_off: true,
            no_verify: false,
        },
    )
    .unwrap();
    assert_eq!(id, repo.git(&["rev-parse", "HEAD"]).trim());
    let text = message(&repo);
    assert!(text.starts_with("keep me\n\nSigned-off-by: "), "{text}");
}

#[test]
fn an_empty_message_and_an_empty_index_are_refused_before_git_runs() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("refused");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    assert!(matches!(
        run(&sandbox, &repo, &say("   \n")),
        Err(CommitError::EmptyMessage)
    ));
    assert!(matches!(
        run(&sandbox, &repo, &CommitRequest::default()),
        Err(CommitError::EmptyMessage)
    ));
    assert!(matches!(
        run(&sandbox, &repo, &say("nothing to commit")),
        Err(CommitError::NothingStaged)
    ));
    assert_eq!(repo.git(&["rev-list", "--count", "HEAD"]).trim(), "1");
}

#[test]
fn a_merge_with_nothing_left_to_stage_can_be_concluded() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("merge");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    repo.git(&["checkout", "--quiet", "-b", "other"]);
    repo.commit("other", |t| t.file("b.txt", "b\n"));
    repo.git(&["checkout", "--quiet", "main"]);
    repo.commit("main", |t| t.file("c.txt", "c\n"));
    repo.git(&["merge", "--no-commit", "--no-ff", "other"]);
    repo.git(&["add", "-A"]);
    let id = run(&sandbox, &repo, &say("Merge other")).unwrap();
    assert_eq!(id, repo.git(&["rev-parse", "HEAD"]).trim());
    assert_eq!(
        repo.git(&["rev-list", "--parents", "-n1", "HEAD"])
            .split(' ')
            .count(),
        3
    );
}

#[cfg(unix)]
mod hooks {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn failing_hook(repo: &Repo) {
        let hooks = repo.path().join(".git/hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        let hook = hooks.join("pre-commit");
        std::fs::write(&hook, "#!/bin/sh\necho 'hook says no' >&2\nexit 1\n").unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn a_failing_hook_fails_the_commit_with_its_message_and_no_verify_skips_it() {
        let sandbox = Sandbox::new();
        let repo = sandbox.repo("hooks");
        repo.commit("init", |t| t.file("a.txt", "a\n"));
        failing_hook(&repo);
        write(&repo, "a.txt", "b\n");
        repo.git(&["add", "a.txt"]);

        let err = run(&sandbox, &repo, &say("blocked")).unwrap_err();
        assert!(err.to_string().contains("hook says no"), "{err}");
        assert_eq!(repo.git(&["rev-list", "--count", "HEAD"]).trim(), "1");

        let request = CommitRequest {
            no_verify: true,
            ..say("skipped")
        };
        run(&sandbox, &repo, &request).unwrap();
        assert_eq!(repo.git(&["rev-list", "--count", "HEAD"]).trim(), "2");
    }
}
