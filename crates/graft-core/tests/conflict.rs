// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Conflicted paths against real git in a sandbox.

use std::path::PathBuf;

use graft_core::conflict::{ConflictError, Conflicts, Side, Version};
use graft_core::git::CancelToken;
use graft_core::testing::Sandbox;
use graft_core::text::GitPath;

/// `main` and `topic` both changed `a.txt`; `gone.txt` is deleted on `main` and changed on `topic`.
fn conflicted(sandbox: &Sandbox) -> PathBuf {
    let work = sandbox.work_dir();
    sandbox.git(&work, &["init", "--quiet", "--initial-branch=main", "r"]);
    let dir = work.join("r");
    let commit = |message: &str, files: &[(&str, &str)]| {
        for (name, content) in files {
            std::fs::write(dir.join(name), content).unwrap();
        }
        sandbox.git(&dir, &["add", "-A"]);
        sandbox.git(&dir, &["commit", "--quiet", "-m", message]);
    };
    commit("base", &[("a.txt", "base\n"), ("gone.txt", "g\n")]);
    sandbox.git(&dir, &["switch", "--quiet", "-c", "topic"]);
    commit("theirs", &[("a.txt", "theirs\n"), ("gone.txt", "g2\n")]);
    sandbox.git(&dir, &["switch", "--quiet", "main"]);
    std::fs::remove_file(dir.join("gone.txt")).unwrap();
    commit("ours", &[("a.txt", "ours\n")]);
    // Stops on the conflicts: the exit code is not a failure of the test.
    let _ = std::process::Command::new("git")
        .args(["merge", "--no-edit", "topic"])
        .current_dir(&dir)
        .env_clear()
        .envs(sandbox.env())
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .output()
        .unwrap();
    dir
}

#[test]
fn the_three_versions_are_read_and_one_side_is_taken() {
    let sandbox = Sandbox::new();
    let dir = conflicted(&sandbox);
    let cancel = CancelToken::new();
    let conflicts = Conflicts {
        runner: sandbox.runner(),
        cwd: &dir,
        cancel: &cancel,
    };
    let a = GitPath::from_bytes("a.txt");
    let read = conflicts.read(&a).unwrap();
    assert_eq!(read.base, Version::Text("base\n".into()));
    assert_eq!(read.ours, Version::Text("ours\n".into()));
    assert_eq!(read.theirs, Version::Text("theirs\n".into()));
    assert!(matches!(&read.result, Version::Text(t) if t.contains("<<<<<<<")));
    assert_eq!(read.tool, None);
    assert!(matches!(
        conflicts.mergetool(&a),
        Err(ConflictError::NoTool)
    ));

    let gone = GitPath::from_bytes("gone.txt");
    assert_eq!(conflicts.read(&gone).unwrap().ours, Version::Absent);
    conflicts.take(&gone, Side::Ours).unwrap();
    assert!(!dir.join("gone.txt").exists());

    conflicts.take(&a, Side::Theirs).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "theirs\n"
    );
    assert_eq!(sandbox.git(&dir, &["ls-files", "-u"]), "");
    assert!(matches!(
        conflicts.read(&a),
        Err(ConflictError::NotInConflict)
    ));
}

#[test]
fn a_resolution_is_written_only_over_what_was_opened_and_never_through_a_link() {
    let sandbox = Sandbox::new();
    let dir = conflicted(&sandbox);
    let cancel = CancelToken::new();
    let conflicts = Conflicts {
        runner: sandbox.runner(),
        cwd: &dir,
        cancel: &cancel,
    };
    let a = GitPath::from_bytes("a.txt");
    let opened = std::fs::read_to_string(dir.join("a.txt")).unwrap();
    assert!(matches!(
        conflicts.resolve(&a, "both\n", "something else"),
        Err(ConflictError::Changed)
    ));
    #[cfg(unix)]
    {
        let outside = sandbox.work_dir().join("outside.txt");
        std::fs::write(&outside, &opened).unwrap();
        std::fs::remove_file(dir.join("a.txt")).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("a.txt")).unwrap();
        assert!(conflicts.resolve(&a, "both\n", &opened).is_err());
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), opened);
        std::fs::remove_file(dir.join("a.txt")).unwrap();
        std::fs::write(dir.join("a.txt"), &opened).unwrap();
    }
    conflicts.resolve(&a, "both\n", &opened).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "both\n"
    );
    assert!(!sandbox.git(&dir, &["ls-files", "-u"]).contains("a.txt"));
}
