// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The log parser, the lane layout fed from parsed commits (windows compared with the Kotlin golden file), and
//! the commit details, on the Kotlin app's recorded output and on real git in a sandbox.

use std::fmt::Write;
use std::path::PathBuf;

use graft_core::git::CancelToken;
use graft_core::graph::{Kind, Window};
use graft_core::log::{
    details_command, lay_out, log_command, parse_details, parse_log, read_details, read_log,
    AuthorType, CommitRow, LogScope, People, SignatureStatus, Trailer,
};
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

fn golden(case: &str) -> String {
    let path: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "..",
        "..",
        "tests",
        "fixtures",
        "layout",
        &format!("{case}.txt"),
    ]
    .iter()
    .collect();
    std::fs::read_to_string(path).unwrap().replace("\r\n", "\n")
}

fn graph_rows(people: &mut People) -> Vec<CommitRow> {
    parse_log(&fixture("log", "graph"), people).unwrap()
}

fn by_subject<'a>(rows: &'a [CommitRow], subject: &str) -> &'a CommitRow {
    rows.iter()
        .find(|r| r.subject == subject)
        .unwrap_or_else(|| panic!("no commit {subject:?}"))
}

// ----------------------------------------------------------------- parser

#[test]
fn the_graph_repository_log_is_read_in_topological_order() {
    let mut people = People::default();
    let rows = graph_rows(&mut people);
    assert_eq!(rows.len(), 12);
    let index: std::collections::HashMap<_, _> = rows
        .iter()
        .enumerate()
        .map(|(i, r)| (r.id.as_str(), i))
        .collect();
    for (i, row) in rows.iter().enumerate() {
        for parent in &row.parents {
            assert!(
                index[parent.as_str()] > i,
                "parent before child in {}",
                row.subject
            );
        }
    }
    let roots: std::collections::BTreeSet<_> = rows
        .iter()
        .filter(|r| r.is_root())
        .map(|r| r.subject.as_str())
        .collect();
    assert_eq!(roots, ["docs root", "init"].into());
    assert_eq!(by_subject(&rows, "Merge feature").parents.len(), 2);
    assert_eq!(by_subject(&rows, "Octopus").parents.len(), 4);
    assert_eq!(
        by_subject(&rows, "Merge feature").parents[0],
        by_subject(&rows, "main 2").id
    );
    assert_eq!(rows.iter().filter(|r| r.subject.is_empty()).count(), 1);
    assert!(rows.iter().all(|r| r.author_type == AuthorType::Person));
    assert!(rows
        .iter()
        .all(|r| r.author_time == 1_767_225_600 && r.committer_time == 1_767_225_600));
    // No stash or snapshot commit is in this log.
    assert!(rows
        .iter()
        .all(|r| !r.subject.starts_with("WIP on") && !r.subject.starts_with("index on")));
}

#[test]
fn latin1_names_and_subjects_read_as_windows_1252_and_people_are_stored_once() {
    let mut people = People::default();
    let rows = graph_rows(&mut people);
    let crafted = by_subject(&rows, "café au lait");
    let author = people.get(crafted.author);
    assert_eq!(
        (author.name.as_str(), author.email.as_str()),
        ("José Café", "jose@graft.invalid")
    );
    // The sandbox identity, the crafted author, and the committer by name only.
    assert_eq!(people.len(), 3);
}

#[test]
fn author_types_tell_people_ai_co_authored_commits_and_bots_apart() {
    let rows = parse_log(&fixture("log", "authors"), &mut People::default()).unwrap();
    let got: Vec<_> = rows
        .iter()
        .rev()
        .map(|r| (r.subject.as_str(), r.author_type))
        .collect();
    assert_eq!(
        got,
        [
            ("by a person", AuthorType::Person),
            ("with a human co-author", AuthorType::Person),
            ("with Claude", AuthorType::AiAssisted),
            ("with Cursor", AuthorType::AiAssisted),
            ("with Copilot", AuthorType::AiAssisted),
            ("lowercase trailer key", AuthorType::AiAssisted),
            ("by dependabot", AuthorType::Bot),
            ("by github-actions", AuthorType::Bot),
        ]
    );
}

#[test]
fn damaged_output_is_a_parse_error_and_no_output_is_no_rows() {
    let bytes = fixture("log", "graph");
    let cut = &bytes[..bytes.len() - 10];
    assert!(parse_log(cut, &mut People::default()).is_err());
    let bad = b"not-a-hash\0\0a\0b\x001\0c\x001\0s\0\0";
    assert!(parse_log(bad, &mut People::default()).is_err());
    let extra = {
        let mut v = bytes.clone();
        v.extend_from_slice(b"surplus\0");
        v
    };
    assert!(parse_log(&extra, &mut People::default()).is_err());
    assert!(parse_log(b"", &mut People::default()).unwrap().is_empty());
}

