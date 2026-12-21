// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Staging and unstaging hunks and single lines against real git in a sandbox: what lands in the index, what
//! stays unstaged, and that line endings and a missing final newline come through unchanged.

use graft_core::diff::{read_diff, DiffId, DiffOptions, DiffTarget, FileDiff, LineKind};
use graft_core::git::CancelToken;
use graft_core::stage::{apply_selection, build_patch, Direction, Selection, StageError};
use graft_core::testing::{Repo, Sandbox};

fn lines_of(n: usize) -> String {
    (1..=n).map(|i| format!("line {i}\n")).collect()
}

fn read(sandbox: &Sandbox, repo: &Repo, target: DiffTarget, context: u32) -> Vec<FileDiff> {
    read_diff(
        sandbox.runner(),
        repo.path(),
        &target,
        DiffOptions {
            context_lines: context,
            ..DiffOptions::default()
        },
        &[],
        &CancelToken::new(),
    )
    .unwrap()
    .files
}

fn unstaged(sandbox: &Sandbox, repo: &Repo) -> Vec<FileDiff> {
    read(sandbox, repo, DiffTarget::Unstaged, 3)
}

fn staged(sandbox: &Sandbox, repo: &Repo) -> Vec<FileDiff> {
    read(sandbox, repo, DiffTarget::Staged, 3)
}

fn apply(
    sandbox: &Sandbox,
    repo: &Repo,
    file: &FileDiff,
    selection: &Selection,
    direction: Direction,
) -> Result<bool, StageError> {
    apply_selection(
        sandbox.runner(),
        repo.path(),
        file,
        selection,
        direction,
        &CancelToken::new(),
    )
}

fn index(repo: &Repo, path: &str) -> Vec<u8> {
    repo.git_bytes(&["show", &format!(":{path}")])
}

fn write(repo: &Repo, path: &str, content: impl AsRef<[u8]>) {
    std::fs::write(repo.path().join(path), content).unwrap();
}

fn line_id(file: &FileDiff, hunk: usize, kind: LineKind, text: &str) -> DiffId {
    file.hunks[hunk]
        .lines
        .iter()
        .find(|l| l.kind == kind && l.text == text.as_bytes())
        .and_then(|l| l.id)
        .unwrap_or_else(|| panic!("no {kind:?} line {text:?} in hunk {hunk}"))
}

/// Two edits far apart in a 40-line file: hunk 0 replaces line 3, hunk 1 replaces line 30.
fn two_hunks<'a>(sandbox: &'a Sandbox, name: &str) -> Repo<'a> {
    let repo = sandbox.repo(name);
    repo.commit("init", |t| t.file("a.txt", lines_of(40)));
    write(
        &repo,
        "a.txt",
        lines_of(40)
            .replace("line 3\n", "LINE 3\n")
            .replace("line 30\n", "LINE 30\n"),
    );
    repo
}

#[test]
fn staging_one_hunk_leaves_the_other_unstaged() {
    let sandbox = Sandbox::new();
    let repo = two_hunks(&sandbox, "hunk");
    let diff = unstaged(&sandbox, &repo);
    let file = &diff[0];
    assert_eq!(file.hunks.len(), 2);

    let applied = apply(
        &sandbox,
        &repo,
        file,
        &Selection::hunks([file.hunks[1].id]),
        Direction::Stage,
    )
    .unwrap();
    assert!(applied);

    let expected = lines_of(40).replace("line 30\n", "LINE 30\n");
    assert_eq!(index(&repo, "a.txt"), expected.as_bytes());
    // Only the first hunk is still unstaged, with the same id as before.
    let rest = unstaged(&sandbox, &repo);
    assert_eq!(rest[0].hunks.len(), 1);
    assert_eq!(rest[0].hunks[0].id, file.hunks[0].id);
    // And the working file was not touched.
    assert_eq!(
        std::fs::read(repo.path().join("a.txt")).unwrap(),
        lines_of(40)
            .replace("line 3\n", "LINE 3\n")
            .replace("line 30\n", "LINE 30\n")
            .as_bytes()
    );
}

