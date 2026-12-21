// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The `status` parser on records written by hand, on the Kotlin app's recorded outputs
//! (`tests/fixtures/git/status` and `worktree`), and on real git in a sandbox, including submodules.

use std::path::PathBuf;

use graft_core::git::CancelToken;
use graft_core::status::{
    parse_status, read_status, ChangeEntry, ChangeKind, ConflictKind, Head, Status, StatusOptions,
    SubmoduleChange, Upstream,
};
use graft_core::testing::Sandbox;

const H: &str = "1111111111111111111111111111111111111111";
const I: &str = "2222222222222222222222222222222222222222";

fn records(lines: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    for line in lines {
        out.extend_from_slice(line.as_bytes());
        out.push(0);
    }
    out
}

fn parse(lines: &[&str]) -> Vec<ChangeEntry> {
    parse_status(&records(lines)).unwrap().entries
}

fn ordinary(xy: &str, path: &str) -> String {
    ordinary_with(xy, path, "N...", "100644 100644 100644")
}

fn ordinary_with(xy: &str, path: &str, sub: &str, modes: &str) -> String {
    format!("1 {xy} {sub} {modes} {H} {I} {path}")
}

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

fn path_texts(entries: &[ChangeEntry]) -> Vec<String> {
    entries
        .iter()
        .map(|e| e.path.display().into_owned())
        .collect()
}

// ------------------------------------------------------------ hand-written

#[test]
fn an_ordinary_entry_has_an_index_side_and_a_worktree_side() {
    let entries = parse(&[
        &ordinary("M.", "staged.txt"),
        &ordinary(".M", "unstaged.txt"),
        &ordinary("MM", "both.txt"),
    ]);
    let sides: Vec<_> = entries.iter().map(|e| (e.index, e.worktree)).collect();
    let m = Some(ChangeKind::Modified);
    assert_eq!(sides, vec![(m, None), (None, m), (m, m)]);
    assert_eq!(
        path_texts(&entries),
        ["staged.txt", "unstaged.txt", "both.txt"]
    );
}

#[test]
fn every_status_letter_is_read() {
    for (letter, kind) in [
        ('M', ChangeKind::Modified),
        ('T', ChangeKind::TypeChanged),
        ('A', ChangeKind::Added),
        ('D', ChangeKind::Deleted),
    ] {
        assert_eq!(
            parse(&[&ordinary(&format!("{letter}."), "f")])[0].index,
            Some(kind)
        );
        assert_eq!(
            parse(&[&ordinary(&format!(".{letter}"), "f")])[0].worktree,
            Some(kind)
        );
    }
}

#[test]
fn a_rename_takes_its_original_path_from_the_next_record() {
    let entries = parse(&[
        &format!("2 R. N... 100644 100644 100644 {H} {I} R100 new name.txt"),
        "old name.txt",
        &ordinary(".M", "after.txt"),
    ]);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].path, "new name.txt".into());
    assert_eq!(entries[0].original_path, Some("old name.txt".into()));
    assert_eq!(entries[0].index, Some(ChangeKind::Renamed));
    assert_eq!(entries[1].path, "after.txt".into());
    assert_eq!(entries[1].original_path, None);
}

#[test]
fn a_copy_and_a_rename_with_edits_are_read() {
    let entries = parse(&[
        &format!("2 C. N... 100644 100644 100644 {H} {I} C75 copy.txt"),
        "orig.txt",
        &format!("2 RM N... 100644 100644 100644 {H} {I} R90 moved.txt"),
        "was.txt",
    ]);
    assert_eq!(entries[0].index, Some(ChangeKind::Copied));
    assert_eq!(
        (entries[1].index, entries[1].worktree),
        (Some(ChangeKind::Renamed), Some(ChangeKind::Modified))
    );
    assert_eq!(entries[1].original_path, Some("was.txt".into()));
}

#[test]
fn untracked_and_ignored_entries_are_their_own_kinds() {
    let entries = parse(&["? new.txt", "? dir/inner.txt", "! build/"]);
    assert!(entries[0].untracked && !entries[0].ignored);
    assert_eq!(entries[1].path, "dir/inner.txt".into());
    assert!(entries[2].ignored && !entries[2].untracked);
    assert_eq!((entries[0].index, entries[0].worktree), (None, None));
}