#[test]
fn the_log_command_has_the_scope_and_never_the_stash() {
    let args = |c: graft_core::git::GitCommand| -> Vec<String> {
        c.args()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    };
    let all = args(log_command(
        &LogScope::All {
            hidden: vec!["refs/heads/zz".into(), "refs/heads/aa".into()],
        },
        Some(50),
    ));
    assert_eq!(
        &all[..4],
        ["log", "--topo-order", "--no-show-signature", "-z"]
    );
    assert!(all.contains(&"--max-count=50".to_owned()));
    let tail = &all[all.len() - 4..];
    assert_eq!(
        tail,
        [
            "--exclude=refs/heads/zz",
            "--exclude=refs/stash",
            "--exclude=refs/graft/*",
            "--all"
        ]
    );
    // Hidden refs are sorted and come before the built-in excludes, which come right before `--all`.
    let first_hidden = all
        .iter()
        .position(|a| a == "--exclude=refs/heads/aa")
        .unwrap();
    assert_eq!(all[first_hidden + 1], "--exclude=refs/heads/zz");
    let only = args(log_command(
        &LogScope::Only {
            refs: vec!["--evil".into(), "main".into()],
        },
        None,
    ));
    let at = only.iter().position(|a| a == "--end-of-options").unwrap();
    assert_eq!(&only[at + 1..], ["--evil", "main"]);
}

// ----------------------------------------------------------- the layout

/// Renders a window the way the Kotlin golden file does, from the window's rows and runs alone.
fn render(window: &Window, names: &[&str], lane_width: usize) -> String {
    let mut out = String::new();
    for row in &window.rows {
        let mut segs: Vec<(&str, usize, usize, u32)> = Vec::new();
        for lane in 0..row.width {
            let top = row
                .edges
                .iter()
                .find(|e| e.kind() == Kind::Top && e.from() == lane);
            let through = window.through(row.index, lane);
            match (top, through) {
                (Some(t), None) => segs.push(("TOP", t.from(), t.to(), t.color())),
                (Some(_), Some(_)) => {
                    panic!("row {} lane {lane}: ends and passes through", row.index)
                }
                (None, Some(color)) => segs.push(("THROUGH", lane, lane, color)),
                (None, None) => {}
            }
        }
        for e in row.edges.iter().filter(|e| e.kind() == Kind::Bottom) {
            segs.push(("BOTTOM", e.from(), e.to(), e.color()));
        }
        let mut lanes = vec![' '; lane_width * 2];
        for s in &segs {
            match s.0 {
                "THROUGH" => lanes[s.1 * 2] = '|',
                "TOP" if s.1 != row.lane => lanes[s.1 * 2] = '/',
                "BOTTOM" if s.2 != row.lane => lanes[s.2 * 2] = '\\',
                _ => {}
            }
        }
        lanes[row.lane * 2] = '*';
        let text: String = lanes.into_iter().collect();
        let joined: Vec<String> = segs
            .iter()
            .map(|s| format!("{} {}>{} c{}", s.0, s.1, s.2, s.3))
            .collect();
        writeln!(
            out,
            "{text} {:<16} lane {} c{} | {}",
            names[row.index],
            row.lane,
            row.color,
            joined.join(", ")
        )
        .unwrap();
    }
    out
}

/// The golden file's names for the graph repository's commits.
fn golden_name(subject: &str) -> &'static str {
    match subject {
        "café au lait" => "crafted",
        "" => "empty",
        "Octopus" => "octopus",
        "work c" => "work-c",
        "work b" => "work-b",
        "work a" => "work-a",
        "Merge docs" => "merge-docs",
        "docs root" => "docs-root",
        "Merge feature" => "merge-feature",
        "feature work" => "feature-work",
        "main 2" => "main-2",
        "init" => "init",
        other => panic!("{other}"),
    }
}

