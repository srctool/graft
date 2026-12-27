// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Merge, rebase, cherry-pick, revert, reset and resuming, against real git in a sandbox.

use std::path::{Path, PathBuf};

use graft_core::git::CancelToken;
use graft_core::integrate::{Action, Step};
use graft_core::integrate::{Integrate, IntegrateError, MergeOptions, Outcome, ResetMode, Resume};
use graft_core::session::Operation;
use graft_core::testing::Sandbox;

struct Repo<'a> {
    sandbox: &'a Sandbox,
    dir: PathBuf,
    git_dir: PathBuf,
    cancel: CancelToken,
}

impl<'a> Repo<'a> {
    /// `main` with one commit, and `topic` with one more.
    fn new(sandbox: &'a Sandbox) -> Self {
        let work = sandbox.work_dir();
        sandbox.git(&work, &["init", "--quiet", "--initial-branch=main", "r"]);
        let dir = work.join("r");
        let repo = Self {
            sandbox,
            git_dir: dir.join(".git"),
            dir,
            cancel: CancelToken::new(),
        };
        repo.commit("a.txt", "a\n", "first");
        repo.git(&["switch", "--quiet", "-c", "topic"]);
        repo.commit("b.txt", "b\n", "on topic");
        repo.git(&["switch", "--quiet", "main"]);
        repo
    }

    fn git(&self, args: &[&str]) -> String {
        self.sandbox.git(&self.dir, args)
    }

    fn commit(&self, file: &str, content: &str, message: &str) {
        std::fs::write(self.dir.join(file), content).unwrap();
        self.git(&["add", "--", file]);
        self.git(&["commit", "--quiet", "-m", message]);
    }

    fn read(&self, file: &str) -> Option<String> {
        std::fs::read_to_string(Path::new(&self.dir).join(file)).ok()
    }

    fn act(&self) -> Integrate<'_> {
        Integrate {
            runner: self.sandbox.runner(),
            cwd: &self.dir,
            git_dir: &self.git_dir,
            cancel: &self.cancel,
        }
    }
}

#[test]
fn a_merge_fast_forwards_commits_or_squashes() {
    let sandbox = Sandbox::new();
    let repo = Repo::new(&sandbox);
    let start = repo.git(&["rev-parse", "main"]);
    let squash = MergeOptions {
        squash: true,
        ..MergeOptions::default()
    };
    assert_eq!(repo.act().merge("topic", squash).unwrap(), Outcome::Staged);
    assert_eq!(repo.git(&["rev-parse", "main"]), start);
    repo.git(&["reset", "--quiet", "--hard"]);

    let no_ff = MergeOptions {
        no_ff: true,
        ..MergeOptions::default()
    };
    assert_eq!(repo.act().merge("topic", no_ff).unwrap(), Outcome::Done);
    assert_eq!(repo.git(&["rev-list", "--count", "HEAD"]).trim(), "3");
    assert_eq!(
        repo.act().merge("topic", MergeOptions::default()).unwrap(),
        Outcome::UpToDate
    );
    assert!(matches!(
        repo.act().merge("--abort", MergeOptions::default()),
        Err(IntegrateError::Name(_))
    ));
}

#[test]
fn a_conflict_stops_and_is_continued_or_aborted() {
    let sandbox = Sandbox::new();
    let repo = Repo::new(&sandbox);
    repo.commit("b.txt", "main's b\n", "b on main");
    let start = repo.git(&["rev-parse", "HEAD"]);

    let merge = repo.act().merge("topic", MergeOptions::default());
    assert_eq!(merge.unwrap(), Outcome::Conflicts);
    let progress = repo.act().progress().unwrap().unwrap();
    assert_eq!(
        (progress.operation, progress.conflicts),
        (Operation::Merge, 1)
    );
    assert!(matches!(
        repo.act().rebase("topic"),
        Err(IntegrateError::Busy)
    ));
    assert_eq!(
        repo.act().resume(Resume::Continue).unwrap(),
        Outcome::Conflicts
    );
    assert_eq!(repo.act().resume(Resume::Abort).unwrap(), Outcome::Done);
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), start);

    assert_eq!(repo.act().rebase("topic").unwrap(), Outcome::Conflicts);
    let progress = repo.act().progress().unwrap().unwrap();
    assert_eq!(progress.step, Some((1, 1)));
    std::fs::write(repo.dir.join("b.txt"), "both\n").unwrap();
    repo.git(&["add", "b.txt"]);
    assert_eq!(repo.act().resume(Resume::Continue).unwrap(), Outcome::Done);
    assert!(repo.act().progress().unwrap().is_none());
    assert_eq!(repo.git(&["log", "-1", "--format=%s"]).trim(), "b on main");
}