#[test]
fn a_path_with_spaces_quotes_and_a_leading_dash_is_kept_whole() {
    let tricky = [
        "with space.txt",
        "quote\"d.txt",
        "-dash.txt",
        "tab\there.txt",
        "ünï/cødé.txt",
    ];
    let lines: Vec<String> = tricky.iter().map(|p| ordinary(".M", p)).collect();
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    assert_eq!(path_texts(&parse(&refs)), tricky);
}

#[test]
fn a_path_that_is_not_utf8_keeps_its_bytes_and_shows_as_windows_1252() {
    let mut bytes = b"? caf".to_vec();
    bytes.push(0xE9);
    bytes.extend_from_slice(b".txt\0");
    let entry = &parse_status(&bytes).unwrap().entries[0];
    assert_eq!(entry.path.as_bytes(), b"caf\xE9.txt");
    assert_eq!(entry.path.display(), "café.txt");

    let utf8 = parse_status("? café.txt\0".as_bytes()).unwrap();
    assert_eq!(utf8.entries[0].path.display(), "café.txt");
    assert_eq!(utf8.entries[0].path.as_bytes(), "café.txt".as_bytes());
}

#[test]
fn unmerged_entries_say_how_each_side_changed() {
    for (xy, kind) in [
        ("UU", ConflictKind::BothModified),
        ("AA", ConflictKind::BothAdded),
        ("DD", ConflictKind::BothDeleted),
        ("AU", ConflictKind::AddedByUs),
        ("UA", ConflictKind::AddedByThem),
        ("DU", ConflictKind::DeletedByUs),
        ("UD", ConflictKind::DeletedByThem),
    ] {
        let line =
            format!("u {xy} N... 100644 100644 100644 100644 {H} {H} {I} conflicted file.txt");
        let entry = &parse(&[&line])[0];
        assert_eq!(entry.conflict, Some(kind), "{xy}");
        assert_eq!(entry.path, "conflicted file.txt".into());
        assert_eq!((entry.index, entry.worktree), (None, None));
        assert_eq!(entry.modes, None);
    }
}

#[test]
fn a_submodule_says_what_changed_inside_it() {
    let sub = "160000 160000 160000";
    let entries = parse(&[
        &ordinary_with(".M", "moved", "SC..", sub),
        &ordinary_with(".M", "dirty", "S.M.", sub),
        &ordinary_with(".M", "untracked", "S..U", sub),
        &ordinary_with(".M", "all", "SCMU", sub),
        &ordinary(".M", "plain"),
    ]);
    let change = |c, m, u| {
        Some(SubmoduleChange {
            commit_changed: c,
            tracked_modified: m,
            untracked: u,
        })
    };
    assert_eq!(entries[0].submodule, change(true, false, false));
    assert_eq!(entries[1].submodule, change(false, true, false));
    assert_eq!(entries[2].submodule, change(false, false, true));
    assert_eq!(entries[3].submodule, change(true, true, true));
    assert_eq!(entries[4].submodule, None);
}

#[test]
fn a_change_of_the_executable_bit_is_a_mode_change_and_only_that() {
    let entry = &parse(&[&ordinary_with(
        ".M",
        "run.sh",
        "N...",
        "100644 100644 100755",
    )])[0];
    let modes = entry.modes.unwrap();
    assert_eq!(
        (modes.head, modes.index, modes.worktree),
        (0o100644, 0o100644, 0o100755)
    );
    assert!(modes.unstaged_change() && !modes.staged_change());
    let staged = &parse(&[&ordinary_with(
        "M.",
        "run.sh",
        "N...",
        "100644 100755 100755",
    )])[0];
    assert!(staged.modes.unwrap().staged_change());
    let plain = &parse(&[&ordinary(".M", "f.txt")])[0];
    assert!(!plain.modes.unwrap().staged_change() && !plain.modes.unwrap().unstaged_change());
    // An add has no mode in HEAD: that is not a mode change.
    let added = &parse(&[&ordinary_with("A.", "n", "N...", "000000 100644 100644")])[0];
    assert!(!added.modes.unwrap().staged_change());
}

