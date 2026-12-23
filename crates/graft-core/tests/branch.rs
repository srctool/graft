// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The branch list (ahead/behind checked against `git rev-list --left-right --count`), recent branches,
//! creating and checking out branches, against real git in a sandbox with a local bare remote.

use std::path::{Path, PathBuf};

use graft_core::branch::{
    checkout, checkout_command, create_branch, create_command, list_branches, parse_track,
    recent_branches, Branch, BranchError, BranchKind, CheckoutTarget, CreateBranch, Tracking,
};
use graft_core::git::CancelToken;
use graft_core::testing::Sandbox;

struct World<'a> {
    sandbox: &'a Sandbox,
    #[allow(dead_code)]
    origin: PathBuf,
    a: PathBuf,
    b: PathBuf,
}

impl<'a> World<'a> {
    /// A bare `origin` and two clones; `a` has pushed `main`.
    fn new(sandbox: &'a Sandbox) -> Self {
        let work = sandbox.work_dir();
        sandbox.git(
            &work,
            &[
                "init",
                "--bare",
                "--quiet",
                "--initial-branch=main",
                "origin.git",
            ],
        );
        let origin = work.join("origin.git");
        sandbox.git(&work, &["clone", "--quiet", origin.to_str().unwrap(), "a"]);
        let w = Self {
            sandbox,
            origin: origin.clone(),
            a: work.join("a"),
            b: work.join("b"),
        };
        w.commit(&w.a, "one.txt", "one\n", "first");
        w.git(&w.a, &["push", "--quiet", "-u", "origin", "main"]);
        w.git(&work, &["clone", "--quiet", origin.to_str().unwrap(), "b"]);
        w
    }

    fn git(&self, cwd: &Path, args: &[&str]) -> String {
        self.sandbox.git(cwd, args)
    }

    fn commit(&self, repo: &Path, file: &str, content: &str, message: &str) {
        std::fs::write(repo.join(file), content).unwrap();
        self.git(repo, &["add", "--", file]);
        self.git(repo, &["commit", "--quiet", "-m", message]);
    }

    fn list(&self, repo: &Path) -> Vec<Branch> {
        list_branches(self.sandbox.runner(), repo, &CancelToken::new()).unwrap()
    }

    fn branch(&self, repo: &Path, name: &str) -> Branch {
        let all = self.list(repo);
        all.into_iter()
            .find(|b| b.name == name)
            .unwrap_or_else(|| panic!("no branch {name}"))
    }
}

fn cancel() -> CancelToken {
    CancelToken::new()
}

fn rev_list_counts(w: &World, repo: &Path, branch: &str, upstream: &str) -> (u32, u32) {
    let out = w.git(
        repo,
        &[
            "rev-list",
            "--left-right",
            "--count",
            &format!("{branch}...{upstream}"),
        ],
    );
    let mut parts = out.split_whitespace().map(|n| n.parse::<u32>().unwrap());
    (parts.next().unwrap(), parts.next().unwrap())
}

#[test]
fn track_strings_are_read() {
    assert_eq!(parse_track(""), (0, 0, false));
    assert_eq!(parse_track("[ahead 2]"), (2, 0, false));
    assert_eq!(parse_track("[behind 3]"), (0, 3, false));
    assert_eq!(parse_track("[ahead 12, behind 34]"), (12, 34, false));
    assert_eq!(parse_track("[gone]"), (0, 0, true));
}

