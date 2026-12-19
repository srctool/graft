// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The diff parsers on the Kotlin app's recorded outputs (`tests/fixtures/git/files` and `patch`), the ids of
//! hunks and lines, word diff, and real git in a sandbox (staged, unstaged, commit, renames, CRLF, non-UTF-8).

// The word-diff tests compare against vectors of exactly one range, on purpose.
#![allow(clippy::single_range_in_vec_init)]

use std::path::PathBuf;

use graft_core::diff::{
    changed_files_command, parse_changed_files, parse_patch, patch_command, read_diff,
    word_changes, word_diff, ChangedFile, Diff, DiffId, DiffOptions, DiffTarget, FileDiff,
    FileStatus, LineKind,
};
use graft_core::git::CancelToken;
use graft_core::testing::Sandbox;

fn fixture(dir: &str, case: &str) -> Vec<u8> {
    let path: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "..",
        "..",
        "tests",
        "fixtures",
        "git",
        dir,
        &format!("{case}.bin"),
    ]
    .iter()
    .collect();
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn files(case: &str) -> Vec<ChangedFile> {
    parse_changed_files(&fixture("files", case)).unwrap()
}

fn diff(case: &str) -> Vec<FileDiff> {
    parse_patch(&fixture("patch", case), &files(case)).unwrap()
}

fn of<'a>(diff: &'a [FileDiff], path: &str) -> &'a FileDiff {
    diff.iter()
        .find(|d| d.file.path.display() == path)
        .unwrap_or_else(|| panic!("no file {path}"))
}

fn text(line: &graft_core::diff::DiffLine) -> String {
    line.display().into_owned()
}

// ---------------------------------------------------------- recorded files

#[test]
fn every_kind_of_change_is_listed_with_its_status_modes_and_counts() {
    let f = files("change");
    let paths: Vec<_> = f.iter().map(|c| c.path.display().into_owned()).collect();
    assert_eq!(
        paths,
        [
            "a.txt",
            "added.txt",
            "big.txt",
            "gone.txt",
            "lib/New.kt",
            "noeol.txt",
            "pic.bin",
            "run.sh",
            "sub"
        ]
    );
    let get = |p: &str| f.iter().find(|c| c.path.display() == p).unwrap();
    let a = get("a.txt");
    assert_eq!(
        (a.status, a.additions, a.deletions),
        (FileStatus::Modified, Some(2), Some(2))
    );
    assert_eq!(get("added.txt").status, FileStatus::Added);
    assert_eq!(get("gone.txt").status, FileStatus::Deleted);
    let renamed = get("lib/New.kt");
    assert_eq!(renamed.status, FileStatus::Renamed);
    assert_eq!(renamed.old_path, Some("lib/Old.kt".into()));
    assert_eq!(renamed.similarity, Some(95));
    assert_eq!((renamed.additions, renamed.deletions), (Some(1), Some(0)));
    let pic = get("pic.bin");
    assert!(pic.is_binary() && pic.additions.is_none());
    let run = get("run.sh");
    assert!(run.mode_changed());
    assert_eq!((run.old_mode, run.new_mode), (0o100644, 0o100755));
    assert_eq!((run.additions, run.deletions), (Some(0), Some(0)));
    assert!(get("sub").is_submodule());
    assert!(f
        .iter()
        .all(|c| c.path.display() == "run.sh" || !c.mode_changed()));
    // Object ids: none before an addition or after a deletion; the same blob on both sides of a mode change.
    assert_eq!(get("added.txt").old_object, None);
    assert_eq!(get("gone.txt").new_object, None);
    assert_eq!(run.old_object, run.new_object);
    assert!(run.old_object.is_some());
}

#[test]
fn a_root_commit_lists_every_file_as_added_the_gitlink_too() {
    let f = files("base");
    assert!(f.iter().all(|c| c.status == FileStatus::Added), "{f:?}");
    assert!(f.iter().any(|c| c.is_submodule()));
    let big = f.iter().find(|c| c.path.display() == "big.txt").unwrap();
    assert_eq!(big.additions, Some(10_000));
}

// ---------------------------------------------------------- recorded patch

