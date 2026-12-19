// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The sandbox keeps git away from the developer's configuration, and the builder makes
//! each repository shape the parsers and the graph need (S0-4).

use graft_core::git::{CancelToken, GitCommand};
use graft_core::testing::Sandbox;

fn lines(s: &str) -> Vec<&str> {
    s.lines().collect()
}

#[test]
fn sandbox_environment_points_everything_into_temp_dirs() {
    let s = Sandbox::new();
    let temp = std::env::temp_dir().canonicalize().unwrap();
    for (key, value) in s.env() {
        match key {
            "GIT_CONFIG_NOSYSTEM" => assert_eq!(value, "1"),
            _ => assert!(
                std::path::Path::new(value).starts_with(&temp),
                "{key}={value:?} is outside {temp:?}"
            ),
        }
    }
    assert!(s.removed_env().contains(&"SSH_AUTH_SOCK"));
    assert!(s.removed_env().contains(&"GIT_DIR"));

    // What git itself reports: the only global config is the sandbox's file.
    let repo = s.repo("env");
    let origins = repo.git(&["config", "--list", "--show-origin", "--show-scope"]);
    assert!(origins.contains("global"), "{origins}");
    assert!(!origins.contains("system"), "{origins}");
    for line in origins.lines().filter(|l| l.starts_with("global")) {
        assert!(line.contains("gitconfig"), "{line}");
    }
    assert!(repo
        .git(&["var", "GIT_AUTHOR_IDENT"])
        .starts_with("Graft Test <test@example.invalid>"));
}

#[cfg(unix)]
#[test]
fn processes_see_the_sandbox_and_not_the_agent() {
    let s = Sandbox::new();
    let repo = s.repo("proc");
    let out = s
        .runner()
        .run(
            &GitCommand::read([
                "-c",
                "alias.t=!echo \"$HOME|$GIT_CONFIG_GLOBAL|$GIT_CONFIG_NOSYSTEM|${SSH_AUTH_SOCK-unset}\"",
                "t",
            ]),
            repo.path(),
            &CancelToken::new(),
        )
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let want = format!(
        "{}|{}|1|unset\n",
        s.home().display(),
        s.global_config().display()
    );
    assert_eq!(text, want);
}

#[test]
fn builder_makes_branches_and_merges_with_stable_ids() {
    let s = Sandbox::new();
    let repo = s.repo("graph");
    repo.commit("init", |t| t.file("a.txt", "1"));
    repo.branch("feature", |r| {
        r.commit("f1", |t| t.file("b.txt", "x"));
    });
    repo.commit("main 2", |t| t.file("a.txt", "2"));
    repo.merge("feature");
    repo.tag("v1", None);
    repo.tag("v1-annotated", Some("release"));

    let log = repo.git(&["log", "--topo-order", "--format=%s|%P", "--all"]);
    let rows = lines(&log);
    assert_eq!(rows.len(), 4, "{log}");
    assert!(rows[0].starts_with("Merge feature|"));
    assert_eq!(rows[0].split('|').nth(1).unwrap().split(' ').count(), 2);
    assert_eq!(
        repo.git(&["branch", "--format=%(refname:short)"]).trim(),
        "feature\nmain"
    );
    assert_eq!(repo.git(&["tag", "--list"]).trim(), "v1\nv1-annotated");

    // Same input, same ids: dates are fixed and advance one minute per commit.
    let other = Sandbox::new();
    let again = other.repo("graph");
    again.commit("init", |t| t.file("a.txt", "1"));
    assert_eq!(
        again.git(&["rev-parse", "HEAD"]),
        repo.git(&["rev-parse", "main~2"]),
        "first commit id is reproducible"
    );
}

#[test]
fn builder_makes_an_octopus_merge() {
    let s = Sandbox::new();
    let repo = s.repo("octopus");
    repo.commit("O", |t| t.file("a", "0"));
    for name in ["A", "B", "C"] {
        repo.branch(name, |r| {
            r.commit(name, |t| t.file(&format!("{name}.txt"), name));
        });
    }
    repo.merge_all(&["A", "B", "C"], "M");
    let parents = repo.git(&["log", "-1", "--format=%P"]);
    assert_eq!(parents.trim().split(' ').count(), 4);
}

#[test]
fn builder_records_renames_that_git_detects() {
    let s = Sandbox::new();
    let repo = s.repo("rename");
    repo.commit("init", |t| t.file("old/name.txt", "same content\nmore\n"));
    repo.commit("rename", |t| t.rename("old/name.txt", "new/name.txt"));
    let out = repo.git_bytes(&["diff", "--name-status", "-M", "-z", "HEAD~1", "HEAD"]);
    assert_eq!(out, b"R100\0old/name.txt\0new/name.txt\0");
}

// Windows file systems and git there do not take raw non-UTF-8 paths through argv.
#[cfg(unix)]
#[test]
fn builder_makes_non_utf8_paths() {
    let s = Sandbox::new();
    let repo = s.repo("raw");
    repo.commit("init", |t| t.file("plain.txt", "p"));
    // Latin-1 "café.txt": 0xE9 is not valid UTF-8.
    repo.commit("latin1", |t| t.raw_file(b"caf\xe9.txt", b"c"));
    repo.commit("after", |t| t.file("other.txt", "o"));

    let out = repo.git_bytes(&["ls-tree", "-r", "--name-only", "-z", "HEAD"]);
    let names: Vec<&[u8]> = out.split(|b| *b == 0).filter(|n| !n.is_empty()).collect();
    assert_eq!(
        names,
        vec![&b"caf\xe9.txt"[..], b"other.txt", b"plain.txt"],
        "the raw path survives later commits"
    );
    assert!(std::str::from_utf8(names[0]).is_err());
}
