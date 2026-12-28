// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Stacked branches against real git.

use graft_core::git::CancelToken;
use graft_core::stack::{Restacked, StackError, Stacks, Upstream};
use graft_core::testing::{Repo, Sandbox};

macro_rules! stacks {
    ($sandbox:expr, $repo:expr, $cancel:ident, $git_dir:ident) => {{
        Stacks {
            runner: $sandbox.runner(),
            cwd: $repo.path(),
            git_dir: &$git_dir,
            cancel: &$cancel,
        }
    }};
}

fn commit(repo: &Repo<'_>, file: &str, text: &str) {
    repo.commit(file, |t| {
        t.file(file, text);
    });
}

/// `main ← api ← ui ← tests`, one commit each.
fn three(sandbox: &Sandbox, repo: &Repo<'_>) {
    commit(repo, "base.txt", "base\n");
    let cancel = CancelToken::new();
    let git_dir = repo.path().join(".git");
    let stacks = stacks!(sandbox, repo, cancel, git_dir);
    for name in ["api", "ui", "tests"] {
        stacks.create(name).unwrap();
        commit(repo, &format!("{name}.txt"), name);
    }
}

fn log(repo: &Repo<'_>, range: &str) -> Vec<String> {
    repo.git(&["log", "--format=%s", "--reverse", range])
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn a_stack_is_listed_in_order_and_restacked_when_a_parent_moves() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("main");
    three(&sandbox, &repo);
    let cancel = CancelToken::new();
    let git_dir = repo.path().join(".git");
    let stacks = stacks!(sandbox, repo, cancel, git_dir);

    let list = stacks.list().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].trunk, "main");
    let names: Vec<_> = list[0].branches.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["api", "ui", "tests"]);
    assert!(list[0]
        .branches
        .iter()
        .all(|b| !b.needs_restack && b.commits == 1));

    repo.git(&["switch", "-q", "api"]);
    commit(&repo, "more.txt", "more");
    assert!(stacks.stack_of("ui").unwrap().branches[1].needs_restack);

    let done = stacks.restack("tests").unwrap();
    assert_eq!(
        done,
        Restacked::Done {
            moved: vec!["ui".to_owned(), "tests".to_owned()],
            skipped: vec![]
        }
    );
    assert_eq!(stacks.current().as_deref(), Some("api"));
    assert_eq!(
        log(&repo, "main..tests"),
        ["api.txt", "more.txt", "ui.txt", "tests.txt"]
    );
}

#[test]
fn a_squash_merged_bottom_leaves_none_of_its_commits_in_the_rest() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("main");
    three(&sandbox, &repo);
    let cancel = CancelToken::new();
    let git_dir = repo.path().join(".git");
    let stacks = stacks!(sandbox, repo, cancel, git_dir);

    repo.git(&["switch", "-q", "main"]);
    repo.git(&["merge", "--squash", "-q", "api"]);
    repo.git(&["commit", "-qm", "api (#1)"]);

    stacks.remove_merged("api").unwrap();
    stacks.restack("ui").unwrap();

    assert_eq!(log(&repo, "main..tests"), ["ui.txt", "tests.txt"]);
    let stack = stacks.stack_of("ui").unwrap();
    assert_eq!(stack.branches[0].parent, "main");
    assert!(repo.git(&["branch", "--list", "api"]).is_empty());
}

#[test]
fn a_conflict_stops_the_restack_and_the_next_one_finishes_it() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("main");
    three(&sandbox, &repo);
    let cancel = CancelToken::new();
    let git_dir = repo.path().join(".git");
    let stacks = stacks!(sandbox, repo, cancel, git_dir);

    repo.git(&["switch", "-q", "api"]);
    commit(&repo, "ui.txt", "theirs\n");
    assert_eq!(
        stacks.restack("api").unwrap(),
        Restacked::Conflicts {
            branch: "ui".to_owned()
        }
    );
    std::fs::write(repo.path().join("ui.txt"), "both\n").unwrap();
    repo.git(&["add", "ui.txt"]);
    sandbox.git(
        repo.path(),
        &["-c", "core.editor=true", "rebase", "--continue"],
    );

    let done = stacks.restack("api").unwrap();
    assert_eq!(
        done,
        Restacked::Done {
            moved: vec!["tests".to_owned()],
            skipped: vec![]
        }
    );
    assert_eq!(log(&repo, "main..tests").len(), 4);
}

#[test]
fn push_leases_rewritten_branches_and_sync_stops_at_someone_elses_commits() {
    let sandbox = Sandbox::new();
    let origin = sandbox.repo("origin");
    origin.git(&["config", "core.bare", "true"]);
    let repo = sandbox.repo("main");
    repo.git(&["remote", "add", "origin", &origin.path().to_string_lossy()]);
    three(&sandbox, &repo);
    repo.git(&["push", "-q", "-u", "origin", "main"]);
    let cancel = CancelToken::new();
    let git_dir = repo.path().join(".git");
    let stacks = stacks!(sandbox, repo, cancel, git_dir);

    assert_eq!(stacks.push("ui").unwrap(), ["api", "ui", "tests"]);
    repo.git(&["switch", "-q", "api"]);
    repo.git(&["commit", "-q", "--amend", "-m", "api again"]);
    stacks.restack("api").unwrap();
    assert_eq!(
        stacks.stack_of("ui").unwrap().branches[1].upstream,
        Upstream::Diverged
    );
    // Its own old commits upstream are not someone else's.
    assert!(matches!(
        stacks.sync("api").unwrap(),
        Restacked::Done { .. }
    ));
    assert_eq!(stacks.push("api").unwrap().len(), 3);

    // Someone else pushes to `ui`, and our `ui` moves too.
    let other = sandbox.repo("other");
    other.git(&["remote", "add", "origin", &origin.path().to_string_lossy()]);
    other.git(&["fetch", "-q", "origin"]);
    other.git(&["switch", "-q", "-c", "ui", "origin/ui"]);
    commit(&other, "theirs.txt", "x");
    other.git(&["push", "-q", "origin", "ui"]);
    repo.git(&["switch", "-q", "ui"]);
    commit(&repo, "ours.txt", "y");
    assert_eq!(
        stacks.sync("ui").unwrap(),
        Restacked::Diverged {
            branches: vec!["ui".to_owned()]
        }
    );
}

#[test]
fn a_parent_cannot_be_the_branch_or_one_built_on_it() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("main");
    three(&sandbox, &repo);
    let cancel = CancelToken::new();
    let git_dir = repo.path().join(".git");
    let stacks = stacks!(sandbox, repo, cancel, git_dir);

    assert!(matches!(
        stacks.set_parent("api", Some("tests")),
        Err(StackError::Cycle(..))
    ));
    stacks.set_parent("tests", None).unwrap();
    assert_eq!(stacks.stack_of("ui").unwrap().branches.len(), 2);
    stacks.set_parent("tests", Some("api")).unwrap();
    let stack = stacks.stack_of("tests").unwrap();
    assert_eq!(stack.branches.len(), 3);
    assert!(stack
        .branches
        .iter()
        .all(|b| b.name != "tests" || b.parent == "api"));
}