#[test]
fn hunks_carry_numbered_lines_on_each_side() {
    let d = diff("change");
    let a = of(&d, "a.txt");
    assert_eq!(a.hunks.len(), 2);
    let first = &a.hunks[0];
    assert_eq!((first.old_start, first.old_count), (1, 5));
    let removed = first
        .lines
        .iter()
        .find(|l| l.kind == LineKind::Removed)
        .unwrap();
    let added = first
        .lines
        .iter()
        .find(|l| l.kind == LineKind::Added)
        .unwrap();
    assert_eq!(
        (text(removed), removed.old_number),
        ("line 2".to_owned(), Some(2))
    );
    assert_eq!(
        (text(added), added.new_number),
        ("LINE 2".to_owned(), Some(2))
    );
    assert_eq!(removed.new_number, None);
    assert_eq!(
        first.lines.iter().map(|l| l.old_number).collect::<Vec<_>>(),
        [Some(1), Some(2), None, Some(3), Some(4), Some(5)]
    );
    assert_eq!(
        first.lines.iter().map(|l| l.new_number).collect::<Vec<_>>(),
        [Some(1), None, Some(2), Some(3), Some(4), Some(5)]
    );
    let second_added = a.hunks[1]
        .lines
        .iter()
        .find(|l| l.kind == LineKind::Added)
        .unwrap();
    assert_eq!(text(second_added), "LINE 18");
    assert_eq!(a.hunks[1].section, "line 14");
}

#[test]
fn edits_deep_in_a_10000_line_file_are_two_hunks_with_the_right_numbers() {
    let d = diff("change");
    let big = of(&d, "big.txt");
    let added: Vec<_> = big
        .hunks
        .iter()
        .map(|h| {
            h.lines
                .iter()
                .find(|l| l.kind == LineKind::Added)
                .unwrap()
                .new_number
        })
        .collect();
    assert_eq!(added, [Some(5000), Some(9000)]);
    assert_eq!(big.hunks[0].old_start, 4997);
}

#[test]
fn a_lost_final_newline_is_marked_on_the_line_it_is_missing_from() {
    let d = diff("change");
    let lines = &of(&d, "noeol.txt").hunks[0].lines;
    let removed = lines.iter().find(|l| l.kind == LineKind::Removed).unwrap();
    let added = lines.iter().find(|l| l.kind == LineKind::Added).unwrap();
    assert!(!removed.no_newline_at_end);
    assert!(added.no_newline_at_end);
    assert_eq!(text(added), "end");
}

#[test]
fn binary_mode_only_and_gitlink_changes() {
    let d = diff("change");
    assert!(of(&d, "pic.bin").hunks.is_empty());
    assert!(of(&d, "run.sh").hunks.is_empty());
    let sub: Vec<_> = of(&d, "sub").hunks[0]
        .lines
        .iter()
        .map(|l| (l.kind, text(l)))
        .collect();
    assert_eq!(
        sub,
        [
            (
                LineKind::Removed,
                "Subproject commit 1111111111111111111111111111111111111111".to_owned()
            ),
            (
                LineKind::Added,
                "Subproject commit 2222222222222222222222222222222222222222".to_owned()
            ),
        ]
    );
}

#[test]
fn a_rename_with_an_edit_an_addition_and_a_deletion() {
    let d = diff("change");
    let renamed = &of(&d, "lib/New.kt").hunks[0].lines;
    let added = renamed.iter().find(|l| l.kind == LineKind::Added).unwrap();
    assert_eq!(text(added), "val y = 1");
    assert!(renamed
        .iter()
        .filter(|l| l.kind == LineKind::Context)
        .all(|l| text(l).starts_with("val x =")));
    assert!(of(&d, "added.txt").hunks[0]
        .lines
        .iter()
        .all(|l| l.kind == LineKind::Added));
    let gone: Vec<_> = of(&d, "gone.txt").hunks[0].lines.iter().map(text).collect();
    assert_eq!(gone, ["bye"]);
}

#[test]
fn a_latin1_path_and_content_keep_their_bytes_and_show_as_windows_1252() {
    let f = files("latin1");
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].path.as_bytes(), b"caf\xE9.txt");
    assert_eq!(f[0].path.display(), "café.txt");
    let d = parse_patch(&fixture("patch", "latin1"), &f).unwrap();
    let line = &d[0].hunks[0].lines[0];
    assert_eq!(line.text, b"caf\xE9 au lait");
    assert_eq!(text(line), "café au lait");
}