#[test]
fn staging_the_first_hunk_after_the_second_uses_the_right_numbers() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("shift");
    repo.commit("init", |t| t.file("a.txt", lines_of(40)));
    // Hunk 0 adds three lines, hunk 1 removes two: the second hunk's new side is numbered after the first's.
    write(
        &repo,
        "a.txt",
        lines_of(40)
            .replace("line 3\n", "line 3\nx\ny\nz\n")
            .replace("line 30\nline 31\n", ""),
    );
    let diff = unstaged(&sandbox, &repo);
    let file = &diff[0];
    assert_eq!(file.hunks.len(), 2);
    let both = Selection::hunks([file.hunks[0].id, file.hunks[1].id]);
    apply(&sandbox, &repo, file, &both, Direction::Stage).unwrap();
    assert!(unstaged(&sandbox, &repo).is_empty());
}

#[test]
fn staging_one_line_stages_only_that_line() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("line");
    repo.commit("init", |t| t.file("a.txt", "one\ntwo\nthree\nfour\n"));
    // Three lines replaced by three others in one hunk.
    write(&repo, "a.txt", "one\nTWO\nTHREE\nFOUR\n");
    let diff = unstaged(&sandbox, &repo);
    let file = &diff[0];
    assert_eq!(file.hunks.len(), 1);

    // Stage only the added "TWO": the removed lines stay in the index, so it holds both.
    let id = line_id(file, 0, LineKind::Added, "TWO");
    apply(
        &sandbox,
        &repo,
        file,
        &Selection::lines([id]),
        Direction::Stage,
    )
    .unwrap();
    assert_eq!(index(&repo, "a.txt"), b"one\ntwo\nthree\nfour\nTWO\n");
    // The rest is still unstaged: the diff now removes the three old lines' duplicates and adds two.
    let rest = unstaged(&sandbox, &repo);
    let adds: Vec<_> = rest[0].hunks[0]
        .lines
        .iter()
        .filter(|l| l.kind == LineKind::Added)
        .map(|l| l.display().into_owned())
        .collect();
    assert_eq!(adds, ["THREE", "FOUR"]);
}

#[test]
fn staging_one_removed_line_stages_only_that_removal() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("removal");
    repo.commit("init", |t| t.file("a.txt", "one\ntwo\nthree\nfour\n"));
    write(&repo, "a.txt", "one\nfour\n");
    let diff = unstaged(&sandbox, &repo);
    let file = &diff[0];
    let id = line_id(file, 0, LineKind::Removed, "three");
    apply(
        &sandbox,
        &repo,
        file,
        &Selection::lines([id]),
        Direction::Stage,
    )
    .unwrap();
    assert_eq!(index(&repo, "a.txt"), b"one\ntwo\nfour\n");
}

#[test]
fn one_hunk_and_one_line_together_leave_the_rest_unstaged() {
    // The milestone's check: a hunk from one place and a single line from another.
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("both");
    repo.commit("init", |t| t.file("a.txt", lines_of(60)));
    write(
        &repo,
        "a.txt",
        lines_of(60)
            .replace("line 3\n", "LINE 3\n")
            .replace("line 30\n", "line 30\nextra a\nextra b\n")
            .replace("line 55\n", "LINE 55\n"),
    );
    let diff = unstaged(&sandbox, &repo);
    let file = &diff[0];
    assert_eq!(file.hunks.len(), 3);
    let selection = Selection {
        hunks: [file.hunks[0].id].into(),
        lines: [line_id(file, 1, LineKind::Added, "extra b")].into(),
    };
    apply(&sandbox, &repo, file, &selection, Direction::Stage).unwrap();

    let expected = lines_of(60)
        .replace("line 3\n", "LINE 3\n")
        .replace("line 30\n", "line 30\nextra b\n");
    assert_eq!(index(&repo, "a.txt"), expected.as_bytes());
    let rest = unstaged(&sandbox, &repo);
    let kinds: Vec<_> = rest[0]
        .hunks
        .iter()
        .flat_map(|h| h.lines.iter())
        .filter(|l| l.kind != LineKind::Context)
        .map(|l| (l.kind, l.display().into_owned()))
        .collect();
    assert_eq!(
        kinds,
        [
            (LineKind::Added, "extra a".to_owned()),
            (LineKind::Removed, "line 55".to_owned()),
            (LineKind::Added, "LINE 55".to_owned()),
        ]
    );
}

