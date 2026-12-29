// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Clone and new repository, on real git in a sandbox.

use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use graft_core::clone::{clone, init, CloneError, CloneOptions, InitOptions};
use graft_core::git::{CancelToken, GitError};
use graft_core::testing::Sandbox;

fn entries(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn a_clone_goes_into_a_new_or_empty_folder_only() {
    let sandbox = Sandbox::new();
    let origin = sandbox.repo("origin");
    origin.commit("one", |t| t.file("a.txt", "a\n"));
    origin.commit("two", |t| t.file("a.txt", "b\n"));
    let url = origin.path().to_str().unwrap();
    let cancel = CancelToken::new();
    let work = sandbox.work_dir();

    let seen = Arc::new(Mutex::new(0));
    let count = seen.clone();
    let new = work.join("deeper/new");
    let shallow = CloneOptions {
        depth: Some(1),
        ..CloneOptions::default()
    };
    let file_url = format!("file://{}", if cfg!(windows) { "/" } else { "" }) + url;
    clone(
        sandbox.runner(),
        &file_url,
        &new,
        &shallow,
        Some(Arc::new(move |_| *count.lock().unwrap() += 1)),
        &cancel,
    )
    .unwrap();
    assert_eq!(std::fs::read_to_string(new.join("a.txt")).unwrap(), "b\n");
    assert!(new.join(".git/shallow").exists());
    assert!(*seen.lock().unwrap() > 0);

    let empty = work.join("empty");
    std::fs::create_dir(&empty).unwrap();
    let all = CloneOptions::default();
    clone(sandbox.runner(), url, &empty, &all, None, &cancel).unwrap();
    assert!(empty.join("a.txt").exists());

    let busy = work.join("busy");
    std::fs::create_dir(&busy).unwrap();
    std::fs::write(busy.join("keep"), "x").unwrap();
    for folder in [&busy, &busy.join("keep")] {
        let refused = clone(sandbox.runner(), url, folder, &all, None, &cancel);
        assert!(matches!(refused, Err(CloneError::NotEmpty(_))));
    }
    assert_eq!(entries(&busy), ["keep"]);
    let refused = clone(
        sandbox.runner(),
        "ext::sh -c x",
        &work.join("e"),
        &all,
        None,
        &cancel,
    );
    assert!(matches!(refused, Err(CloneError::Url)));
    assert!(!work.join("e").exists());
}

#[test]
fn a_failed_clone_leaves_what_was_there() {
    let sandbox = Sandbox::new();
    let work = sandbox.work_dir();
    let cancel = CancelToken::new();
    let nowhere = work.join("nowhere");
    let url = nowhere.to_str().unwrap();
    let all = CloneOptions::default();

    let new = work.join("a/b/new");
    assert!(clone(sandbox.runner(), url, &new, &all, None, &cancel).is_err());
    assert!(!work.join("a").exists());

    let empty = work.join("empty");
    std::fs::create_dir(&empty).unwrap();
    assert!(clone(sandbox.runner(), url, &empty, &all, None, &cancel).is_err());
    assert!(empty.is_dir() && entries(&empty).is_empty());
}

#[test]
fn a_cancelled_clone_removes_what_it_made() {
    let sandbox = Sandbox::new();
    // A server that takes the connection and never answers.
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("git://{}/repo", server.local_addr().unwrap());
    thread::spawn(move || {
        let held: Vec<_> = server.incoming().take(1).collect();
        thread::sleep(Duration::from_secs(60));
        drop(held);
    });
    let folder = sandbox.work_dir().join("clone");
    let cancel = CancelToken::new();
    let stop = cancel.clone();
    let made = folder.clone();
    thread::spawn(move || {
        while !made.join(".git").exists() {
            thread::sleep(Duration::from_millis(10));
        }
        stop.cancel();
    });
    let all = CloneOptions::default();
    let result = clone(sandbox.runner(), &url, &folder, &all, None, &cancel);
    assert!(matches!(result, Err(CloneError::Git(GitError::Cancelled))));
    assert!(!folder.exists());
}

#[test]
fn a_new_repository_commits_only_what_it_wrote() {
    let sandbox = Sandbox::new();
    let cancel = CancelToken::new();
    let folder = sandbox.work_dir().join("project");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("mine.txt"), "x").unwrap();
    std::fs::write(folder.join("README.md"), "kept\n").unwrap();
    let options = InitOptions {
        branch: Some("trunk".into()),
        gitignore: Some("Rust".into()),
        readme: true,
        first_commit: true,
    };
    init(sandbox.runner(), &folder, &options, &cancel).unwrap();
    let git = |args: &[&str]| {
        let command = graft_core::git::GitCommand::read(args);
        let out = sandbox.runner().run(&command, &folder, &cancel).unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    assert_eq!(git(&["ls-tree", "--name-only", "trunk"]), ".gitignore\n");
    assert_eq!(
        std::fs::read_to_string(folder.join("README.md")).unwrap(),
        "kept\n"
    );
    let again = init(sandbox.runner(), &folder, &options, &cancel);
    assert!(matches!(again, Err(CloneError::Repository(_))));

    let bad = InitOptions {
        branch: Some("a..b".into()),
        ..InitOptions::default()
    };
    let none = sandbox.work_dir().join("none");
    let refused = init(sandbox.runner(), &none, &bad, &cancel);
    assert!(matches!(refused, Err(CloneError::Branch(_))));
    assert!(!none.exists());
}

#[test]
fn a_first_commit_that_fails_leaves_no_repository() {
    let sandbox = Sandbox::new();
    std::fs::write(sandbox.global_config(), "[user]\n\tuseConfigOnly = true\n").unwrap();
    let cancel = CancelToken::new();
    let folder = sandbox.work_dir().join("project");
    let options = InitOptions {
        readme: true,
        first_commit: true,
        ..InitOptions::default()
    };
    assert!(init(sandbox.runner(), &folder, &options, &cancel).is_err());
    assert!(!folder.exists());
}

#[test]
fn a_password_in_the_address_is_not_kept() {
    let sandbox = Sandbox::new();
    let origin = sandbox.repo("origin");
    origin.commit("one", |t| t.file("a.txt", "a\n"));
    let url = "https://me:hunter2@example.invalid/origin";
    let path = origin.path().to_str().unwrap().replace('\\', "/");
    let mut config = std::fs::read_to_string(sandbox.global_config()).unwrap();
    config.push_str(&format!("[url \"{path}\"]\n\tinsteadOf = {url}\n"));
    std::fs::write(sandbox.global_config(), config).unwrap();

    let folder = sandbox.work_dir().join("copy");
    let cancel = CancelToken::new();
    let all = CloneOptions::default();
    clone(sandbox.runner(), url, &folder, &all, None, &cancel).unwrap();

    let kept = std::fs::read_to_string(folder.join(".git/config")).unwrap();
    assert!(kept.contains("https://me@example.invalid/origin"), "{kept}");
    assert!(!kept.contains("hunter2"));
}
