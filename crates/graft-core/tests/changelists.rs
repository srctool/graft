// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

use std::fs;

use graft_core::changelists::{
    adopt_staged, load, mode, save, set_mode, ChangelistError, Changelists, ListIndex, DEFAULT_ID,
};
use graft_core::commit::{commit, CommitRequest};
use graft_core::git::CancelToken;
use graft_core::session::RepoPaths;
use graft_core::status::{read_status, ChangeEntry, StatusOptions};
use graft_core::testing::{Repo, Sandbox};
use graft_core::text::GitPath;

fn paths(repo: &Repo<'_>) -> RepoPaths {
    let git = repo.path().join(".git");
    RepoPaths {
        top_level: repo.path().to_path_buf(),
        git_dir: git.clone(),
        common_dir: git,
    }
}

fn write(repo: &Repo<'_>, file: &str, text: &str) {
    fs::write(repo.path().join(file), text).unwrap();
}

fn changes(sandbox: &Sandbox, repo: &Repo<'_>) -> Vec<ChangeEntry> {
    let options = StatusOptions {
        include_ignored: false,
        show_stash: false,
    };
    let tree = read_status(
        sandbox.runner(),
        repo.path(),
        options,
        false,
        &CancelToken::new(),
    )
    .unwrap();
    tree.copies.into_iter().next().unwrap().status.entries
}

fn files(lists: &Changelists, id: u32) -> Vec<String> {
    lists
        .get(id)
        .unwrap()
        .files()
        .iter()
        .map(|p| p.display().into_owned())
        .collect()
}

fn path(name: &str) -> GitPath {
    GitPath::from(name)
}

#[test]
fn new_changes_land_in_the_active_list_and_follow_renames() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("lists");
    repo.commit("init", |t| {
        t.file("a.txt", "a\n");
        t.file("b.txt", "b\n");
    });
    write(&repo, "a.txt", "a2\n");
    let mut lists = Changelists::default();
    assert!(lists.reconcile(&changes(&sandbox, &repo)));
    assert_eq!(files(&lists, DEFAULT_ID), ["a.txt"]);

    let agent = lists.create("  Agent   work ", "").unwrap();
    assert_eq!(lists.get(agent).unwrap().name, "Agent work");
    assert!(matches!(
        lists.create("agent work", ""),
        Err(ChangelistError::NameTaken)
    ));
    lists.set_active(agent).unwrap();
    write(&repo, "b.txt", "b2\n");
    lists.reconcile(&changes(&sandbox, &repo));
    assert_eq!(files(&lists, DEFAULT_ID), ["a.txt"]);
    assert_eq!(files(&lists, agent), ["b.txt"]);

    repo.git(&["mv", "-f", "a.txt", "c.txt"]);
    lists.reconcile(&changes(&sandbox, &repo));
    assert_eq!(files(&lists, DEFAULT_ID), ["c.txt"]);

    lists.delete(agent).unwrap();
    assert_eq!(lists.active, DEFAULT_ID);
    assert_eq!(files(&lists, DEFAULT_ID), ["b.txt", "c.txt"]);
    assert!(matches!(
        lists.delete(DEFAULT_ID),
        Err(ChangelistError::DefaultStays)
    ));
    repo.git(&["reset", "--hard", "-q"]);
    lists.reconcile(&changes(&sandbox, &repo));
    assert!(files(&lists, DEFAULT_ID).is_empty());
}