#[test]
fn ahead_and_behind_match_rev_list_for_every_case() {
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    let work = &w.a;

    // in-sync `main`; `ahead` is 2 ahead; `behind` is 3 behind; `both` is 1 ahead and 2 behind.
    for name in ["ahead", "behind", "both"] {
        w.git(work, &["checkout", "--quiet", "-b", name, "main"]);
        w.git(work, &["push", "--quiet", "-u", "origin", name]);
    }
    w.git(work, &["checkout", "--quiet", "ahead"]);
    w.commit(work, "a1.txt", "1\n", "ahead 1");
    w.commit(work, "a2.txt", "2\n", "ahead 2");

    // b pushes to `behind` and `both`, a fetches.
    for name in ["behind", "both"] {
        w.git(&w.b, &["fetch", "--quiet", "origin"]);
        w.git(
            &w.b,
            &["checkout", "--quiet", "-B", name, &format!("origin/{name}")],
        );
    }
    w.git(&w.b, &["checkout", "--quiet", "behind"]);
    for i in 0..3 {
        w.commit(&w.b, &format!("b{i}.txt"), "b\n", &format!("behind {i}"));
        w.git(&w.b, &["push", "--quiet", "origin", "HEAD:behind"]);
    }
    w.git(&w.b, &["checkout", "--quiet", "both"]);
    for i in 0..2 {
        w.commit(
            &w.b,
            &format!("c{i}.txt"),
            "c\n",
            &format!("both remote {i}"),
        );
        w.git(&w.b, &["push", "--quiet", "origin", "HEAD:both"]);
    }
    w.git(work, &["checkout", "--quiet", "both"]);
    w.commit(work, "own.txt", "own\n", "both local");
    w.git(work, &["fetch", "--quiet", "origin"]);

    for (name, expected) in [
        ("main", (0, 0)),
        ("ahead", (2, 0)),
        ("behind", (0, 3)),
        ("both", (1, 2)),
    ] {
        let branch = w.branch(work, name);
        assert_eq!((branch.ahead, branch.behind), expected, "{name}");
        assert_eq!(
            (branch.ahead, branch.behind),
            rev_list_counts(&w, work, name, &format!("origin/{name}")),
            "{name} against rev-list"
        );
        assert_eq!(
            branch.upstream.as_deref(),
            Some(format!("origin/{name}").as_str())
        );
        assert!(!branch.upstream_gone);
    }
}

#[test]
fn the_list_has_local_and_remote_branches_the_current_one_and_no_origin_head() {
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    w.git(&w.a, &["branch", "--no-track", "loose"]);
    w.git(&w.a, &["checkout", "--quiet", "-b", "other"]);
    let all = w.list(&w.a);
    let names: Vec<_> = all.iter().map(|b| (b.name.as_str(), b.kind)).collect();
    assert_eq!(
        names,
        [
            ("loose", BranchKind::Local),
            ("main", BranchKind::Local),
            ("other", BranchKind::Local),
            ("origin/main", BranchKind::Remote),
        ]
    );
    let current: Vec<_> = all
        .iter()
        .filter(|b| b.current)
        .map(|b| b.name.as_str())
        .collect();
    assert_eq!(current, ["other"]);
    let loose = &all[0];
    assert_eq!(
        (loose.upstream.as_deref(), loose.ahead, loose.behind),
        (None, 0, 0)
    );
    assert_eq!(loose.id, w.git(&w.a, &["rev-parse", "loose"]).trim());
    assert!(loose.tip_time > 0);
    assert_eq!(all[3].full_ref, "refs/remotes/origin/main");
    assert_eq!(all[3].upstream, None);
}

#[test]
fn a_branch_whose_upstream_was_deleted_is_gone() {
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    w.git(&w.a, &["checkout", "--quiet", "-b", "topic"]);
    w.git(&w.a, &["push", "--quiet", "-u", "origin", "topic"]);
    w.git(&w.a, &["checkout", "--quiet", "main"]);
    w.git(&w.b, &["push", "--quiet", "origin", "--delete", "topic"]);
    w.git(&w.a, &["fetch", "--quiet", "--prune", "origin"]);
    let topic = w.branch(&w.a, "topic");
    assert!(topic.upstream_gone);
    assert_eq!((topic.ahead, topic.behind), (0, 0));
}

#[test]
fn an_empty_repository_lists_nothing() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("empty");
    assert!(list_branches(sandbox.runner(), repo.path(), &cancel())
        .unwrap()
        .is_empty());
    assert!(recent_branches(sandbox.runner(), repo.path(), 5, &cancel())
        .unwrap()
        .is_empty());
}

#[test]
fn recent_branches_are_the_last_checked_out_newest_first_without_the_current_one() {
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    for name in ["one", "two", "three", "gone-soon"] {
        w.git(&w.a, &["branch", name]);
    }
    for name in ["one", "two", "gone-soon", "one", "three", "main", "two"] {
        w.git(&w.a, &["switch", "--quiet", name]);
    }
    w.git(&w.a, &["branch", "-D", "gone-soon"]);
    let recent = recent_branches(sandbox.runner(), &w.a, 10, &cancel()).unwrap();
    // Newest first, each once; `two` is current; the deleted branch is not offered.
    assert_eq!(recent, ["main", "three", "one"]);
    let two = recent_branches(sandbox.runner(), &w.a, 2, &cancel()).unwrap();
    assert_eq!(two, ["main", "three"]);
}