#[test]
fn commits_are_picked_and_reverted_and_changes_in_the_way_stop_it() {
    let sandbox = Sandbox::new();
    let repo = Repo::new(&sandbox);
    repo.commit("m.txt", "m\n", "on main");
    let pick = vec![repo.git(&["rev-parse", "topic"]).trim().to_owned()];
    assert_eq!(repo.act().cherry_pick(&pick).unwrap(), Outcome::Done);
    assert_eq!(repo.read("b.txt").as_deref(), Some("b\n"));
    let head = vec![repo.git(&["rev-parse", "HEAD"]).trim().to_owned()];
    assert_eq!(repo.act().revert(&head).unwrap(), Outcome::Done);
    assert_eq!(repo.read("b.txt"), None);

    std::fs::write(repo.dir.join("b.txt"), "mine\n").unwrap();
    assert!(matches!(
        repo.act().merge("topic", MergeOptions::default()),
        Err(IntegrateError::DirtyWorktree)
    ));
    assert_eq!(repo.read("b.txt").as_deref(), Some("mine\n"));
}

#[test]
fn a_reset_says_what_leaves_and_each_mode_keeps_what_it_should() {
    let sandbox = Sandbox::new();
    let repo = Repo::new(&sandbox);
    repo.commit("c.txt", "c\n", "second");
    std::fs::write(repo.dir.join("a.txt"), "changed\n").unwrap();
    let leaving = repo.act().leaving("HEAD~1").unwrap();
    assert_eq!(
        (leaving.total, leaving.changed, leaving.pushed),
        (1, 1, false)
    );
    assert_eq!(leaving.commits[0].subject, "second");

    repo.act().reset("HEAD~1", ResetMode::Soft).unwrap();
    assert_eq!(
        repo.git(&["diff", "--cached", "--name-only"]).trim(),
        "c.txt"
    );
    repo.act().reset("HEAD", ResetMode::Mixed).unwrap();
    assert_eq!(repo.git(&["diff", "--cached", "--name-only"]), "");
    repo.act().reset("HEAD", ResetMode::Hard).unwrap();
    assert_eq!(repo.read("a.txt").as_deref(), Some("a\n"));
}

#[test]
fn a_list_rewords_squashes_reorders_and_drops() {
    let sandbox = Sandbox::new();
    let repo = Repo::new(&sandbox);
    for name in ["one", "two", "three", "four"] {
        repo.commit(&format!("{name}.txt"), name, name);
    }
    let plan = repo.act().plan("HEAD~3").unwrap();
    let ids: Vec<_> = plan.commits.iter().map(|c| c.id.clone()).collect();
    assert_eq!(plan.commits[0].subject, "one");
    let step = |at: usize, action, message: Option<&str>| Step {
        id: ids[at].clone(),
        action,
        message: message.map(str::to_owned),
    };
    let steps = [
        step(1, Action::Reword, Some("second, first")),
        step(0, Action::Squash, Some("both\n\nwith a body")),
        step(3, Action::Pick, None),
        step(2, Action::Drop, None),
    ];
    let first_is_squash = [
        step(0, Action::Fixup, None),
        step(1, Action::Pick, None),
        step(2, Action::Pick, None),
        step(3, Action::Pick, None),
    ];
    assert!(matches!(
        repo.act()
            .interactive("HEAD~3", &plan.head, &first_is_squash),
        Err(IntegrateError::Plan(_))
    ));
    assert!(matches!(
        repo.act().interactive("HEAD~3", &ids[0], &steps),
        Err(IntegrateError::Moved)
    ));
    assert_eq!(
        repo.act().interactive(&ids[0], &plan.head, &steps).unwrap(),
        Outcome::Done
    );
    assert_eq!(repo.git(&["log", "--format=%s"]), "four\nboth\nfirst\n");
    assert_eq!(repo.read("one.txt").as_deref(), Some("one"));
    assert_eq!(repo.read("three.txt"), None);
}

#[test]
fn an_edit_stops_and_goes_on_and_a_merge_in_the_range_is_refused() {
    let sandbox = Sandbox::new();
    let repo = Repo::new(&sandbox);
    repo.commit("one.txt", "1", "one");
    let plan = repo.act().plan("HEAD").unwrap();
    let steps = [Step {
        id: plan.commits[0].id.clone(),
        action: Action::Edit,
        message: None,
    }];
    assert_eq!(
        repo.act().interactive("HEAD", &plan.head, &steps).unwrap(),
        Outcome::Stopped
    );
    assert_eq!(repo.act().resume(Resume::Continue).unwrap(), Outcome::Done);

    repo.git(&["merge", "--quiet", "--no-edit", "topic"]);
    assert!(matches!(
        repo.act().plan("HEAD~1"),
        Err(IntegrateError::Plan(_))
    ));
}