#[test]
fn committing_a_list_takes_only_its_files_and_keeps_what_else_was_staged() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("commit");
    repo.commit("init", |t| {
        t.file("a.txt", "a\n");
        t.file("b.txt", "b\n");
        t.file("gone.txt", "g\n");
    });
    write(&repo, "a.txt", "a2\n");
    write(&repo, "b.txt", "b2\n");
    write(&repo, "new.txt", "new\n");
    fs::remove_file(repo.path().join("gone.txt")).unwrap();
    repo.git(&["add", "b.txt"]);
    let now = changes(&sandbox, &repo);
    let mut lists = Changelists::default();
    lists.reconcile(&now);
    let fix = lists.create("Fix", "").unwrap();
    lists
        .move_files(&[path("a.txt"), path("gone.txt"), path("new.txt")], fix)
        .unwrap();

    let cancel = CancelToken::new();
    let repo_paths = paths(&repo);
    let index = ListIndex::build(
        sandbox.runner(),
        &repo_paths,
        lists.get(fix).unwrap(),
        &now,
        &cancel,
    )
    .unwrap();
    let request = CommitRequest {
        message: Some("fix".to_owned()),
        ..CommitRequest::default()
    };
    commit(index.runner(), repo.path(), &request, &cancel).unwrap();
    index
        .settle(sandbox.runner(), repo.path(), &cancel)
        .unwrap();

    assert_eq!(
        repo.git(&["show", "--name-status", "--format=", "HEAD"]),
        "M\ta.txt\nD\tgone.txt\nA\tnew.txt\n"
    );
    // b.txt was staged by hand and stays so.
    assert_eq!(repo.git(&["status", "--porcelain"]), "M  b.txt\n");
    drop(index);
    assert!(fs::read_dir(repo.path().join(".git/graft"))
        .unwrap()
        .next()
        .is_none());
}

#[test]
fn the_first_commit_can_come_from_a_list_and_a_merge_refuses() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("unborn");
    write(&repo, "a.txt", "a\n");
    let now = changes(&sandbox, &repo);
    let mut lists = Changelists::default();
    lists.reconcile(&now);
    let cancel = CancelToken::new();
    let repo_paths = paths(&repo);
    let build = || {
        ListIndex::build(
            sandbox.runner(),
            &repo_paths,
            lists.get(DEFAULT_ID).unwrap(),
            &now,
            &cancel,
        )
    };
    let request = CommitRequest {
        message: Some("first".to_owned()),
        ..CommitRequest::default()
    };
    let index = build().unwrap();
    commit(index.runner(), repo.path(), &request, &cancel).unwrap();
    index
        .settle(sandbox.runner(), repo.path(), &cancel)
        .unwrap();
    assert_eq!(repo.git(&["status", "--porcelain"]), "");

    fs::write(repo_paths.git_dir.join("MERGE_HEAD"), "x").unwrap();
    assert!(matches!(build(), Err(ChangelistError::Conflicted)));
}

#[test]
fn the_files_are_versioned_and_a_newer_one_is_left_alone() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("store");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    let repo_paths = paths(&repo);
    assert_eq!(load(&repo_paths).unwrap(), Changelists::default());
    assert!(!mode(&repo_paths).unwrap());

    write(&repo, "a.txt", "a2\n");
    repo.git(&["add", "a.txt"]);
    let mut lists = Changelists::default();
    adopt_staged(&mut lists, &changes(&sandbox, &repo)).unwrap();
    assert_eq!(lists.lists[1].name, "Staged");
    assert_eq!(files(&lists, 1), ["a.txt"]);
    save(&repo_paths, &lists).unwrap();
    assert_eq!(load(&repo_paths).unwrap(), lists);
    set_mode(&repo_paths, true).unwrap();
    assert!(mode(&repo_paths).unwrap());

    let file = repo.path().join(".git/graft/changelists.json");
    let newer = r#"{"version": 2, "lists": []}"#;
    fs::write(&file, newer).unwrap();
    assert!(matches!(
        load(&repo_paths),
        Err(ChangelistError::NewerFormat)
    ));
    assert_eq!(fs::read_to_string(&file).unwrap(), newer);

    fs::write(&file, "not json").unwrap();
    assert_eq!(load(&repo_paths).unwrap(), Changelists::default());
    let aside = fs::read_dir(repo.path().join(".git/graft"))
        .unwrap()
        .any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .contains(".corrupt-")
        });
    assert!(aside);
}
