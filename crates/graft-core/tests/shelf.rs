// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Shelves against real git in a sandbox, the note's two Done-when checks among them.

use std::path::{Path, PathBuf};

use graft_core::diff::{read_diff, DiffOptions, DiffTarget};
use graft_core::git::CancelToken;
use graft_core::shelf::{Restored, ShelfError, ShelveOptions, Shelves};
use graft_core::stage::Selection;
use graft_core::testing::Sandbox;
use graft_core::text::GitPath;

fn init(sandbox: &Sandbox) -> PathBuf {
    let work = sandbox.work_dir();
    sandbox.git(&work, &["init", "--quiet", "--initial-branch=main", "a"]);
    let dir = work.join("a");
    let lines: String = (1..=30).map(|n| format!("{n}\n")).collect();
    write(&dir, "f.txt", &lines);
    write(&dir, "g.txt", "g\n");
    sandbox.git(&dir, &["add", "-A"]);
    sandbox.git(&dir, &["commit", "--quiet", "-m", "base"]);
    dir
}

fn write(dir: &Path, name: &str, content: &str) {
    std::fs::write(dir.join(name), content).unwrap();
}

fn read(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).unwrap_or_default()
}

fn named(name: &str) -> ShelveOptions {
    ShelveOptions {
        name: name.into(),
        ..ShelveOptions::default()
    }
}

fn path(name: &str) -> GitPath {
    GitPath::from_bytes(name)
}

fn hunks_of(sandbox: &Sandbox, dir: &Path, name: &str) -> Vec<graft_core::diff::DiffId> {
    let diff = read_diff(
        sandbox.runner(),
        dir,
        &DiffTarget::Unstaged,
        DiffOptions::default(),
        &[path(name)],
        &CancelToken::new(),
    )
    .unwrap();
    diff.files[0].hunks.iter().map(|h| h.id).collect()
}

macro_rules! shelves {
    ($sandbox:expr, $dir:expr, $git_dir:ident, $cancel:ident) => {{
        Shelves {
            runner: $sandbox.runner(),
            cwd: &$dir,
            git_dir: &$git_dir,
            cancel: &$cancel,
        }
    }};
}

#[test]
fn two_hunks_shelved_here_unshelve_in_another_worktree_ten_commits_on() {
    let sandbox = Sandbox::new();
    let dir = init(&sandbox);
    let other = sandbox.work_dir().join("b");
    sandbox.git(&dir, &["worktree", "add", "--quiet", "-b", "ahead", "../b"]);
    for n in 0..10 {
        write(&other, "g.txt", &format!("{n}\n"));
        sandbox.git(&other, &["commit", "--quiet", "-am", "on"]);
    }
    let edited = read(&dir, "f.txt")
        .replace("\n3\n", "\nthree\n")
        .replace("\n15\n", "\nfifteen\n")
        .replace("\n28\n", "\ntwenty-eight\n");
    write(&dir, "f.txt", &edited);
    let ids = hunks_of(&sandbox, &dir, "f.txt");
    let (git_dir, cancel) = (dir.join(".git"), CancelToken::new());
    let here = shelves!(sandbox, dir, git_dir, cancel);
    let picked = [(path("f.txt"), Some(Selection::hunks([ids[0], ids[2]])))];
    let id = here.shelve(&picked, 3, &named("two hunks")).unwrap();
    let left = read(&dir, "f.txt");
    assert!(
        left.contains("fifteen") && !left.contains("three"),
        "{left}"
    );

    let there_git = git_dir.join("worktrees/b");
    let there = shelves!(sandbox, other, there_git, cancel);
    assert_eq!(there.restore(&id, &[], 3, true).unwrap(), Restored::Done);
    let got = read(&other, "f.txt");
    assert!(got.contains("three") && got.contains("twenty-eight") && !got.contains("fifteen"));
    assert_eq!(
        sandbox.git(&other, &["diff", "--cached", "--name-only"]),
        ""
    );
    assert!(here.list().unwrap().is_empty());
    assert_eq!(here.deleted().unwrap()[0].id, id);
}