#[test]
fn staging_every_line_one_by_one_ends_with_the_index_equal_to_the_file() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("walk");
    repo.commit("init", |t| t.file("a.txt", "a\nb\nc\nd\ne\n"));
    write(&repo, "a.txt", "a\nB\nc\nD\nE\nF\n");
    loop {
        let diff = unstaged(&sandbox, &repo);
        let Some(file) = diff.first() else { break };
        let first = file.hunks[0]
            .lines
            .iter()
            .find_map(|l| l.id)
            .expect("a change");
        apply(
            &sandbox,
            &repo,
            file,
            &Selection::lines([first]),
            Direction::Stage,
        )
        .unwrap();
    }
    assert_eq!(index(&repo, "a.txt"), b"a\nB\nc\nD\nE\nF\n");
}

#[test]
fn unstaging_one_hunk_and_one_line() {
    let sandbox = Sandbox::new();
    let repo = two_hunks(&sandbox, "unstage");
    repo.git(&["add", "a.txt"]);
    let diff = staged(&sandbox, &repo);
    let file = &diff[0];
    assert_eq!(file.hunks.len(), 2);

    // Unstage the second hunk.
    apply(
        &sandbox,
        &repo,
        file,
        &Selection::hunks([file.hunks[1].id]),
        Direction::Unstage,
    )
    .unwrap();
    assert_eq!(
        index(&repo, "a.txt"),
        lines_of(40).replace("line 3\n", "LINE 3\n").as_bytes()
    );

    // Unstage only the added "LINE 3" of the first: the removal of "line 3" stays staged.
    let diff = staged(&sandbox, &repo);
    let file = &diff[0];
    let id = line_id(file, 0, LineKind::Added, "LINE 3");
    apply(
        &sandbox,
        &repo,
        file,
        &Selection::lines([id]),
        Direction::Unstage,
    )
    .unwrap();
    assert_eq!(
        index(&repo, "a.txt"),
        lines_of(40).replace("line 3\n", "").as_bytes()
    );
}

#[test]
fn unstaging_one_removed_line_puts_it_back_in_the_index() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("unstage-removed");
    repo.commit("init", |t| t.file("a.txt", "one\ntwo\nthree\n"));
    write(&repo, "a.txt", "one\n");
    repo.git(&["add", "a.txt"]);
    let diff = staged(&sandbox, &repo);
    let file = &diff[0];
    let id = line_id(file, 0, LineKind::Removed, "two");
    apply(
        &sandbox,
        &repo,
        file,
        &Selection::lines([id]),
        Direction::Unstage,
    )
    .unwrap();
    assert_eq!(index(&repo, "a.txt"), b"one\ntwo\n");
}

#[test]
fn crlf_line_endings_are_kept_byte_for_byte() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("crlf");
    repo.git(&["config", "core.autocrlf", "false"]);
    repo.commit("init", |t| t.file("a.txt", "one\r\ntwo\r\nthree\r\n"));
    write(&repo, "a.txt", "one\r\nTWO\r\nthree\r\nfour\r\n");
    let diff = unstaged(&sandbox, &repo);
    let file = &diff[0];
    let id = line_id(file, 0, LineKind::Added, "four\r");
    apply(
        &sandbox,
        &repo,
        file,
        &Selection::lines([id]),
        Direction::Stage,
    )
    .unwrap();
    assert_eq!(index(&repo, "a.txt"), b"one\r\ntwo\r\nthree\r\nfour\r\n");
    // The whole hunk of a CRLF file too.
    let diff = unstaged(&sandbox, &repo);
    let file = &diff[0];
    apply(
        &sandbox,
        &repo,
        file,
        &Selection::hunks([file.hunks[0].id]),
        Direction::Stage,
    )
    .unwrap();
    assert_eq!(index(&repo, "a.txt"), b"one\r\nTWO\r\nthree\r\nfour\r\n");
    assert!(unstaged(&sandbox, &repo).is_empty());
}

