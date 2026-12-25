// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Ignoring and cleaning, on real git in a sandbox: the global file is the sandbox's, never the user's.

use graft_core::git::CancelToken;
use graft_core::ignore::{Ignore, IgnoreError, Ignored, Target};
use graft_core::session::Sessions;
use graft_core::testing::Sandbox;
use graft_core::text::GitPath;

fn path(text: &str) -> GitPath {
    GitPath::from_bytes(text)
}

fn names(list: &[GitPath]) -> Vec<String> {
    list.iter().map(|p| p.display().into_owned()).collect()
}

#[test]
fn patterns_are_previewed_added_once_explained_and_files_untracked() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("ignore");
    repo.commit("start", |t| t.file("kept.log", "tracked\n"));
    std::fs::write(repo.path().join("a.log"), "a").unwrap();
    std::fs::write(repo.path().join("b.txt"), "b").unwrap();
    let sessions = Sessions::new(
        sandbox.runner().clone(),
        std::sync::Arc::new(|_| {}),
        Default::default(),
    );
    let session = sessions.open(repo.path()).unwrap().session.unwrap();
    let cancel = CancelToken::new();
    let ignore = Ignore {
        runner: sandbox.runner(),
        paths: session.paths(),
        cancel: &cancel,
    };

    assert_eq!(names(&ignore.matching("*.log").unwrap()), ["a.log"]);
    assert!(matches!(
        ignore.matching("a\n!b"),
        Err(IgnoreError::Pattern)
    ));
    ignore.add("*.log", Target::Repository).unwrap();
    ignore.add("*.log", Target::Repository).unwrap();
    assert_eq!(
        std::fs::read_to_string(repo.path().join(".gitignore")).unwrap(),
        "*.log\n"
    );
    let why = ignore.why(&path("a.log")).unwrap().unwrap();
    assert_eq!((why.source.as_str(), why.line), (".gitignore", 1));
    assert_eq!(ignore.why(&path("b.txt")).unwrap(), None);

    ignore.add("/b.txt", Target::Exclude).unwrap();
    assert!(ignore.why(&path("b.txt")).unwrap().is_some());
    let global = ignore.add("*.swp", Target::Global).unwrap();
    assert!(global.starts_with(sandbox.xdg_config_home()), "{global:?}");
    std::fs::write(repo.path().join("x.swp"), "s").unwrap();
    assert!(ignore.why(&path("x.swp")).unwrap().is_some());

    ignore.untrack(&path("kept.log")).unwrap();
    assert!(repo.path().join("kept.log").exists());
    assert_eq!(repo.git(&["ls-files", "kept.log"]), "");

    #[cfg(unix)]
    {
        let outside = sandbox.home().join("outside");
        std::fs::write(&outside, "secret\n").unwrap();
        std::fs::remove_file(repo.path().join(".gitignore")).unwrap();
        std::os::unix::fs::symlink(&outside, repo.path().join(".gitignore")).unwrap();
        assert!(matches!(
            ignore.add("*.tmp", Target::Repository),
            Err(IgnoreError::Link(_))
        ));
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "secret\n");
    }
}

#[test]
fn a_clean_removes_only_what_was_picked_from_its_list() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("clean");
    repo.commit("start", |t| t.file(".gitignore", "*.log\n"));
    let write = |name: &str, text: &str| {
        let full = repo.path().join(name);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
    };
    write("big.txt", "0123456789");
    write("build/out.txt", "12345");
    write("build/debug.log", "log");
    write("keep.txt", "k");
    write("run.log", "r");
    sandbox.git(repo.path(), &["init", "-q", "nested"]);
    write("nested/file", "n");
    let sessions = Sessions::new(
        sandbox.runner().clone(),
        std::sync::Arc::new(|_| {}),
        Default::default(),
    );
    let session = sessions.open(repo.path()).unwrap().session.unwrap();
    let cancel = CancelToken::new();
    let ignore = Ignore {
        runner: sandbox.runner(),
        paths: session.paths(),
        cancel: &cancel,
    };

    let untracked = ignore.removable(Ignored::No).unwrap();
    let found = |list: &[graft_core::ignore::Removable], name: &str| {
        list.iter().find(|r| r.path == path(name)).cloned()
    };
    assert!(found(&untracked, "nested").unwrap().repository);
    assert!(found(&untracked, "build").unwrap().folder);
    assert_eq!(found(&untracked, "big.txt").unwrap().size, 10);
    assert_eq!(found(&untracked, "run.log"), None);
    let only = ignore.removable(Ignored::Only).unwrap();
    assert!(found(&only, "run.log").unwrap().ignored);

    // A folder without its ignored file picked keeps that file; a tracked file is never on the list.
    ignore
        .clean(
            Ignored::Also,
            &[path("big.txt"), path("build"), path(".gitignore")],
        )
        .unwrap();
    assert!(!repo.path().join("big.txt").exists());
    assert!(!repo.path().join("build/out.txt").exists());
    assert!(repo.path().join("build/debug.log").exists());
    assert!(repo.path().join(".gitignore").exists());
    assert!(repo.path().join("keep.txt").exists());
    assert!(repo.path().join("nested/file").exists());

    ignore
        .clean(Ignored::Also, &[path("run.log"), path("nested")])
        .unwrap();
    assert!(!repo.path().join("run.log").exists());
    assert!(!repo.path().join("nested").exists());
    assert!(repo.path().join("keep.txt").exists());
}
