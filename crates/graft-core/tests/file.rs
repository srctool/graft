// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! A file's text on each side (worktree, index, commit) against real git in a sandbox, and the refusals.

use graft_core::file::{read_file_text, FileError, FileSource, MAX_FILE_BYTES};
use graft_core::git::CancelToken;
use graft_core::testing::{Repo, Sandbox};
use graft_core::text::GitPath;

fn read(
    sandbox: &Sandbox,
    repo: &Repo,
    source: FileSource,
    path: &str,
) -> Result<graft_core::file::FileText, FileError> {
    read_file_text(
        sandbox.runner(),
        repo.path(),
        &source,
        &GitPath::from(path),
        &CancelToken::new(),
    )
}

fn text(sandbox: &Sandbox, repo: &Repo, source: FileSource, path: &str) -> String {
    read(sandbox, repo, source, path).unwrap().text
}

#[test]
fn each_side_gives_its_own_text() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("sides");
    repo.commit("one", |t| t.file("docs/a.md", "# one\n"));
    repo.commit("two", |t| t.file("docs/a.md", "# two\n"));
    // Staged, then changed again on disk.
    std::fs::write(repo.path().join("docs/a.md"), "# staged\n").unwrap();
    repo.git(&["add", "docs/a.md"]);
    std::fs::write(repo.path().join("docs/a.md"), "# disk\n").unwrap();

    assert_eq!(
        text(&sandbox, &repo, FileSource::Worktree, "docs/a.md"),
        "# disk\n"
    );
    assert_eq!(
        text(&sandbox, &repo, FileSource::Index, "docs/a.md"),
        "# staged\n"
    );
    assert_eq!(
        text(
            &sandbox,
            &repo,
            FileSource::Commit("HEAD".into()),
            "docs/a.md"
        ),
        "# two\n"
    );
    assert_eq!(
        text(
            &sandbox,
            &repo,
            FileSource::Commit("HEAD~1".into()),
            "docs/a.md"
        ),
        "# one\n"
    );
    let size = read(&sandbox, &repo, FileSource::Worktree, "docs/a.md")
        .unwrap()
        .size;
    assert_eq!(size, 7);
}

#[test]
fn a_missing_file_or_commit_is_not_found() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("missing");
    repo.commit("one", |t| t.file("a.md", "a\n"));
    for (source, path) in [
        (FileSource::Worktree, "nope.md"),
        (FileSource::Index, "nope.md"),
        (FileSource::Commit("HEAD".into()), "nope.md"),
        (FileSource::Commit("does-not-exist".into()), "a.md"),
        (FileSource::Commit("-x".into()), "a.md"),
        (FileSource::Commit("HEAD:a.md".into()), "a.md"),
        (FileSource::Worktree, "../a.md"),
        (FileSource::Index, "./a.md"),
    ] {
        let label = format!("{source:?} {path}");
        let result = read(&sandbox, &repo, source, path);
        assert!(
            matches!(result, Err(FileError::NotFound)),
            "{label}: {result:?}"
        );
    }
}

#[test]
fn a_file_added_after_the_commit_is_not_in_it() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("late");
    repo.commit("one", |t| t.file("a.md", "a\n"));
    repo.commit("two", |t| t.file("b.md", "b\n"));
    let at_one = read(&sandbox, &repo, FileSource::Commit("HEAD~1".into()), "b.md");
    assert!(matches!(at_one, Err(FileError::NotFound)), "{at_one:?}");
}

#[test]
fn a_folder_is_not_a_file() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("folder");
    repo.commit("one", |t| t.file("docs/a.md", "a\n"));
    for source in [
        FileSource::Worktree,
        FileSource::Index,
        FileSource::Commit("HEAD".into()),
    ] {
        let label = format!("{source:?}");
        let result = read(&sandbox, &repo, source, "docs");
        assert!(
            matches!(result, Err(FileError::NotAFile)),
            "{label}: {result:?}"
        );
    }
}

#[test]
fn text_that_is_not_utf8_is_refused() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("latin1");
    repo.commit("one", |t| t.file("a.md", b"caf\xe9\n"));
    for source in [
        FileSource::Worktree,
        FileSource::Index,
        FileSource::Commit("HEAD".into()),
    ] {
        let label = format!("{source:?}");
        let result = read(&sandbox, &repo, source, "a.md");
        assert!(
            matches!(result, Err(FileError::NotText)),
            "{label}: {result:?}"
        );
    }
}

#[test]
fn a_byte_order_mark_is_dropped_and_utf8_is_kept() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("bom");
    repo.commit("one", |t| {
        t.file("a.md", "\u{feff}---\ntitle: é 日本\n---\n")
    });
    let got = read(&sandbox, &repo, FileSource::Commit("HEAD".into()), "a.md").unwrap();
    assert_eq!(got.text, "---\ntitle: é 日本\n---\n");
    assert_eq!(got.size, 3 + "---\ntitle: é 日本\n---\n".len() as u64);
}

#[test]
fn a_file_over_the_limit_is_refused_on_every_side() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("big");
    let big = vec![b'a'; MAX_FILE_BYTES as usize + 1];
    repo.commit("one", |t| t.file("big.md", &big));
    let exact = vec![b'a'; MAX_FILE_BYTES as usize];
    repo.commit("two", |t| t.file("exact.md", &exact));
    for source in [
        FileSource::Worktree,
        FileSource::Index,
        FileSource::Commit("HEAD".into()),
    ] {
        let label = format!("{source:?}");
        let result = read(&sandbox, &repo, source.clone(), "big.md");
        assert!(
            matches!(result, Err(FileError::TooLarge { size, limit }) if size == MAX_FILE_BYTES + 1 && limit == MAX_FILE_BYTES),
            "{label}: {result:?}"
        );
        let at_limit = read(&sandbox, &repo, source, "exact.md").unwrap();
        assert_eq!(at_limit.size, MAX_FILE_BYTES);
    }
}

#[cfg(unix)]
#[test]
fn a_symlink_is_never_followed() {
    use std::os::unix::fs::symlink;
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("links");
    let outside = sandbox.home().join("secret.md");
    std::fs::write(&outside, "secret\n").unwrap();
    repo.commit("one", |t| t.file("real.md", "real\n"));
    symlink(&outside, repo.path().join("link.md")).unwrap();
    symlink(sandbox.home(), repo.path().join("home")).unwrap();
    symlink("real.md", repo.path().join("inside.md")).unwrap();
    repo.git(&["add", "link.md", "inside.md", "home"]);
    repo.commit("links", |_| {});

    for path in ["link.md", "inside.md", "home/secret.md"] {
        let result = read(&sandbox, &repo, FileSource::Worktree, path);
        assert!(
            matches!(result, Err(FileError::NotAFile)),
            "{path}: {result:?}"
        );
    }
    for source in [FileSource::Index, FileSource::Commit("HEAD".into())] {
        let result = read(&sandbox, &repo, source.clone(), "link.md");
        assert!(
            matches!(result, Err(FileError::NotAFile)),
            "{source:?}: {result:?}"
        );
    }
}

#[test]
fn a_path_that_looks_like_a_pattern_means_itself() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("glob");
    repo.commit("one", |t| {
        t.file("a.md", "plain\n");
        t.file("b.md", "plain b\n");
        t.file("[ab].md", "bracket\n");
    });
    assert_eq!(
        text(&sandbox, &repo, FileSource::Index, "[ab].md"),
        "bracket\n"
    );
    assert_eq!(
        text(
            &sandbox,
            &repo,
            FileSource::Commit("HEAD".into()),
            "[ab].md"
        ),
        "bracket\n"
    );
}