#[test]
fn a_lost_final_newline_is_kept_and_a_gained_one_too() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("eof");
    repo.commit("init", |t| t.file("a.txt", "one\ntwo\n"));

    // The newline is lost: the last line is removed and added again, now without it.
    write(&repo, "a.txt", "one\ntwo");
    let diff = unstaged(&sandbox, &repo);
    let file = &diff[0];
    apply(
        &sandbox,
        &repo,
        file,
        &Selection::hunks([file.hunks[0].id]),
        Direction::Stage,
    )
    .unwrap();
    assert_eq!(index(&repo, "a.txt"), b"one\ntwo");
    assert!(unstaged(&sandbox, &repo).is_empty());

    // Only the added line selected: the old "two\n" stays, then "two" without its newline follows.
    repo.git(&["reset", "--quiet", "--hard"]);
    write(&repo, "a.txt", "one\ntwo");
    let diff = unstaged(&sandbox, &repo);
    let file = &diff[0];
    let id = line_id(file, 0, LineKind::Added, "two");
    apply(
        &sandbox,
        &repo,
        file,
        &Selection::lines([id]),
        Direction::Stage,
    )
    .unwrap();
    assert_eq!(index(&repo, "a.txt"), b"one\ntwo\ntwo");

    // The newline is gained.
    repo.git(&["reset", "--quiet", "--hard"]);
    repo.commit("no newline", |t| t.file("b.txt", "x\ny"));
    write(&repo, "b.txt", "x\ny\n");
    let diff = unstaged(&sandbox, &repo);
    let file = &diff[0];
    apply(
        &sandbox,
        &repo,
        file,
        &Selection::hunks([file.hunks[0].id]),
        Direction::Stage,
    )
    .unwrap();
    assert_eq!(index(&repo, "b.txt"), b"x\ny\n");
}

#[test]
fn a_selection_that_would_leave_a_newline_missing_mid_file_is_refused() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("eof-refused");
    repo.commit("init", |t| t.file("a.txt", "one\ntwo"));
    write(&repo, "a.txt", "one\ntwo\n");
    let diff = unstaged(&sandbox, &repo);
    let file = &diff[0];
    // Only the added "two\n": the old "two" (no newline) would have to stay above it.
    let id = line_id(file, 0, LineKind::Added, "two");
    let result = apply(
        &sandbox,
        &repo,
        file,
        &Selection::lines([id]),
        Direction::Stage,
    );
    assert!(
        matches!(result, Err(StageError::MissingNewline)),
        "{result:?}"
    );
    assert_eq!(index(&repo, "a.txt"), b"one\ntwo");
}

#[test]
fn a_zero_context_diff_stages_with_the_same_result() {
    let sandbox = Sandbox::new();
    let repo = two_hunks(&sandbox, "zero");
    let diff = read(&sandbox, &repo, DiffTarget::Unstaged, 0);
    let file = &diff[0];
    assert_eq!(file.hunks.len(), 2);
    apply(
        &sandbox,
        &repo,
        file,
        &Selection::hunks([file.hunks[1].id]),
        Direction::Stage,
    )
    .unwrap();
    assert_eq!(
        index(&repo, "a.txt"),
        lines_of(40).replace("line 30\n", "LINE 30\n").as_bytes()
    );
}

// Windows does not allow a quote in a file name.
#[cfg(unix)]
#[test]
fn a_path_with_a_space_and_a_quote_is_quoted_in_the_patch_header() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("quoted");
    let name = "my \"odd\" file.txt";
    repo.commit("init", |t| t.file(name, "a\nb\nc\n"));
    write(&repo, name, "a\nB\nc\nd\n");
    let diff = unstaged(&sandbox, &repo);
    let file = &diff[0];
    let id = line_id(file, 0, LineKind::Added, "d");
    apply(
        &sandbox,
        &repo,
        file,
        &Selection::lines([id]),
        Direction::Stage,
    )
    .unwrap();
    assert_eq!(index(&repo, name), b"a\nb\nc\nd\n");
}