#[test]
fn headers_are_read_and_the_list_views_split_by_side() {
    let status = parse_status(&records(&[
        &format!("# branch.oid {H}"),
        "# branch.head main",
        "# branch.upstream origin/main",
        "# branch.ab +2 -1",
        "# stash 3",
        "# a.header.from.the.future 1",
        &ordinary("M.", "staged.txt"),
        &ordinary(".M", "unstaged.txt"),
        &ordinary("MM", "both.txt"),
        "? new.txt",
        "! junk.log",
        &format!("u UU N... 100644 100644 100644 100644 {H} {H} {I} clash.txt"),
    ]))
    .unwrap();
    assert_eq!(
        status.head,
        Some(Head::Branch {
            name: "main".into(),
            commit: Some(H.into())
        })
    );
    assert_eq!(
        status.upstream,
        Some(Upstream {
            name: "origin/main".into(),
            ahead: 2,
            behind: 1,
            gone: false
        })
    );
    assert_eq!(status.stash, Some(3));
    let names = |it: Box<dyn Iterator<Item = &ChangeEntry> + '_>| -> Vec<String> {
        it.map(|e| e.path.display().into_owned()).collect()
    };
    assert_eq!(names(Box::new(status.staged())), ["staged.txt", "both.txt"]);
    assert_eq!(
        names(Box::new(status.unstaged())),
        ["unstaged.txt", "both.txt"]
    );
    assert_eq!(names(Box::new(status.untracked())), ["new.txt"]);
    assert_eq!(names(Box::new(status.ignored())), ["junk.log"]);
    assert_eq!(names(Box::new(status.conflicted())), ["clash.txt"]);
    assert!(status.dirty());
    assert!(!Status::default().dirty());
    assert!(!parse_status(&records(&["! only.ignored"])).unwrap().dirty());
}

#[test]
fn nothing_changed_is_an_empty_list() {
    assert_eq!(parse_status(b"").unwrap(), Status::default());
}

#[test]
fn malformed_output_is_a_parse_error_that_does_not_echo_the_file_names() {
    for (what, bytes) in [
        (
            "rename without origin",
            records(&[&format!("2 R. N... 100644 100644 100644 {H} {I} R100 x")]),
        ),
        ("bad xy", records(&[&ordinary("MX", "f")])),
        (
            "bad submodule field",
            records(&[&ordinary_with(".M", "f", "Q...", "100644 100644 100644")]),
        ),
        ("too few fields", records(&["1 M. N... 100644"])),
        ("unknown record", records(&["z whatever"])),
        (
            "unknown conflict",
            records(&[&format!("u XX N... 1 1 1 1 {H} {H} {I} p")]),
        ),
        ("a path-less untracked record", records(&["?"])),
        ("only oid", records(&[&format!("# branch.oid {H}")])),
        (
            "bad mode",
            records(&[&ordinary_with(".M", "f", "N...", "10064x 100644 100644")]),
        ),
        (
            "rename that is no rename",
            records(&[&format!("2 M. N... 100644 100644 100644 {H} {I} R1 x"), "y"]),
        ),
    ] {
        let error = parse_status(&bytes).expect_err(what);
        assert!(!error.to_string().contains("secret-file-name"), "{what}");
    }
}

// ----------------------------------------------------------------- fixtures

#[test]
fn recorded_headers_tracking_gone_detached_unborn() {
    let tracking = parse_status(&fixture("status", "tracking")).unwrap();
    assert_eq!(
        tracking.head,
        Some(Head::Branch {
            name: "main".into(),
            commit: Some("fede0bf27e2f58294d7f93ff8ea543658db86816".into())
        })
    );
    assert_eq!(
        tracking.upstream,
        Some(Upstream {
            name: "base".into(),
            ahead: 2,
            behind: 1,
            gone: false
        })
    );
    assert!(!tracking.dirty());

    let gone = parse_status(&fixture("status", "gone")).unwrap();
    assert_eq!(
        gone.upstream,
        Some(Upstream {
            name: "base".into(),
            ahead: 0,
            behind: 0,
            gone: true
        })
    );

    let detached = parse_status(&fixture("status", "detached")).unwrap();
    assert_eq!(
        detached.head,
        Some(Head::Detached {
            commit: "14b7b69408104a4e567fb0c95df09ed8924d85f7".into()
        })
    );
    assert_eq!(detached.upstream, None);

    let unborn = parse_status(&fixture("status", "unborn")).unwrap();
    assert_eq!(
        unborn.head,
        Some(Head::Branch {
            name: "main".into(),
            commit: None
        })
    );
}