#[test]
fn a_shelf_is_listed_renamed_exported_applied_with_git_and_imported() {
    let sandbox = Sandbox::new();
    let dir = init(&sandbox);
    write(&dir, "g.txt", "changed\n");
    write(&dir, "new.txt", "new\n");
    let (git_dir, cancel) = (dir.join(".git"), CancelToken::new());
    let shelves = shelves!(sandbox, dir, git_dir, cancel);
    let picked = [(path("g.txt"), None), (path("new.txt"), None)];
    let id = shelves.shelve(&picked, 3, &named("work")).unwrap();
    assert_eq!(read(&dir, "g.txt"), "g\n");
    assert!(!dir.join("new.txt").exists());
    let shelf = shelves.list().unwrap().remove(0);
    assert_eq!((shelf.name.as_str(), shelf.files), ("work", 2));
    assert_eq!(shelf.branch.as_deref(), Some("main"));
    let message = sandbox.git(&dir, &["log", "-1", "--format=%an%n%B", &shelf.commit]);
    assert!(message.starts_with("Graft\nwork\n"), "{message}");
    assert!(
        message.contains("Graft-Shelf-Version: 1") && message.contains("Graft-Untracked: new.txt")
    );

    shelves.rename(&id, "better", "why").unwrap();
    let shelf = shelves.list().unwrap().remove(0);
    assert_eq!(
        (shelf.name.as_str(), shelf.description.as_str()),
        ("better", "why")
    );

    let patch = shelves.export(&id).unwrap();
    std::fs::write(sandbox.work_dir().join("x.patch"), &patch).unwrap();
    sandbox.git(&dir, &["apply", "../x.patch"]);
    assert_eq!(read(&dir, "new.txt"), "new\n");
    sandbox.git(&dir, &["checkout", "--quiet", "g.txt"]);
    std::fs::remove_file(dir.join("new.txt")).unwrap();

    let imported = shelves.import("again", &patch).unwrap();
    assert_eq!(read(&dir, "g.txt"), "g\n");
    assert_eq!(shelves.files(&imported).unwrap().len(), 2);
    assert!(matches!(
        shelves.import("bad", b"nonsense"),
        Err(ShelfError::Patch)
    ));

    // One file unshelved leaves the other on the shelf.
    shelves
        .restore(&imported, &[(path("g.txt"), None)], 3, true)
        .unwrap();
    assert_eq!(read(&dir, "g.txt"), "changed\n");
    assert_eq!(shelves.files(&imported).unwrap()[0].path, path("new.txt"));
}

#[test]
fn a_conflict_keeps_the_shelf_and_deleting_can_be_taken_back() {
    let sandbox = Sandbox::new();
    let dir = init(&sandbox);
    write(&dir, "g.txt", "shelved\n");
    let (git_dir, cancel) = (dir.join(".git"), CancelToken::new());
    let shelves = shelves!(sandbox, dir, git_dir, cancel);
    let id = shelves
        .shelve(&[(path("g.txt"), None)], 3, &named("s"))
        .unwrap();
    write(&dir, "g.txt", "committed\n");
    sandbox.git(&dir, &["commit", "--quiet", "-am", "other"]);
    assert_eq!(
        shelves.restore(&id, &[], 3, true).unwrap(),
        Restored::Conflicts
    );
    assert!(read(&dir, "g.txt").contains("<<<<<<<"));
    assert_eq!(shelves.list().unwrap().len(), 1);
    sandbox.git(&dir, &["reset", "--quiet", "--hard"]);

    shelves.delete(&id).unwrap();
    assert!(shelves.list().unwrap().is_empty());
    shelves.undelete(&id).unwrap();
    assert_eq!(shelves.list().unwrap().len(), 1);
    assert_eq!(
        shelves.restore_to_branch(&id, "from-shelf").unwrap(),
        Restored::Done
    );
    assert_eq!(read(&dir, "g.txt"), "shelved\n");

    sandbox.git(&dir, &["reset", "--quiet", "--hard"]);
    write(&dir, "f.txt", "f\n");
    let a = shelves
        .shelve(&[(path("f.txt"), None)], 3, &named("a"))
        .unwrap();
    write(&dir, "g.txt", "b\n");
    let b = shelves
        .shelve(&[(path("g.txt"), None)], 3, &named("b"))
        .unwrap();
    let both = shelves.merge(&a, &b, "both").unwrap();
    assert_eq!(shelves.files(&both).unwrap().len(), 2);
}