#[test]
fn a_patch_that_does_not_match_its_file_list_is_a_parse_error() {
    assert!(parse_patch(&fixture("patch", "change"), &files("base")).is_err());
    let whole = fixture("patch", "change");
    assert!(parse_patch(&whole[..whole.len() / 2], &files("change")).is_err());
    assert!(
        parse_changed_files(b":100644 100644 aa bb M\0").is_err(),
        "a file without its path and numstat"
    );
}

// ------------------------------------------------------------------- ids

fn ids(d: &[FileDiff]) -> Vec<(DiffId, Vec<Option<DiffId>>)> {
    d.iter()
        .flat_map(|f| f.hunks.iter())
        .map(|h| (h.id, h.lines.iter().map(|l| l.id).collect()))
        .collect()
}

#[test]
fn ids_are_the_same_on_every_read_and_distinct_within_the_diff() {
    let again = ids(&diff("change"));
    assert_eq!(again, ids(&diff("change")));
    let hunks: Vec<DiffId> = again.iter().map(|(h, _)| *h).collect();
    let mut unique = hunks.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), hunks.len(), "hunk ids are distinct");
    let line_ids: Vec<DiffId> = again
        .iter()
        .flat_map(|(_, l)| l.iter().flatten().copied())
        .collect();
    let mut unique = line_ids.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), line_ids.len(), "line ids are distinct");
    // Only changes can be selected.
    let d = diff("change");
    assert!(d
        .iter()
        .flat_map(|f| &f.hunks)
        .flat_map(|h| &h.lines)
        .all(|l| (l.kind == LineKind::Context) == l.id.is_none()));
}

#[test]
fn an_id_round_trips_through_its_hex_form() {
    let id = diff("change")[0].hunks[0].id;
    let hex = id.to_hex();
    assert_eq!(hex.len(), 16);
    assert_eq!(DiffId::from_hex(&hex), Some(id));
    assert_eq!(DiffId::from_hex("xyz"), None);
}

fn cancel() -> CancelToken {
    CancelToken::new()
}

fn lines_of(n: usize) -> String {
    (1..=n).map(|i| format!("line {i}\n")).collect()
}

#[test]
fn a_hunk_keeps_its_id_when_context_or_another_hunk_changes() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("ids");
    repo.commit("init", |t| t.file("a.txt", lines_of(40)));
    let edit = |first: bool, second: bool| {
        let mut text = lines_of(40);
        if first {
            text = text.replace("line 3\n", "LINE 3\n");
        }
        if second {
            text = text.replace("line 30\n", "LINE 30\n");
        }
        std::fs::write(repo.path().join("a.txt"), text).unwrap();
    };
    let read = |context| {
        read_diff(
            sandbox.runner(),
            repo.path(),
            &DiffTarget::Unstaged,
            DiffOptions {
                context_lines: context,
                ..DiffOptions::default()
            },
            &[],
            &cancel(),
        )
        .unwrap()
    };
    edit(false, true);
    let alone = read(3);
    assert_eq!(alone.files[0].hunks.len(), 1);
    let second_alone = alone.files[0].hunks[0].clone();

    edit(true, true);
    let both = read(3);
    assert_eq!(both.files[0].hunks.len(), 2);
    let second_of_two = &both.files[0].hunks[1];
    assert_ne!(second_alone.old_start, 0);
    assert_eq!(
        second_of_two.id, second_alone.id,
        "an earlier hunk appearing does not change this one's id"
    );
    assert_eq!(
        second_of_two.lines.iter().map(|l| l.id).collect::<Vec<_>>(),
        second_alone.lines.iter().map(|l| l.id).collect::<Vec<_>>()
    );
    // Different context, same change.
    let tight = read(0);
    assert_eq!(tight.files[0].hunks[1].id, second_of_two.id);
    assert_eq!(
        ids(&read(3).files),
        ids(&both.files),
        "a re-run gives the same ids"
    );
}

#[test]
fn identical_hunks_in_one_file_get_different_ids() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("twins");
    let base: String = (0..30)
        .map(|i| {
            if i == 5 || i == 25 {
                "x\n".to_owned()
            } else {
                format!("keep {i}\n")
            }
        })
        .collect();
    repo.commit("init", |t| t.file("t.txt", &base));
    std::fs::write(repo.path().join("t.txt"), base.replace("x\n", "y\n")).unwrap();
    let d = read_diff(
        sandbox.runner(),
        repo.path(),
        &DiffTarget::Unstaged,
        DiffOptions::default(),
        &[],
        &cancel(),
    )
    .unwrap();
    let hunks = &d.files[0].hunks;
    assert_eq!(hunks.len(), 2);
    assert_ne!(hunks[0].id, hunks[1].id);
    assert_ne!(hunks[0].lines[3].id, hunks[1].lines[3].id);
}