#[test]
fn recorded_dirty_headers_make_the_repository_dirty() {
    let untracked = parse_status(&fixture("status", "untracked")).unwrap();
    assert!(untracked.dirty());
    assert_eq!(untracked.entries[0].path, "new.txt".into());
    assert_eq!(untracked.upstream, None);
    let staged = parse_status(&fixture("status", "staged")).unwrap();
    assert!(staged.dirty());
    assert_eq!(staged.entries[0].index, Some(ChangeKind::Modified));
    assert_eq!(staged.entries[0].path, "a.txt".into());
}

#[test]
fn recorded_working_tree_with_every_shape() {
    let status = parse_status(&fixture("worktree", "mixed")).unwrap();
    assert_eq!(status.head, None, "recorded without --branch");
    let by_path = |p: &str| {
        status
            .entries
            .iter()
            .find(|e| e.path.display() == p)
            .unwrap_or_else(|| panic!("no entry {p}"))
    };
    assert_eq!(by_path("added.txt").index, Some(ChangeKind::Added));
    let both = by_path("both.txt");
    assert_eq!(
        (both.index, both.worktree),
        (Some(ChangeKind::Modified), Some(ChangeKind::Modified))
    );
    assert_eq!(by_path("gone staged.txt").index, Some(ChangeKind::Deleted));
    assert_eq!(
        by_path("gone unstaged.txt").worktree,
        Some(ChangeKind::Deleted)
    );
    let renamed = by_path("new name.txt");
    assert_eq!(renamed.index, Some(ChangeKind::Renamed));
    assert_eq!(renamed.original_path, Some("old name.txt".into()));
    assert!(by_path("fresh/one.txt").untracked && by_path("untracked file.txt").untracked);
    assert_eq!(status.entries.len(), 10);
    assert_eq!(status.ignored().count(), 0);

    let with_ignored = parse_status(&fixture("worktree", "mixed-ignored")).unwrap();
    assert_eq!(
        with_ignored
            .ignored()
            .map(|e| e.path.display().into_owned())
            .collect::<Vec<_>>(),
        ["build/out.bin", "debug.log"]
    );
    assert_eq!(with_ignored.entries.len(), 12);
}

#[test]
fn recorded_conflicts_modes_submodule_clean_and_unborn() {
    let conflicts = parse_status(&fixture("worktree", "conflicts")).unwrap();
    let kinds: Vec<_> = conflicts
        .conflicted()
        .map(|e| (e.path.display().into_owned(), e.conflict.unwrap()))
        .collect();
    assert_eq!(
        kinds,
        [
            ("added.txt".to_owned(), ConflictKind::BothAdded),
            ("both.txt".to_owned(), ConflictKind::BothModified),
            ("deleted.txt".to_owned(), ConflictKind::DeletedByUs),
        ]
    );

    let mode = parse_status(&fixture("worktree", "mode")).unwrap();
    assert!(mode.entries[0].modes.unwrap().staged_change());
    assert!(mode.entries[1].modes.unwrap().unstaged_change());

    let sub = parse_status(&fixture("worktree", "submodule")).unwrap();
    assert_eq!(sub.entries.len(), 1);
    assert_eq!(sub.entries[0].path, "sub".into());
    assert_eq!(
        sub.entries[0].submodule,
        Some(SubmoduleChange {
            commit_changed: true,
            tracked_modified: true,
            untracked: true
        })
    );
    assert_eq!(sub.entries[0].modes.unwrap().index, 0o160000);

    assert_eq!(
        parse_status(&fixture("worktree", "clean")).unwrap(),
        Status::default()
    );
    let unborn = parse_status(&fixture("worktree", "unborn")).unwrap();
    assert_eq!(unborn.entries[0].index, Some(ChangeKind::Added));
}

// ------------------------------------------------------------ real git

const CANCEL: fn() -> CancelToken = CancelToken::new;