#[test]
fn creating_a_branch_from_head_a_start_point_and_with_checkout() {
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    let runner = sandbox.runner();
    let first = w.git(&w.a, &["rev-parse", "HEAD"]).trim().to_owned();
    w.commit(&w.a, "two.txt", "two\n", "second");

    create_branch(runner, &w.a, &CreateBranch::new("plain"), &cancel()).unwrap();
    assert_eq!(
        w.branch(&w.a, "plain").id,
        w.git(&w.a, &["rev-parse", "HEAD"]).trim()
    );
    assert!(w.branch(&w.a, "main").current);

    let mut from = CreateBranch::new("older");
    from.start = Some(first.clone());
    create_branch(runner, &w.a, &from, &cancel()).unwrap();
    assert_eq!(w.branch(&w.a, "older").id, first);

    let mut tracked = CreateBranch::new("feature/x");
    tracked.start = Some("origin/main".to_owned());
    tracked.checkout = true;
    create_branch(runner, &w.a, &tracked, &cancel()).unwrap();
    let x = w.branch(&w.a, "feature/x");
    assert!(x.current);
    assert_eq!(
        x.upstream.as_deref(),
        Some("origin/main"),
        "a remote start point is tracked"
    );
    assert_eq!(x.id, first);

    let mut loose = CreateBranch::new("loose");
    loose.start = Some("origin/main".to_owned());
    loose.tracking = Tracking::NoTrack;
    create_branch(runner, &w.a, &loose, &cancel()).unwrap();
    assert_eq!(w.branch(&w.a, "loose").upstream, None);
}

#[test]
fn bad_names_and_existing_names_are_refused_before_anything_changes() {
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    let runner = sandbox.runner();
    for bad in [
        "",
        "has space",
        "a..b",
        "-x",
        "--force",
        "@{-1}",
        "end.lock",
        "trail/",
        "q?",
        "a~b",
        "@",
        "x\ny",
    ] {
        let result = create_branch(runner, &w.a, &CreateBranch::new(bad), &cancel());
        assert!(
            matches!(result, Err(BranchError::InvalidName(_))),
            "{bad:?}: {result:?}"
        );
    }
    let mut bad_start = CreateBranch::new("fine");
    bad_start.start = Some("--detach".to_owned());
    assert!(matches!(
        create_branch(runner, &w.a, &bad_start, &cancel()),
        Err(BranchError::InvalidName(_))
    ));
    let result = create_branch(runner, &w.a, &CreateBranch::new("main"), &cancel());
    assert!(
        matches!(result, Err(BranchError::AlreadyExists(ref n)) if n == "main"),
        "{result:?}"
    );
    assert_eq!(
        w.list(&w.a)
            .iter()
            .filter(|b| b.kind == BranchKind::Local)
            .count(),
        1
    );
}

#[test]
fn the_commands_are_the_ones_of_the_note() {
    let args = |c: graft_core::git::GitCommand| -> Vec<String> {
        c.args()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    };
    let mut r = CreateBranch::new("n");
    assert_eq!(args(create_command(&r)), ["branch", "n"]);
    r.checkout = true;
    r.start = Some("origin/x".into());
    r.tracking = Tracking::Track;
    assert_eq!(
        args(create_command(&r)),
        ["switch", "--track", "-c", "n", "origin/x"]
    );
    assert_eq!(
        args(checkout_command(&CheckoutTarget::Local("m".into())).unwrap()),
        ["switch", "m"]
    );
    assert_eq!(
        args(checkout_command(&CheckoutTarget::Remote("origin/x".into())).unwrap()),
        ["switch", "--track", "origin/x"]
    );
    assert!(checkout_command(&CheckoutTarget::Local("--detach".into())).is_err());
}