#[test]
fn windows_of_the_layout_from_the_parsed_log_match_the_kotlin_golden_file() {
    let rows = graph_rows(&mut People::default());
    let layout = lay_out(&rows);
    assert_eq!(layout.row_count(), 12);
    let names: Vec<&str> = rows.iter().map(|r| golden_name(&r.subject)).collect();
    let want = golden("graph-repo");

    // The whole graph as one window.
    let whole = layout.window(0, 11);
    assert_eq!(render(&whole, &names, layout.widest()), want);

    // The same rows in windows of 1, 3, 5 and 12 rows, stitched: each window carries what it needs.
    for size in [1usize, 3, 5, 12] {
        let mut stitched = String::new();
        let mut first = 0;
        while first < 12 {
            let window = layout.window(first, first + size - 1);
            assert_eq!(window.rows.len(), size.min(12 - first));
            stitched.push_str(&render(&window, &names, layout.widest()));
            first += size;
        }
        assert_eq!(stitched, want, "windows of {size}");
    }
}

#[test]
fn a_window_past_the_end_is_clamped_and_an_empty_layout_has_no_rows() {
    let rows = graph_rows(&mut People::default());
    let layout = lay_out(&rows);
    assert_eq!(layout.window(10, 500).rows.len(), 2);
    assert!(layout.window(12, 20).rows.is_empty());
    assert!(lay_out(&[]).window(0, 5).rows.is_empty());
}

#[test]
fn a_log_cut_at_a_limit_still_lays_out_with_the_missing_parents_running_off_the_bottom() {
    let rows = graph_rows(&mut People::default());
    let cut = &rows[..4];
    let layout = lay_out(cut);
    assert_eq!(layout.row_count(), 4);
    let window = layout.window(0, 3);
    // Every cut row's parents are not laid out, so lines are still open at the last row.
    assert!(
        !window.runs.is_empty()
            || window
                .rows
                .iter()
                .any(|r| r.edges.iter().any(|e| e.kind() == Kind::Bottom))
    );
}

// ------------------------------------------------------------- real git

fn ids(sandbox: &Sandbox, repo: &std::path::Path, args: &[&str]) -> Vec<String> {
    sandbox.git(repo, args).lines().map(str::to_owned).collect()
}