// ------------------------------------------------------------- real git

#[test]
fn real_git_staged_unstaged_and_commit_targets() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("targets");
    repo.commit("init", |t| {
        t.file("a.txt", "one\ntwo\nthree\n");
        t.file("old name.txt", "same\ncontent\nhere\nfor\nrename\n");
    });
    repo.commit("second", |t| {
        t.file("a.txt", "one\nTWO\nthree\n");
        t.rename("old name.txt", "new name.txt");
    });
    let run = |target: &DiffTarget| -> Diff {
        read_diff(
            sandbox.runner(),
            repo.path(),
            target,
            DiffOptions::default(),
            &[],
            &cancel(),
        )
        .unwrap()
    };

    let commit = run(&DiffTarget::Commit(
        repo.git(&["rev-parse", "HEAD"]).trim().to_owned(),
    ));
    assert_eq!(commit.files.len(), 2);
    let a = of(&commit.files, "a.txt");
    assert_eq!(a.hunks.len(), 1);
    let renamed = of(&commit.files, "new name.txt");
    assert_eq!(renamed.file.status, FileStatus::Renamed);
    assert_eq!(renamed.file.similarity, Some(100));
    assert!(renamed.hunks.is_empty(), "a pure rename has no hunks");

    let root = run(&DiffTarget::Commit(
        repo.git(&["rev-parse", "HEAD~1"]).trim().to_owned(),
    ));
    assert!(root
        .files
        .iter()
        .all(|f| f.file.status == FileStatus::Added));

    let between = run(&DiffTarget::Between {
        from: "HEAD~1".into(),
        to: "HEAD".into(),
    });
    assert_eq!(between, commit);

    std::fs::write(repo.path().join("a.txt"), "one\nTWO\nthree\nfour\n").unwrap();
    assert_eq!(run(&DiffTarget::Staged).files.len(), 0);
    let unstaged = run(&DiffTarget::Unstaged);
    assert_eq!(unstaged.files.len(), 1);
    let added = unstaged.files[0].hunks[0]
        .lines
        .iter()
        .find(|l| l.kind == LineKind::Added)
        .unwrap();
    assert_eq!(text(added), "four");
    repo.git(&["add", "a.txt"]);
    assert_eq!(run(&DiffTarget::Unstaged).files.len(), 0);
    assert_eq!(run(&DiffTarget::Staged).files.len(), 1);
}

#[test]
fn real_git_staged_diff_before_the_first_commit() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("unborn");
    std::fs::write(repo.path().join("first.txt"), "hello\n").unwrap();
    repo.git(&["add", "first.txt"]);
    let d = read_diff(
        sandbox.runner(),
        repo.path(),
        &DiffTarget::Staged,
        DiffOptions::default(),
        &[],
        &cancel(),
    )
    .unwrap();
    assert_eq!(d.files.len(), 1);
    assert_eq!(d.files[0].file.status, FileStatus::Added);
}

#[test]
fn crlf_line_endings_and_a_missing_final_newline_survive_in_the_bytes() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("crlf");
    repo.commit("init", |t| t.file("w.txt", b"a\r\nb\r\nc\r\n".as_slice()));
    std::fs::write(repo.path().join("w.txt"), b"a\r\nB\r\nc").unwrap();
    let d = read_diff(
        sandbox.runner(),
        repo.path(),
        &DiffTarget::Unstaged,
        DiffOptions::default(),
        &[],
        &cancel(),
    )
    .unwrap();
    let lines = &d.files[0].hunks[0].lines;
    let texts: Vec<&[u8]> = lines.iter().map(|l| l.text.as_slice()).collect();
    assert_eq!(texts, [&b"a\r"[..], b"b\r", b"c\r", b"B\r", b"c"]);
    assert!(lines.last().unwrap().no_newline_at_end);
}

