// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Bisect on real repositories: a planted bad commit is found, and the user's working tree is left alone.

use graft_core::bisect::{BisectError, Bisects, Mark, Start};
use graft_core::git::CancelToken;
use graft_core::testing::{Repo, Sandbox};

/// Twelve commits; the seventh one breaks `state.txt`. An edit is left uncommitted.
fn planted(sandbox: &Sandbox) -> Repo<'_> {
    let repo = sandbox.repo("bisect");
    repo.commit("init", |t| t.file("state.txt", "ok\n"));
    for n in 1..=12 {
        repo.commit(&format!("change {n}"), |t| {
            t.file(&format!("f{n}.txt"), "x\n");
            if n == 7 {
                t.file("state.txt", "broken\n");
            }
        });
    }
    std::fs::write(repo.path().join("f1.txt"), "my edit\n").unwrap();
    repo
}

fn run(sandbox: &Sandbox, repo: &Repo<'_>, here: bool, terms: Option<(&str, &str)>) -> String {
    let cancel = CancelToken::new();
    let common = repo.path().join(".git");
    let bisects = Bisects {
        runner: sandbox.runner(),
        cwd: repo.path(),
        common_dir: &common,
        cancel: &cancel,
    };
    let good = repo
        .git(&["rev-list", "--max-parents=0", "HEAD"])
        .trim()
        .to_owned();
    bisects
        .start(&Start {
            bad: "HEAD".to_owned(),
            good,
            terms: terms.map(|(o, n)| (o.to_owned(), n.to_owned())),
            first_parent: false,
            here,
        })
        .unwrap();
    assert!(matches!(
        bisects.start(&Start::default()),
        Err(BisectError::Running)
    ));
    for _ in 0..10 {
        let state = bisects.state().unwrap().unwrap();
        if let Some(found) = state.found {
            assert!(!state.log.is_empty());
            bisects.reset().unwrap();
            assert!(bisects.state().unwrap().is_none());
            return found.subject;
        }
        assert!(
            state.range.len() > 1 && state.current.is_some(),
            "{state:?}"
        );
        let at = std::fs::read_to_string(state.folder.join("state.txt")).unwrap();
        let mark = if at == "ok\n" { Mark::Good } else { Mark::Bad };
        bisects.mark(mark, None).unwrap();
    }
    panic!("not found");
}

#[test]
fn a_planted_commit_is_found_in_a_tree_of_its_own_without_touching_the_users() {
    let sandbox = Sandbox::new();
    let repo = planted(&sandbox);
    let head = repo.git(&["rev-parse", "HEAD"]);
    assert_eq!(run(&sandbox, &repo, false, None), "change 7");
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(
        repo.git(&["symbolic-ref", "--short", "HEAD"]).trim(),
        "main"
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("f1.txt")).unwrap(),
        "my edit\n"
    );
    assert_eq!(repo.git(&["worktree", "list"]).lines().count(), 1);
}

#[test]
fn it_runs_in_place_with_its_own_words_and_a_saved_log_replays() {
    let sandbox = Sandbox::new();
    let repo = planted(&sandbox);
    repo.git(&["checkout", "--quiet", "f1.txt"]);
    assert_eq!(
        run(&sandbox, &repo, true, Some(("fine", "slow"))),
        "change 7"
    );
    assert_eq!(
        repo.git(&["symbolic-ref", "--short", "HEAD"]).trim(),
        "main"
    );

    let cancel = CancelToken::new();
    let common = repo.path().join(".git");
    let bisects = Bisects {
        runner: sandbox.runner(),
        cwd: repo.path(),
        common_dir: &common,
        cancel: &cancel,
    };
    let log = format!(
        "git bisect start '{}' '{}'",
        repo.git(&["rev-parse", "HEAD"]).trim(),
        repo.git(&["rev-parse", "HEAD~12"]).trim()
    );
    bisects.replay(&log, false).unwrap();
    assert_eq!(bisects.state().unwrap().unwrap().range.len(), 12);
    bisects.reset().unwrap();
    assert!(matches!(
        bisects.replay("rm -rf .", false),
        Err(BisectError::Invalid(_))
    ));
    assert!(matches!(
        bisects.mark(Mark::Good, None),
        Err(BisectError::Idle)
    ));
}