#[test]
fn the_log_of_a_real_repository_matches_git_log_topo_order() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("real");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    repo.branch("feature", |r| {
        r.commit("feature work", |t| t.file("f.txt", "f\n"));
    });
    repo.commit("main work", |t| t.file("m.txt", "m\n"));
    repo.merge("feature");
    repo.git(&["stash", "push", "--include-untracked", "-m", "wip"]);
    std::fs::write(repo.path().join("s.txt"), "s\n").unwrap();
    repo.git(&["add", "s.txt"]);
    repo.git(&["stash", "push", "-m", "wip"]);

    let mut people = People::default();
    let rows = read_log(
        sandbox.runner(),
        repo.path(),
        &LogScope::default(),
        None,
        &mut people,
        &CancelToken::new(),
    )
    .unwrap();
    let want = ids(
        &sandbox,
        repo.path(),
        &[
            "log",
            "--topo-order",
            "--format=%H",
            "--exclude=refs/stash",
            "--all",
        ],
    );
    assert_eq!(rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>(), want);
    assert!(rows
        .iter()
        .all(|r| !r.subject.starts_with("WIP") && !r.subject.starts_with("On main")));
    assert_eq!(rows.len(), 4);

    // A limit, and a solo ref.
    let two = read_log(
        sandbox.runner(),
        repo.path(),
        &LogScope::default(),
        Some(2),
        &mut people,
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(two.len(), 2);
    let solo = read_log(
        sandbox.runner(),
        repo.path(),
        &LogScope::Only {
            refs: vec!["feature".into()],
        },
        None,
        &mut people,
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(
        solo.iter().map(|r| r.subject.as_str()).collect::<Vec<_>>(),
        ["feature work", "init"]
    );
    // A hidden ref drops what only it reaches.
    let hidden = read_log(
        sandbox.runner(),
        repo.path(),
        &LogScope::All {
            hidden: vec!["refs/heads/feature".into()],
        },
        None,
        &mut people,
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(
        hidden.len(),
        4,
        "main reaches the merge and so the feature commit"
    );
    // An empty repository has no log.
    let empty = sandbox.repo("empty");
    let none = read_log(
        sandbox.runner(),
        empty.path(),
        &LogScope::default(),
        None,
        &mut people,
        &CancelToken::new(),
    );
    assert!(none.map(|r| r.is_empty()).unwrap_or(true));
}

#[test]
fn a_ref_that_looks_like_an_option_stays_a_revision() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("optionish");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    let result = read_log(
        sandbox.runner(),
        repo.path(),
        &LogScope::Only {
            refs: vec!["--all".into()],
        },
        None,
        &mut People::default(),
        &CancelToken::new(),
    );
    // git has no revision named `--all`, so it fails instead of taking it as the flag.
    assert!(result.is_err());
}

// ---------------------------------------------------------------- details

#[test]
fn the_recorded_details_hold_people_dates_trailers_signature_and_message() {
    let meta = parse_details(&fixture("details", "change")).unwrap();
    assert_eq!(meta.author.name, "Graft Test");
    assert_eq!(meta.committer.email, "test@graft.invalid");
    assert_eq!(
        (meta.author.time, meta.author.offset_minutes),
        (1_767_225_600, 0)
    );
    assert_eq!(meta.parents.len(), 1);
    assert_eq!(meta.signature, SignatureStatus::None);
    assert_eq!(
        meta.trailers,
        [
            Trailer {
                key: "Co-authored-by".into(),
                value: "Ann Lee <ann@example.invalid>".into()
            },
            Trailer {
                key: "Signed-off-by".into(),
                value: "Graft Test <test@graft.invalid>".into()
            },
        ]
    );
    assert_eq!(meta.subject(), "Change many things");
    assert!(meta.message.contains("The body explains why."));
    assert!(!meta.message.ends_with('\n'));
}

#[test]
fn time_zones_and_signature_codes_are_read() {
    let record = |zone: &str, code: &str| {
        format!(
            "{h}\0\0A\0a@x\x001767225600 {zone}\0C\0c@x\x001767225600 {zone}\0{code}\0\0subject\n",
            h = "a".repeat(40)
        )
        .into_bytes()
    };
    assert_eq!(
        parse_details(&record("+0530", "N"))
            .unwrap()
            .author
            .offset_minutes,
        330
    );
    assert_eq!(
        parse_details(&record("-0800", "N"))
            .unwrap()
            .committer
            .offset_minutes,
        -480
    );
    for (code, status) in [
        ("G", SignatureStatus::Good),
        ("U", SignatureStatus::GoodUnknownValidity),
        ("X", SignatureStatus::ExpiredSignature),
        ("Y", SignatureStatus::ExpiredKey),
        ("R", SignatureStatus::RevokedKey),
        ("B", SignatureStatus::Bad),
        ("E", SignatureStatus::CannotCheck),
        ("N", SignatureStatus::None),
    ] {
        assert_eq!(
            parse_details(&record("+0000", code)).unwrap().signature,
            status
        );
    }
    assert!(parse_details(b"too\0few\0fields").is_err());
    assert!(details_command("--all").is_err());
    assert!(details_command("").is_err());
}

#[test]
fn details_of_real_commits_with_files_a_root_and_a_merge() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("details");
    repo.commit(
        "root\n\nbody text\n\nCo-authored-by: Ann Lee <ann@example.invalid>",
        |t| {
            t.file("a.txt", "a\n");
            t.file("b.txt", "b\n");
        },
    );
    let root = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
    repo.branch("side", |r| {
        r.commit("side", |t| t.file("s.txt", "s\n"));
    });
    repo.commit("main", |t| t.file("m.txt", "m\n"));
    repo.merge("side");
    let merge = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
    let cancel = CancelToken::new();

    let d = read_details(sandbox.runner(), repo.path(), &root, &cancel).unwrap();
    assert_eq!(d.meta.id, root);
    assert!(d.meta.parents.is_empty());
    assert_eq!(d.meta.subject(), "root");
    assert_eq!(
        d.meta.trailers,
        [Trailer {
            key: "Co-authored-by".into(),
            value: "Ann Lee <ann@example.invalid>".into()
        }]
    );
    assert!(d.meta.message.contains("body text"));
    let paths: Vec<_> = d
        .files
        .iter()
        .map(|f| f.path.display().into_owned())
        .collect();
    assert_eq!(paths, ["a.txt", "b.txt"]);

    // A merge is read against its first parent: what came in from the side branch.
    let d = read_details(sandbox.runner(), repo.path(), &merge, &cancel).unwrap();
    assert_eq!(d.meta.parents.len(), 2);
    let paths: Vec<_> = d
        .files
        .iter()
        .map(|f| f.path.display().into_owned())
        .collect();
    assert_eq!(paths, ["s.txt"]);
    // A short name works too, and the id comes back in full.
    let d = read_details(sandbox.runner(), repo.path(), "HEAD", &cancel).unwrap();
    assert_eq!(d.meta.id, merge);
    assert_eq!(d.meta.author.name, d.meta.committer.name);
}
