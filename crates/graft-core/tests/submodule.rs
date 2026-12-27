// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The submodule actions against real git, with local repositories as remotes.

use graft_core::git::CancelToken;
use graft_core::submodule::{SubmoduleError, Submodules};
use graft_core::testing::Sandbox;

#[test]
fn a_submodule_is_added_moved_staged_and_removed_and_changes_are_not_lost() {
    let sandbox = Sandbox::new();
    // Git allows a submodule from a folder only when told so.
    sandbox.git(
        &sandbox.work_dir(),
        &["config", "--global", "protocol.file.allow", "always"],
    );
    let inner = sandbox.repo("inner");
    inner.commit("one", |t| t.file("i.txt", "1\n"));
    let lib = sandbox.repo("lib");
    lib.commit("one", |t| t.file("l.txt", "1\n"));
    lib.git(&[
        "submodule",
        "add",
        "--quiet",
        inner.path().to_str().unwrap(),
        "inner",
    ]);
    lib.git(&["commit", "--quiet", "-m", "nest"]);
    let app = sandbox.repo("app");
    app.commit("init", |t| t.file("a.txt", "a\n"));
    let cancel = CancelToken::new();
    let subs = Submodules {
        runner: sandbox.runner(),
        top: app.path(),
        cancel: &cancel,
    };
    assert!(subs.list().is_empty());
    subs.add(lib.path().to_str().unwrap(), "vendor/lib", None)
        .unwrap();
    subs.update(None, false).unwrap();
    app.git(&["commit", "--quiet", "-m", "add lib"]);

    let listed = subs.list();
    let paths: Vec<&str> = listed.iter().map(|s| s.path.as_str()).collect();
    assert_eq!(paths, ["vendor/lib", "vendor/lib/inner"]);
    assert!(listed[0].initialized && !listed[0].dirty && !listed[0].url_differs);
    assert_eq!(listed[0].recorded, listed[0].head);

    let folder = app.path().join("vendor/lib");
    std::fs::write(folder.join("l.txt"), "2\n").unwrap();
    assert!(subs.list()[0].dirty);
    assert!(matches!(
        subs.remove("vendor/lib"),
        Err(SubmoduleError::Dirty)
    ));
    sandbox.git(&folder, &["commit", "--quiet", "-am", "two"]);
    assert_eq!(subs.list()[0].ahead_behind, Some((1, 0)));
    subs.stage("vendor/lib").unwrap();
    assert_eq!(subs.list()[0].ahead_behind, None);

    subs.set(
        "vendor/lib",
        Some("https://example.invalid/lib.git"),
        Some("main"),
    )
    .unwrap();
    assert_eq!(subs.list()[0].branch.as_deref(), Some("main"));
    app.git(&["commit", "--quiet", "-am", "moved"]);
    subs.remove("vendor/lib").unwrap();
    assert!(subs.list().is_empty());
    // Its commits are still in the repository.
    assert!(app.path().join(".git/modules/vendor/lib").is_dir());

    assert!(matches!(
        subs.add("ext::sh -c id", "x", None),
        Err(SubmoduleError::Invalid(_))
    ));
    assert!(matches!(
        subs.update(Some("nope"), false),
        Err(SubmoduleError::Unknown)
    ));
}