#[test]
fn ignoring_whitespace_and_context_options_reach_git() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("opts");
    repo.commit("init", |t| t.file("s.txt", lines_of(20)));
    let spaced = lines_of(20).replace("line 10\n", "line  10\n");
    std::fs::write(repo.path().join("s.txt"), spaced).unwrap();
    let with = |options| {
        read_diff(
            sandbox.runner(),
            repo.path(),
            &DiffTarget::Unstaged,
            options,
            &[],
            &cancel(),
        )
        .unwrap()
    };
    assert_eq!(with(DiffOptions::default()).files.len(), 1);
    let ignoring = with(DiffOptions {
        ignore_whitespace: true,
        ..DiffOptions::default()
    });
    assert!(ignoring.files.is_empty(), "{ignoring:?}");
    let tight = with(DiffOptions {
        context_lines: 0,
        ..DiffOptions::default()
    });
    assert_eq!(tight.files[0].hunks[0].lines.len(), 2);
}

#[test]
fn paths_limit_the_diff_and_a_dash_name_is_not_an_option() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("paths");
    repo.commit("init", |t| {
        t.file("-dash.txt", "1\n");
        t.file("other.txt", "1\n");
    });
    std::fs::write(repo.path().join("-dash.txt"), "2\n").unwrap();
    std::fs::write(repo.path().join("other.txt"), "2\n").unwrap();
    let d = read_diff(
        sandbox.runner(),
        repo.path(),
        &DiffTarget::Unstaged,
        DiffOptions::default(),
        &["-dash.txt".into()],
        &cancel(),
    )
    .unwrap();
    assert_eq!(d.files.len(), 1);
    assert_eq!(d.files[0].file.path, "-dash.txt".into());
}

#[cfg(unix)]
#[test]
fn real_git_a_non_utf8_path_is_listed_and_matched_to_its_patch() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("raw");
    repo.commit("init", |t| t.file("plain.txt", "p\n"));
    repo.commit("latin1", |t| t.raw_file(b"caf\xe9.txt", b"c\n"));
    let d = read_diff(
        sandbox.runner(),
        repo.path(),
        &DiffTarget::Commit(repo.git(&["rev-parse", "HEAD"]).trim().to_owned()),
        DiffOptions::default(),
        &[],
        &cancel(),
    )
    .unwrap();
    assert_eq!(d.files[0].file.path.as_bytes(), b"caf\xe9.txt");
    assert_eq!(d.files[0].hunks[0].lines[0].text, b"c");
    // The same path as an argument selects it again.
    let only = read_diff(
        sandbox.runner(),
        repo.path(),
        &DiffTarget::Commit(repo.git(&["rev-parse", "HEAD"]).trim().to_owned()),
        DiffOptions::default(),
        &[d.files[0].file.path.clone()],
        &cancel(),
    )
    .unwrap();
    assert_eq!(only, d);
}

#[test]
fn the_commands_are_reads_with_the_fixed_flags() {
    let patch = patch_command(&DiffTarget::Staged, DiffOptions::default(), &[]);
    let args: Vec<String> = patch
        .args()
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(args[0], "diff");
    for flag in [
        "--cached",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--unified=3",
        "-M",
        "--src-prefix=a/",
    ] {
        assert!(args.iter().any(|a| a == flag), "{flag} in {args:?}");
    }
    assert_eq!(patch.access(), graft_core::git::Access::Read);
    let list = changed_files_command(
        &DiffTarget::Commit("abc".into()),
        DiffOptions::default(),
        &[],
    );
    let args: Vec<String> = list
        .args()
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(&args[..3], ["diff-tree", "-r", "--no-commit-id"]);
    assert!(args.contains(&"--root".to_owned()) && args.contains(&"-z".to_owned()));
}

// ------------------------------------------------------------- word diff

fn marked(text: &str, ranges: &[std::ops::Range<usize>]) -> Vec<String> {
    ranges.iter().map(|r| text[r.clone()].to_owned()).collect()
}

#[test]
fn word_diff_marks_the_words_that_changed() {
    let old = "let total = price * count;";
    let new = "let total = price * quantity + tax;";
    let (removed, added) = word_diff(old, new);
    assert_eq!(marked(old, &removed), ["count"]);
    assert_eq!(marked(new, &added), ["quantity + tax"]);
}

#[test]
fn word_diff_of_equal_empty_and_unrelated_text() {
    assert_eq!(word_diff("same", "same"), (vec![], vec![]));
    assert_eq!(word_diff("", "new"), (vec![], vec![0..3]));
    assert_eq!(word_diff("old", ""), (vec![0..3], vec![]));
    let (r, a) = word_diff("abc", "xyz");
    assert_eq!((r, a), (vec![0..3], vec![0..3]));
}

