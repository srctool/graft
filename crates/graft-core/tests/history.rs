// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

use std::fs;
use std::path::Path;

use graft_core::git::CancelToken;
use graft_core::history::{now, History, HistoryError, Options};
use graft_core::session::RepoPaths;
use graft_core::testing::{Repo, Sandbox};
use graft_core::text::GitPath;

fn paths(top: &Path, git_dir: &Path, common: &Path) -> RepoPaths {
    RepoPaths {
        top_level: top.to_path_buf(),
        git_dir: git_dir.to_path_buf(),
        common_dir: common.to_path_buf(),
    }
}

fn main_paths(repo: &Repo<'_>) -> RepoPaths {
    let git = repo.path().join(".git");
    paths(repo.path(), &git, &git)
}

fn read(repo: &Repo<'_>, file: &str) -> String {
    fs::read_to_string(repo.path().join(file)).unwrap()
}

fn write(repo: &Repo<'_>, file: &str, text: &str) {
    fs::write(repo.path().join(file), text).unwrap();
}

#[test]
fn snapshots_keep_untracked_files_and_leave_the_index_alone() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("history");
    repo.commit("init", |t| {
        t.file("a.txt", "one\n");
        t.file(".gitignore", "secret\n");
    });
    write(&repo, "a.txt", "two\n");
    write(&repo, "new.txt", "new\n");
    write(&repo, "secret", "ignored\n");
    let index = repo.git(&["ls-files", "-s"]);
    let paths = main_paths(&repo);
    let cancel = CancelToken::new();
    let history = History {
        runner: sandbox.runner(),
        paths: &paths,
        cancel: &cancel,
        options: Options::default(),
    };

    let first = history.take("changes", None).unwrap().unwrap();
    assert_eq!(first.trigger, "changes");
    assert_eq!(
        first.head.as_deref(),
        Some(repo.git(&["rev-parse", "HEAD"]).trim())
    );
    let files = repo.git(&["ls-tree", "-r", "--name-only", &first.id]);
    assert_eq!(files, ".gitignore\na.txt\nnew.txt\n");
    assert_eq!(repo.git(&["ls-files", "-s"]), index);
    assert_eq!(
        repo.git(&["log", "-1", "--format=%an <%ae>", &first.id]),
        "Graft <graft@localhost>\n"
    );
    // Nothing changed: no second one, unless it is named.
    assert_eq!(history.take("changes", None).unwrap(), None);
    let named = history
        .take("manual", Some("before  refactor\n"))
        .unwrap()
        .unwrap();
    assert_eq!(named.label.as_deref(), Some("before refactor"));
    assert_eq!(history.list(None).unwrap().len(), 2);
    assert!(fs::read_dir(repo.path().join(".git/graft"))
        .unwrap()
        .next()
        .is_none());
}

#[test]
fn restores_one_file_or_the_tree_and_keeps_what_came_later() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("restore");
    repo.commit("init", |t| {
        t.file("a.txt", "one\n");
        t.file("big.bin", "small\n");
    });
    write(&repo, "a.txt", "two\n");
    write(&repo, "draft.txt", "draft\n");
    let paths = main_paths(&repo);
    let cancel = CancelToken::new();
    let history = History {
        runner: sandbox.runner(),
        paths: &paths,
        cancel: &cancel,
        options: Options { max_file_bytes: 64 },
    };
    let snapshot = history.take("changes", None).unwrap().unwrap();

    write(&repo, "a.txt", "three\n");
    fs::remove_file(repo.path().join("draft.txt")).unwrap();
    history
        .restore(&snapshot.id, &[GitPath::from_bytes("draft.txt")])
        .unwrap();
    assert_eq!(read(&repo, "draft.txt"), "draft\n");
    assert_eq!(read(&repo, "a.txt"), "three\n");

    // A file over the limit is in no snapshot, so a restore must not put an older one over it.
    let big = "x".repeat(100);
    write(&repo, "big.bin", &big);
    write(&repo, "later.txt", "later\n");
    history.restore(&snapshot.id, &[]).unwrap();
    assert_eq!(read(&repo, "a.txt"), "two\n");
    assert_eq!(read(&repo, "big.bin"), big);
    assert_eq!(read(&repo, "later.txt"), "later\n");

    let head = repo.git(&["rev-parse", "HEAD"]);
    assert!(matches!(
        history.restore(head.trim(), &[]),
        Err(HistoryError::Unknown)
    ));
}

#[test]
fn a_linked_working_tree_has_its_own_chain_and_an_empty_repository_works() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("linked");
    let cancel = CancelToken::new();
    let paths_main = main_paths(&repo);
    let main = History {
        runner: sandbox.runner(),
        paths: &paths_main,
        cancel: &cancel,
        options: Options::default(),
    };
    write(&repo, "first.txt", "unborn\n");
    let unborn = main.take("changes", None).unwrap().unwrap();
    assert_eq!(unborn.head, None);

    repo.commit("init", |t| t.file("a.txt", "a\n"));
    repo.git(&["worktree", "add", "-q", "-b", "side", ".worktree/side"]);
    let common = repo.path().join(".git");
    let linked = paths(
        &repo.path().join(".worktree/side"),
        &common.join("worktrees/side"),
        &common,
    );
    let side = History {
        paths: &linked,
        ..main
    };
    assert!(side.list(None).unwrap().is_empty());
    side.take("changes", None).unwrap().unwrap();
    assert_eq!(side.list(None).unwrap().len(), 1);
    assert!(!repo
        .git(&["rev-parse", "refs/graft/history/side"])
        .is_empty());
}