#[test]
fn real_git_status_matches_the_builder_repo() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("status");
    repo.commit("init", |t| {
        t.file("staged.txt", "1\n");
        t.file("unstaged.txt", "1\n");
        t.file("old name.txt", "same content\nmore\nlines\n");
        t.file("both.txt", "1\n");
    });
    repo.commit("work", |t| {
        t.file("staged.txt", "2\n");
        t.rename("old name.txt", "new name.txt");
    });
    // Now leave changes in the work tree and the index.
    std::fs::write(repo.path().join("unstaged.txt"), "2\n").unwrap();
    std::fs::write(repo.path().join("both.txt"), "2\n").unwrap();
    repo.git(&["add", "both.txt"]);
    std::fs::write(repo.path().join("both.txt"), "3\n").unwrap();
    std::fs::create_dir_all(repo.path().join("fresh")).unwrap();
    std::fs::write(repo.path().join("fresh/one.txt"), "x").unwrap();
    std::fs::write(repo.path().join("untracked file.txt"), "x").unwrap();

    let out = sandbox
        .runner()
        .run(
            &graft_core::status::status_command(StatusOptions::default()),
            repo.path(),
            &CANCEL(),
        )
        .unwrap();
    let status = parse_status(&out.stdout).unwrap();
    assert_eq!(
        status.head,
        Some(Head::Branch {
            name: "main".into(),
            commit: Some(repo.git(&["rev-parse", "HEAD"]).trim().to_owned())
        })
    );
    assert_eq!(status.upstream, None);
    let both = status
        .entries
        .iter()
        .find(|e| e.path == "both.txt".into())
        .unwrap();
    assert_eq!(
        (both.index, both.worktree),
        (Some(ChangeKind::Modified), Some(ChangeKind::Modified))
    );
    assert_eq!(
        status
            .untracked()
            .map(|e| e.path.display().into_owned())
            .collect::<Vec<_>>(),
        ["fresh/one.txt", "untracked file.txt"],
        "untracked files are listed one by one"
    );
    assert_eq!(status.staged().count(), 1);
    assert_eq!(status.unstaged().count(), 2);

    // A staged rename, as git writes it.
    repo.git(&["add", "-A"]);
    let again = sandbox
        .runner()
        .run(
            &graft_core::status::status_command(StatusOptions::default()),
            repo.path(),
            &CANCEL(),
        )
        .unwrap();
    let renamed = parse_status(&again.stdout).unwrap();
    assert!(renamed
        .entries
        .iter()
        .all(|e| e.worktree.is_none() && !e.untracked));
}

#[test]
fn real_git_ignored_files_only_when_asked() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("ignored");
    repo.commit("init", |t| t.file(".gitignore", "*.log\nbuild/\n"));
    std::fs::create_dir_all(repo.path().join("build")).unwrap();
    std::fs::write(repo.path().join("build/out.bin"), "x").unwrap();
    std::fs::write(repo.path().join("debug.log"), "x").unwrap();

    let run = |include_ignored| {
        let out = sandbox
            .runner()
            .run(
                &graft_core::status::status_command(StatusOptions {
                    include_ignored,
                    show_stash: true,
                }),
                repo.path(),
                &CANCEL(),
            )
            .unwrap();
        parse_status(&out.stdout).unwrap()
    };
    assert!(!run(false).dirty());
    let with = run(true);
    assert_eq!(
        with.ignored()
            .map(|e| e.path.display().into_owned())
            .collect::<Vec<_>>(),
        ["build/out.bin", "debug.log"]
    );
    assert!(!with.dirty(), "ignored files are not changes");
}

#[cfg(unix)]
#[test]
fn real_git_non_utf8_path_keeps_its_bytes() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("raw");
    repo.commit("init", |t| t.raw_file(b"caf\xe9.txt", b"c"));
    // The file only exists in the index (macOS file systems refuse the name), so the work tree lacks it.
    let out = sandbox
        .runner()
        .run(
            &graft_core::status::status_command(StatusOptions::default()),
            repo.path(),
            &CANCEL(),
        )
        .unwrap();
    let status = parse_status(&out.stdout).unwrap();
    let entry = &status.entries[0];
    assert_eq!(entry.path.as_bytes(), b"caf\xe9.txt");
    assert_eq!(entry.path.display(), "café.txt");
    assert_eq!(entry.worktree, Some(ChangeKind::Deleted));
}

fn add_submodule(sandbox: &Sandbox, parent: &std::path::Path, source: &std::path::Path, at: &str) {
    sandbox.git(
        parent,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "--quiet",
            "add",
            source.to_str().unwrap(),
            at,
        ],
    );
}