#[test]
fn checking_out_a_local_branch_and_a_remote_one() {
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    let runner = sandbox.runner();
    w.git(&w.b, &["checkout", "--quiet", "-b", "remote-only"]);
    w.commit(&w.b, "r.txt", "r\n", "on remote-only");
    w.git(&w.b, &["push", "--quiet", "origin", "remote-only"]);
    w.git(&w.a, &["fetch", "--quiet", "origin"]);
    w.git(&w.a, &["branch", "local"]);

    checkout(
        runner,
        &w.a,
        &CheckoutTarget::Local("local".into()),
        &cancel(),
    )
    .unwrap();
    assert!(w.branch(&w.a, "local").current);

    checkout(
        runner,
        &w.a,
        &CheckoutTarget::Remote("origin/remote-only".into()),
        &cancel(),
    )
    .unwrap();
    let created = w.branch(&w.a, "remote-only");
    assert!(created.current);
    assert_eq!(created.upstream.as_deref(), Some("origin/remote-only"));
    assert!(w.a.join("r.txt").exists());

    // The local branch now exists, so asking again is a clash, not a silent switch.
    let result = checkout(
        runner,
        &w.a,
        &CheckoutTarget::Remote("origin/remote-only".into()),
        &cancel(),
    );
    assert!(
        matches!(result, Err(BranchError::AlreadyExists(_))),
        "{result:?}"
    );
}

#[test]
fn changes_that_do_not_conflict_come_along_and_conflicting_ones_stop_the_switch() {
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    let runner = sandbox.runner();
    w.git(&w.a, &["checkout", "--quiet", "-b", "other"]);
    w.commit(&w.a, "one.txt", "other version\n", "other changes one.txt");
    w.git(&w.a, &["checkout", "--quiet", "main"]);

    // An untouched file's edit is carried over.
    std::fs::write(w.a.join("new.txt"), "carried\n").unwrap();
    checkout(
        runner,
        &w.a,
        &CheckoutTarget::Local("other".into()),
        &cancel(),
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(w.a.join("new.txt")).unwrap(),
        "carried\n"
    );
    std::fs::remove_file(w.a.join("new.txt")).unwrap();
    w.git(&w.a, &["checkout", "--quiet", "main"]);

    // An edit to a file the other branch changes is in the way.
    std::fs::write(w.a.join("one.txt"), "my edit\n").unwrap();
    let result = checkout(
        runner,
        &w.a,
        &CheckoutTarget::Local("other".into()),
        &cancel(),
    );
    assert!(
        matches!(result, Err(BranchError::DirtyWorktree)),
        "{result:?}"
    );
    assert!(w.branch(&w.a, "main").current);
    assert_eq!(
        std::fs::read_to_string(w.a.join("one.txt")).unwrap(),
        "my edit\n"
    );
}

#[test]
fn a_branch_held_by_another_worktree_names_it() {
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    let runner = sandbox.runner();
    let linked = sandbox.work_dir().join("linked");
    w.git(
        &w.a,
        &[
            "worktree",
            "add",
            "--quiet",
            "-b",
            "held",
            linked.to_str().unwrap(),
        ],
    );
    let held = w.branch(&w.a, "held");
    assert!(
        held.worktree.is_some(),
        "the list says where it is checked out"
    );
    let result = checkout(
        runner,
        &w.a,
        &CheckoutTarget::Local("held".into()),
        &cancel(),
    );
    match result {
        Err(BranchError::InOtherWorktree { path }) => {
            let path = path.expect("git names the worktree");
            assert!(path.ends_with("linked"), "{path}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn tags_name_the_commit_whether_lightweight_or_annotated() {
    use graft_core::branch::{list_tags, parse_tags, Tag};
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("tags");
    repo.commit("one", |t| t.file("a.txt", "a\n"));
    let first = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
    repo.git(&["tag", "light"]);
    repo.commit("two", |t| t.file("a.txt", "b\n"));
    let second = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
    repo.git(&["tag", "-a", "-m", "release", "v1"]);
    let tags = list_tags(sandbox.runner(), repo.path(), &CancelToken::new()).unwrap();
    assert_eq!(
        tags,
        vec![
            Tag {
                name: "light".into(),
                commit: first
            },
            Tag {
                name: "v1".into(),
                commit: second
            },
        ]
    );
    assert!(parse_tags(b"only-two\0fields\n").is_err());
    assert!(parse_tags(b"").unwrap().is_empty());
}