#[test]
fn word_diff_keeps_unicode_on_character_boundaries() {
    let old = "naïve café";
    let new = "naïve thé";
    let (removed, added) = word_diff(old, new);
    assert_eq!(marked(old, &removed), ["café"]);
    assert_eq!(marked(new, &added), ["thé"]);
}

#[test]
fn word_diff_of_huge_lines_falls_back_to_the_whole_line() {
    let old = "a ".repeat(3000);
    let new = "b ".repeat(3000);
    let (removed, added) = word_diff(&old, &new);
    assert_eq!((removed, added), (vec![0..old.len()], vec![0..new.len()]));
}

#[test]
fn word_changes_pair_removed_and_added_lines_of_a_hunk() {
    let d = diff("change");
    let a = of(&d, "a.txt");
    let changes = word_changes(&a.hunks[0]);
    assert_eq!(changes.len(), 2);
    let removed = &a.hunks[0].lines[changes[0].line];
    let added = &a.hunks[0].lines[changes[1].line];
    assert_eq!(removed.kind, LineKind::Removed);
    assert_eq!(added.kind, LineKind::Added);
    let r = text(removed);
    assert_eq!(marked(&r, &changes[0].ranges), ["line"]);
    assert_eq!(marked(&text(added), &changes[1].ranges), ["LINE"]);
    // An all-added file has nothing to pair.
    assert!(word_changes(&of(&d, "added.txt").hunks[0]).is_empty());
    // A non-UTF-8 pair is left whole.
    let latin = parse_patch(&fixture("patch", "latin1"), &files("latin1")).unwrap();
    assert!(word_changes(&latin[0].hunks[0]).is_empty());
}

// ----------------------------------------------------------- Git versions

/// What Git 2.38.0 prints for `diff -z --no-abbrev --raw --numstat -M -w` when `s.txt` changed only in
/// whitespace and `k.txt` gained a line (recorded with a 2.38.0 build): `s.txt` is in `--raw` but not in
/// `--numstat`, and the patch has no section for it. Newer Git leaves it out of all three.
const RAW_2_38_WHITESPACE_ONLY: &[u8] = b":100644 100644 2fa992c0b8b5c6acd2bdd4fa31de29d29799bdd5 0000000000000000000000000000000000000000 M\0k.txt\0\
:100644 100644 c4352f8b46de5cdb88d0cc96958316db42dd2398 0000000000000000000000000000000000000000 M\0s.txt\0\
1\t0\tk.txt\0";

#[test]
fn a_file_in_raw_but_not_in_numstat_has_no_changes_and_is_left_out() {
    let files = parse_changed_files(RAW_2_38_WHITESPACE_ONLY).unwrap();
    let paths: Vec<_> = files
        .iter()
        .map(|f| f.path.display().into_owned())
        .collect();
    assert_eq!(paths, ["k.txt"]);
    assert_eq!((files[0].additions, files[0].deletions), (Some(1), Some(0)));
    // The patch has one section, for k.txt, and now matches the list.
    let patch = b"diff --git a/k.txt b/k.txt\nindex 2fa992c..5975685 100644\n--- a/k.txt\n+++ b/k.txt\n@@ -1 +1,2 @@\n keep\n+changed\n";
    assert_eq!(parse_patch(patch, &files).unwrap()[0].hunks.len(), 1);
}

#[test]
fn numstat_records_are_matched_to_files_by_path_not_by_position() {
    // The first raw file has no numstat; the second one's record must not be taken for it.
    let bytes = b":100644 100644 aaaaaaa bbbbbbb M\0first.txt\0:100644 100644 ccccccc ddddddd M\0second.txt\0\
4\t5\tsecond.txt\0";
    let files = parse_changed_files(bytes).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "second.txt".into());
    assert_eq!((files[0].additions, files[0].deletions), (Some(4), Some(5)));
}

#[test]
fn a_rename_is_matched_to_its_numstat_by_its_new_path() {
    let bytes = b":100644 100644 aaaaaaa bbbbbbb R095\0old.kt\0new.kt\0:100644 100644 ccccccc ddddddd M\0z.txt\0\
1\t0\t\0old.kt\0new.kt\0\
2\t2\tz.txt\0";
    let files = parse_changed_files(bytes).unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].old_path, Some("old.kt".into()));
    assert_eq!((files[0].additions, files[1].additions), (Some(1), Some(2)));
}
