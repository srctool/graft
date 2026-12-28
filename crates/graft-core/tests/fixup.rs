// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Fixup and absorb against real git.

use graft_core::fixup::{FixupError, Fixups};
use graft_core::git::CancelToken;
use graft_core::integrate::Outcome;
use graft_core::testing::{Repo, Sandbox};

macro_rules! fixups {
    ($sandbox:expr, $repo:expr, $cancel:ident, $git_dir:ident) => {
        Fixups {
            runner: $sandbox.runner(),
            cwd: $repo.path(),
            git_dir: &$git_dir,
            cancel: &$cancel,
        }
    };
}

const BASE: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";

fn write(repo: &Repo<'_>, file: &str, text: &str) {
    std::fs::write(repo.path().join(file), text).unwrap();
}

/// `main` has `a.txt`; `work` changes line 2 in one commit and line 8 in the next.
fn branch(repo: &Repo<'_>) {
    repo.commit("base", |t| {
        t.file("a.txt", BASE);
    });
    repo.git(&["switch", "-q", "-c", "work"]);
    repo.commit("two", |t| {
        t.file("a.txt", "1\ntwo\n3\n4\n5\n6\n7\n8\n9\n");
    });
    repo.commit("eight", |t| {
        t.file("a.txt", "1\ntwo\n3\n4\n5\n6\n7\neight\n9\n");
    });
}

fn show(repo: &Repo<'_>, spec: &str) -> String {
    repo.git(&["show", spec])
}

#[test]
fn absorb_sends_each_hunk_to_its_commit_and_leaves_the_rest_staged() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("main");
    branch(&repo);
    // Line 2, a line added after 8, line 5 (only the base touched it), and a new file.
    write(&repo, "a.txt", "1\nTWO\n3\n4\nfive\n6\n7\neight\nmore\n9\n");
    write(&repo, "new.txt", "n\n");
    repo.git(&["add", "-A"]);
    let cancel = CancelToken::new();
    let git_dir = repo.path().join(".git");
    let fixups = fixups!(sandbox, repo, cancel, git_dir);

    let plan = fixups.plan().unwrap();
    let subject = |id: &Option<String>| {
        id.as_ref().map(|id| {
            let c = plan.commits.iter().find(|c| c.id == *id).unwrap();
            c.subject.clone()
        })
    };
    let targets: Vec<_> = plan.hunks.iter().map(|h| subject(&h.target)).collect();
    assert_eq!(
        targets,
        [Some("two".into()), None, Some("eight".into()), None]
    );
    let chosen: Vec<_> = plan.hunks.iter().map(|h| h.target.clone()).collect();
    assert_eq!(fixups.absorb(&plan.token, &chosen).unwrap(), Outcome::Done);

    assert_eq!(
        repo.git(&["log", "--format=%s", "main..HEAD"]),
        "eight\ntwo\n"
    );
    assert_eq!(show(&repo, "HEAD~1:a.txt"), "1\nTWO\n3\n4\n5\n6\n7\n8\n9\n");
    assert_eq!(
        show(&repo, "HEAD:a.txt"),
        "1\nTWO\n3\n4\n5\n6\n7\neight\nmore\n9\n"
    );
    let staged = repo.git(&["diff", "--cached", "--name-only"]);
    assert_eq!(staged, "a.txt\nnew.txt\n");
    assert!(repo.git(&["diff", "--cached", "a.txt"]).contains("+five"));
    assert!(repo.git(&["diff"]).is_empty());
}

#[test]
fn fixup_reword_and_squash_keep_the_branch_in_order() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("main");
    branch(&repo);
    let cancel = CancelToken::new();
    let git_dir = repo.path().join(".git");
    let fixups = fixups!(sandbox, repo, cancel, git_dir);
    let commits = fixups.commits().unwrap();
    assert_eq!(commits.len(), 2);
    let two = commits[1].id.clone();

    assert!(matches!(fixups.fixup(&two), Err(FixupError::NothingStaged)));
    assert!(matches!(fixups.squash(), Err(FixupError::NothingToSquash)));
    write(&repo, "b.txt", "b\n");
    repo.git(&["add", "b.txt"]);
    fixups.fixup(&two).unwrap();
    fixups.reword(&two, "two, said better").unwrap();
    // An edit that is not staged stays out and survives.
    write(&repo, "b.txt", "b\nlater\n");
    assert_eq!(fixups.squash().unwrap(), Outcome::Done);

    assert_eq!(
        repo.git(&["log", "--format=%s", "main..HEAD"]),
        "eight\ntwo, said better\n"
    );
    assert_eq!(show(&repo, "HEAD~1:b.txt"), "b\n");
    assert_eq!(
        std::fs::read_to_string(repo.path().join("b.txt")).unwrap(),
        "b\nlater\n"
    );
}

#[test]
fn nothing_below_a_merge_or_the_base_is_offered() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("main");
    branch(&repo);
    repo.git(&["switch", "-q", "main"]);
    repo.commit("main moves", |t| {
        t.file("m.txt", "m\n");
    });
    repo.git(&["switch", "-q", "work"]);
    repo.git(&["merge", "-q", "--no-edit", "main"]);
    repo.commit("after", |t| {
        t.file("c.txt", "c\n");
    });
    let cancel = CancelToken::new();
    let git_dir = repo.path().join(".git");
    let commits = fixups!(sandbox, repo, cancel, git_dir).commits().unwrap();
    let subjects: Vec<_> = commits.iter().map(|c| c.subject.as_str()).collect();
    assert_eq!(subjects, ["after"]);
}

#[test]
fn a_hunk_over_two_commits_lines_has_no_target() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("main");
    branch(&repo);
    repo.commit("three", |t| {
        t.file("a.txt", "1\ntwo\nthree\n4\n5\n6\n7\neight\n9\n");
    });
    write(&repo, "a.txt", "1\nTWO\nTHREE\n4\n5\n6\n7\neight\n9\n");
    repo.git(&["add", "a.txt"]);
    let cancel = CancelToken::new();
    let git_dir = repo.path().join(".git");
    let plan = fixups!(sandbox, repo, cancel, git_dir).plan().unwrap();
    assert_eq!(plan.hunks.len(), 1);
    assert_eq!(plan.hunks[0].target, None);
}