/// macOS refuses non-UTF-8 file names, so the file exists only in git: the commit that added the edit is
/// taken back out of the index with the reverse patch (`git apply --cached -R` never reads the working tree).
#[cfg(unix)]
#[test]
fn a_non_utf8_path_is_written_as_escaped_bytes_in_the_patch_header() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("raw");
    repo.commit("init", |t| t.raw_file(b"caf\xe9.txt", b"a\nb\nc\n"));
    repo.commit("edit", |t| t.raw_file(b"caf\xe9.txt", b"a\nB\nc\nd\n"));
    let head = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
    let diff = read(&sandbox, &repo, DiffTarget::Commit(head), 3);
    let file = &diff[0];
    let id = line_id(file, 0, LineKind::Added, "d");
    let (patch, _) = build_patch(file, &Selection::lines([id]), Direction::Unstage)
        .unwrap()
        .unwrap();
    let header = String::from_utf8_lossy(&patch);
    assert!(header.contains("--- \"a/caf\\351.txt\""), "{header}");

    apply(
        &sandbox,
        &repo,
        file,
        &Selection::lines([id]),
        Direction::Unstage,
    )
    .unwrap();
    let blob = repo.git_bytes(&["ls-files", "-s", "-z"]);
    let sha = String::from_utf8_lossy(&blob[7..47]).into_owned();
    assert_eq!(repo.git_bytes(&["cat-file", "blob", &sha]), b"a\nB\nc\n");
}

#[test]
fn an_unknown_id_and_an_unsupported_file_are_errors() {
    let sandbox = Sandbox::new();
    let repo = two_hunks(&sandbox, "errors");
    let diff = unstaged(&sandbox, &repo);
    let file = &diff[0];
    let unknown = DiffId(1);
    let result = build_patch(file, &Selection::hunks([unknown]), Direction::Stage);
    assert!(matches!(result, Err(StageError::UnknownId(id)) if id == unknown));

    // A stale selection: the file changed after the ids were read, so its hunk is gone.
    let old_id = file.hunks[1].id;
    write(&repo, "a.txt", lines_of(40).replace("line 3\n", "LINE 3\n"));
    let fresh = unstaged(&sandbox, &repo);
    let result = apply(
        &sandbox,
        &repo,
        &fresh[0],
        &Selection::hunks([old_id]),
        Direction::Stage,
    );
    assert!(matches!(result, Err(StageError::UnknownId(_))));

    // An added file (intent to add) is staged whole, by path, not in parts.
    write(&repo, "new.txt", "x\ny\n");
    repo.git(&["add", "--intent-to-add", "new.txt"]);
    let diff = unstaged(&sandbox, &repo);
    let added = diff
        .iter()
        .find(|f| f.file.path == "new.txt".into())
        .unwrap();
    let id = added.hunks[0].id;
    let result = build_patch(added, &Selection::hunks([id]), Direction::Stage);
    assert!(matches!(result, Err(StageError::Unsupported)));
}

#[test]
fn an_empty_selection_applies_nothing() {
    let sandbox = Sandbox::new();
    let repo = two_hunks(&sandbox, "empty");
    let diff = unstaged(&sandbox, &repo);
    let applied = apply(
        &sandbox,
        &repo,
        &diff[0],
        &Selection::default(),
        Direction::Stage,
    )
    .unwrap();
    assert!(!applied);
    assert_eq!(index(&repo, "a.txt"), lines_of(40).as_bytes());
}

#[test]
fn identical_hunks_are_staged_one_at_a_time() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("twins");
    let base = format!(
        "{}x\n{}x\n{}",
        "k\n".repeat(10),
        "k\n".repeat(10),
        "k\n".repeat(10)
    );
    repo.commit("init", |t| t.file("t.txt", &base));
    write(&repo, "t.txt", base.replace("x\n", "y\n"));
    let diff = unstaged(&sandbox, &repo);
    let file = &diff[0];
    assert_eq!(file.hunks.len(), 2);
    apply(
        &sandbox,
        &repo,
        file,
        &Selection::hunks([file.hunks[1].id]),
        Direction::Stage,
    )
    .unwrap();
    let staged_text = String::from_utf8(index(&repo, "t.txt")).unwrap();
    assert_eq!(staged_text.matches("y\n").count(), 1);
    assert!(staged_text.contains("x\n"));
    assert!(staged_text.rfind("y\n") > staged_text.find("x\n"));
}