#[test]
fn thinning_rechains_and_keeps_times() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("thin");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    let paths = main_paths(&repo);
    let cancel = CancelToken::new();
    let history = History {
        runner: sandbox.runner(),
        paths: &paths,
        cancel: &cancel,
        options: Options::default(),
    };
    for text in ["1", "2", "3"] {
        write(&repo, "a.txt", text);
        history.take("changes", None).unwrap().unwrap();
    }
    assert_eq!(history.thin(now()).unwrap(), 0);
    let before = history.list(None).unwrap();
    // Forty days on, only the newest is left, with its own time.
    assert_eq!(history.thin(now() + 40 * 24 * 3600).unwrap(), 2);
    let after = history.list(None).unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].tree, before[0].tree);
    assert_eq!(after[0].time, before[0].time);
}

#[test]
fn discard_backs_up_first_and_refuses_what_it_cannot() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("discard");
    repo.commit("init", |t| {
        t.file("a.txt", "one\n");
        t.file("big.bin", "small\n");
    });
    write(&repo, "a.txt", "staged\n");
    repo.git(&["add", "a.txt"]);
    write(&repo, "a.txt", "unstaged\n");
    write(&repo, "new.txt", "new\n");
    write(&repo, "added.txt", "added\n");
    repo.git(&["add", "added.txt"]);
    let paths = main_paths(&repo);
    let cancel = CancelToken::new();
    let history = History {
        runner: sandbox.runner(),
        paths: &paths,
        cancel: &cancel,
        options: Options { max_file_bytes: 64 },
    };
    let file = GitPath::from_bytes;

    history
        .discard(&[file("a.txt"), file("new.txt")], false)
        .unwrap();
    assert_eq!(read(&repo, "a.txt"), "staged\n");
    assert!(!repo.path().join("new.txt").exists());
    let backup = &history.list(Some(1)).unwrap()[0];
    assert_eq!(backup.trigger, "before discard");
    assert_eq!(
        repo.git(&["show", &format!("{}:new.txt", backup.id)]),
        "new\n"
    );

    history
        .discard(&[file("a.txt"), file("added.txt")], true)
        .unwrap();
    assert_eq!(read(&repo, "a.txt"), "one\n");
    assert!(!repo.path().join("added.txt").exists());
    assert_eq!(repo.git(&["status", "--porcelain"]), "");

    write(&repo, "a.txt", "kept\n");
    write(&repo, "big.bin", &"x".repeat(100));
    let refused = history.discard(&[file("a.txt"), file("big.bin")], false);
    assert!(matches!(refused, Err(HistoryError::TooLarge)));
    assert_eq!(read(&repo, "a.txt"), "kept\n");
}

#[test]
fn discard_to_head_before_the_first_commit_deletes() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("unborn");
    write(&repo, "a.txt", "a\n");
    repo.git(&["add", "a.txt"]);
    let paths = main_paths(&repo);
    let cancel = CancelToken::new();
    let history = History {
        runner: sandbox.runner(),
        paths: &paths,
        cancel: &cancel,
        options: Options::default(),
    };
    history
        .discard(&[GitPath::from_bytes("a.txt")], true)
        .unwrap();
    assert!(!repo.path().join("a.txt").exists());
    assert_eq!(repo.git(&["status", "--porcelain"]), "");
}

/// The same size and the same time as what git has recorded: only the index's own age says to read it again.
#[test]
fn a_change_git_cannot_see_from_the_file_times_is_still_recorded() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("racy");
    repo.git(&["config", "core.trustctime", "false"]);
    repo.git(&["config", "core.checkStat", "minimal"]);
    let then = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    let stamp = |file: &str| {
        fs::File::options()
            .write(true)
            .open(repo.path().join(file))
            .unwrap()
            .set_modified(then)
            .unwrap();
    };
    write(&repo, "a.txt", "one\n");
    stamp("a.txt");
    repo.git(&["add", "a.txt"]);
    repo.git(&["commit", "-q", "-m", "init"]);
    write(&repo, "a.txt", "two\n");
    stamp("a.txt");
    stamp(".git/index");
    let paths = main_paths(&repo);
    let cancel = CancelToken::new();
    let history = History {
        runner: sandbox.runner(),
        paths: &paths,
        cancel: &cancel,
        options: Options::default(),
    };

    let taken = history.take("changes", None).unwrap().unwrap();
    assert_eq!(repo.git(&["show", &format!("{}:a.txt", taken.id)]), "two\n");
}
