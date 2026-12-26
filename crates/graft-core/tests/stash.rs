// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Stashes against real git in a sandbox.

use std::path::PathBuf;

use graft_core::diff::{read_diff, DiffOptions, DiffTarget};
use graft_core::git::CancelToken;
use graft_core::stage::Selection;
use graft_core::stash::{Applied, PushOptions, StashError, Stashes};
use graft_core::testing::Sandbox;
use graft_core::text::GitPath;

struct Repo<'a> {
    sandbox: &'a Sandbox,
    dir: PathBuf,
    git_dir: PathBuf,
    cancel: CancelToken,
}

impl<'a> Repo<'a> {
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
        let lines: String = (1..=30).map(|n| format!("{n}\n")).collect();
        repo.write("a.txt", &lines);
        repo.write("b.txt", "b\n");
        repo.git(&["add", "-A"]);
        repo.git(&["commit", "--quiet", "-m", "base"]);
        repo
    }

    fn git(&self, args: &[&str]) -> String {
        self.sandbox.git(&self.dir, args)
    }

    fn write(&self, name: &str, content: &str) {
        std::fs::write(self.dir.join(name), content).unwrap();
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.join(name)).unwrap_or_default()
    }

    fn stashes(&self) -> Stashes<'_> {
        Stashes {
            runner: self.sandbox.runner(),
            cwd: &self.dir,
            git_dir: &self.git_dir,
            cancel: &self.cancel,
        }
    }
}

#[test]
fn a_stash_is_made_seen_renamed_dropped_and_restored() {
    let sandbox = Sandbox::new();
    let repo = Repo::new(&sandbox);
    let stashes = repo.stashes();
    assert!(matches!(
        stashes.push(&PushOptions::default()),
        Err(StashError::Nothing)
    ));
    repo.write("b.txt", "changed\n");
    repo.write("new.txt", "new\n");
    stashes
        .push(&PushOptions {
            message: Some("half a fix".into()),
            include_untracked: true,
            ..PushOptions::default()
        })
        .unwrap();
    assert_eq!(repo.read("b.txt"), "b\n");
    let made = stashes.list().unwrap().remove(0);
    assert_eq!(made.message, "On main: half a fix");
    assert_eq!(made.branch.as_deref(), Some("main"));
    let files: Vec<_> = stashes
        .files(&made.id)
        .unwrap()
        .into_iter()
        .map(|f| (f.status, f.path.to_os_string().into_string().unwrap()))
        .collect();
    assert_eq!(files, [('M', "b.txt".into()), ('?', "new.txt".into())]);

    stashes.rename(&made.id, "the fix").unwrap();
    assert_eq!(stashes.list().unwrap()[0].message, "On main: the fix");
    assert!(stashes.dropped().unwrap().is_empty());

    stashes.clear().unwrap();
    assert!(stashes.list().unwrap().is_empty());
    assert!(matches!(stashes.drop(&made.id), Err(StashError::Gone)));
    assert_eq!(stashes.dropped().unwrap()[0].id, made.id);
    stashes.restore(&made.id).unwrap();
    assert!(stashes.dropped().unwrap().is_empty());
    assert_eq!(stashes.apply(&made.id, true, false).unwrap(), Applied::Done);
    assert_eq!(repo.read("b.txt"), "changed\n");
    assert_eq!(repo.read("new.txt"), "new\n");
    assert!(stashes.list().unwrap().is_empty());
}

#[test]
fn a_conflicting_pop_keeps_the_stash_and_a_branch_takes_it() {
    let sandbox = Sandbox::new();
    let repo = Repo::new(&sandbox);
    let stashes = repo.stashes();
    repo.write("b.txt", "stashed\n");
    stashes.push(&PushOptions::default()).unwrap();
    let id = stashes.list().unwrap().remove(0).id;
    repo.write("b.txt", "committed\n");
    assert!(matches!(
        stashes.apply(&id, true, false),
        Err(StashError::DirtyWorktree)
    ));
    repo.git(&["commit", "--quiet", "-am", "other"]);
    assert_eq!(stashes.apply(&id, true, false).unwrap(), Applied::Conflicts);
    assert_eq!(stashes.list().unwrap().len(), 1);
    repo.git(&["reset", "--quiet", "--hard"]);
    assert!(matches!(
        stashes.branch(&id, "-x"),
        Err(StashError::Name(_))
    ));
    stashes.branch(&id, "from-stash").unwrap();
    assert_eq!(repo.git(&["branch", "--show-current"]), "from-stash\n");
    assert_eq!(repo.read("b.txt"), "stashed\n");
}

#[test]
fn one_hunk_is_stashed_and_the_rest_and_the_index_stay() {
    let sandbox = Sandbox::new();
    let repo = Repo::new(&sandbox);
    repo.write("b.txt", "staged\n");
    repo.git(&["add", "b.txt"]);
    let edited = repo
        .read("a.txt")
        .replace("2\n3", "two\n3")
        .replace("28\n", "x\n");
    repo.write("a.txt", &edited);
    let path = GitPath::from_bytes("a.txt");
    let diff = read_diff(
        sandbox.runner(),
        &repo.dir,
        &DiffTarget::Unstaged,
        DiffOptions::default(),
        std::slice::from_ref(&path),
        &repo.cancel,
    )
    .unwrap();
    let first = diff.files[0].hunks[0].id;
    let items = [(path, Some(Selection::hunks([first])))];
    repo.stashes()
        .push_selection(
            &items,
            DiffOptions::default().context_lines,
            Some("one hunk"),
        )
        .unwrap();
    let left = repo.read("a.txt");
    assert!(
        left.starts_with("1\n2\n3\n") && left.contains("\nx\n"),
        "{left}"
    );
    assert_eq!(repo.git(&["diff", "--cached", "--name-only"]), "b.txt\n");
    assert!(repo.git(&["stash", "show", "-p"]).contains("+two"));
    assert!(!repo.git_dir.join("graft-stash-index").exists());
}