#[test]
fn submodule_recursion_reads_each_changed_submodule_as_its_own_repository() {
    let sandbox = Sandbox::new();
    let leaf = sandbox.repo("leaf");
    leaf.commit("leaf init", |t| t.file("l.txt", "1\n"));
    let lib = sandbox.repo("lib");
    lib.commit("lib init", |t| t.file("lib.txt", "1\n"));
    add_submodule(&sandbox, lib.path(), leaf.path(), "deps/leaf");
    lib.git(&["commit", "--quiet", "-m", "add leaf"]);
    let app = sandbox.repo("app");
    app.commit("app init", |t| t.file("a.txt", "1\n"));
    add_submodule(&sandbox, app.path(), lib.path(), "vendor/lib");
    sandbox.git(
        &app.path().join("vendor/lib"),
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "--quiet",
            "update",
            "--init",
        ],
    );
    app.git(&["commit", "--quiet", "-m", "add lib"]);

    // Edit a tracked file in the nested submodule and leave a new file in the outer one.
    let leaf_dir = app.path().join("vendor/lib/deps/leaf");
    std::fs::write(leaf_dir.join("l.txt"), "2\n").unwrap();
    std::fs::write(app.path().join("vendor/lib/new.txt"), "x").unwrap();
    std::fs::write(app.path().join("a.txt"), "2\n").unwrap();

    let tree = read_status(
        sandbox.runner(),
        app.path(),
        StatusOptions::default(),
        true,
        &CANCEL(),
    )
    .unwrap();
    let roots: Vec<String> = tree
        .copies
        .iter()
        .map(|c| c.root.display().into_owned())
        .collect();
    assert_eq!(roots, ["", "vendor/lib", "vendor/lib/deps/leaf"]);

    let parent = &tree.copies[0].status;
    assert_eq!(parent.entries.len(), 2);
    let row = parent
        .entries
        .iter()
        .find(|e| e.path == "vendor/lib".into())
        .unwrap();
    assert_eq!(row.worktree, Some(ChangeKind::Modified));
    assert_eq!(
        row.submodule,
        // lib's own new file is "untracked"; its nested submodule's edit shows as "modified content".
        Some(SubmoduleChange {
            commit_changed: false,
            tracked_modified: true,
            untracked: true
        })
    );

    let lib_status = &tree.copies[1].status;
    // `submodule add` leaves the submodule on its branch; only `update` detaches it. Either way it has a header.
    assert!(
        matches!(&lib_status.head, Some(Head::Branch { name, .. }) if name == "main"),
        "{:?}",
        lib_status.head
    );
    let lib_paths: Vec<_> = lib_status
        .entries
        .iter()
        .map(|e| e.path.display().into_owned())
        .collect();
    assert_eq!(lib_paths, ["deps/leaf", "new.txt"]);

    let leaf_status = &tree.copies[2].status;
    assert_eq!(leaf_status.entries.len(), 1);
    assert_eq!(leaf_status.entries[0].path, "l.txt".into());
    assert_eq!(leaf_status.entries[0].worktree, Some(ChangeKind::Modified));

    // Without recursion only the parent is read.
    let flat = read_status(
        sandbox.runner(),
        app.path(),
        StatusOptions::default(),
        false,
        &CANCEL(),
    )
    .unwrap();
    assert_eq!(flat.copies.len(), 1);
}

#[test]
fn an_uninitialized_submodule_keeps_only_its_row() {
    let sandbox = Sandbox::new();
    let lib = sandbox.repo("lib2");
    lib.commit("lib init", |t| t.file("lib.txt", "1\n"));
    let app = sandbox.repo("app2");
    app.commit("init", |t| t.file("a.txt", "1\n"));
    add_submodule(&sandbox, app.path(), lib.path(), "vendor/lib");
    app.git(&["commit", "--quiet", "-m", "add lib"]);
    // A fresh clone has the folder but not the checkout; deinit gives the same state here.
    app.git(&["submodule", "deinit", "--quiet", "-f", "vendor/lib"]);
    std::fs::write(app.path().join("a.txt"), "2\n").unwrap();

    let tree = read_status(
        sandbox.runner(),
        app.path(),
        StatusOptions::default(),
        true,
        &CANCEL(),
    )
    .unwrap();
    assert_eq!(tree.copies.len(), 1);
    assert!(tree.copies[0]
        .status
        .entries
        .iter()
        .all(|e| e.submodule.is_none()));
}

#[test]
fn a_status_run_outside_a_repository_is_a_git_error() {
    let sandbox = Sandbox::new();
    let nowhere = sandbox.work_dir().join("nothing-here");
    std::fs::create_dir_all(&nowhere).unwrap();
    let error = read_status(
        sandbox.runner(),
        &nowhere,
        StatusOptions::default(),
        true,
        &CANCEL(),
    )
    .unwrap_err();
    assert!(
        matches!(error, graft_core::status::StatusError::Git(_)),
        "{error:?}"
    );
}
