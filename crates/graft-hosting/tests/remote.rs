// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Remote URLs as repositories, in every form git writes them, and which remote is the one to list.

use graft_hosting::model::HostedRepo;
use graft_hosting::remote::{choose_remote, parse_remote};

fn gh(owner: &str, name: &str) -> Option<HostedRepo> {
    Some(HostedRepo::new("github.com", owner, name))
}

#[test]
fn every_form_of_a_github_remote_is_the_same_repository() {
    for url in [
        "git@github.com:srctool/graft.git",
        "git@github.com:srctool/graft",
        "github.com:srctool/graft.git",
        "ssh://git@github.com/srctool/graft.git",
        "ssh://git@github.com:22/srctool/graft",
        "https://github.com/srctool/graft",
        "https://github.com/srctool/graft.git",
        "https://github.com/srctool/graft/",
        "http://github.com/srctool/graft.git",
        "git://github.com/srctool/graft.git",
        "HTTPS://GitHub.com/srctool/graft.git",
        "https://someone:ghp_0123456789abcdefghij@github.com/srctool/graft.git",
        "https://x-access-token:s3cret@github.com/srctool/graft",
        "  https://github.com/srctool/graft.git\n",
    ] {
        assert_eq!(parse_remote(url), gh("srctool", "graft"), "{url}");
    }
}

#[test]
fn the_secret_part_of_a_url_never_reaches_the_repository() {
    let repo = parse_remote("https://someone:ghp_0123456789abcdefghij@github.com/o/r.git").unwrap();
    let shown = format!("{repo:?} {}", repo.full_name());
    assert!(
        !shown.contains("ghp_") && !shown.contains("someone"),
        "{shown}"
    );
}

#[test]
fn a_name_may_hold_dots_dashes_and_a_dot_git_inside() {
    assert_eq!(
        parse_remote("git@github.com:o/my.repo.git"),
        gh("o", "my.repo")
    );
    assert_eq!(
        parse_remote("https://github.com/o/r.git.git"),
        gh("o", "r.git")
    );
    assert_eq!(
        parse_remote("https://github.com/Some-Org/a_b-c"),
        gh("Some-Org", "a_b-c")
    );
}

#[test]
fn what_names_no_repository_is_none() {
    for url in [
        "",
        "/Users/me/code/graft",
        "../graft",
        "C:\\code\\graft",
        "file:///Users/me/graft.git",
        "https://github.com/onlyowner",
        "https://github.com/",
        "https://github.com/o/r/extra/path",
        "https://localhost/o/r",
        "ftp://github.com/o/r",
        "git@github.com:",
        "git@github.com:/o/r",
    ] {
        assert_eq!(parse_remote(url), None, "{url:?}");
    }
}

#[test]
fn another_host_is_parsed_but_not_chosen_for_github() {
    assert_eq!(
        parse_remote("git@gitlab.com:g/p.git"),
        Some(HostedRepo::new("gitlab.com", "g", "p"))
    );
    let remotes = [("origin", "git@gitlab.com:g/p.git")];
    assert_eq!(choose_remote(remotes, "github.com"), None);
}

#[test]
fn upstream_wins_over_origin_and_origin_over_the_rest() {
    let fork = [
        ("origin", "git@github.com:me/graft.git"),
        ("upstream", "https://github.com/srctool/graft.git"),
    ];
    assert_eq!(choose_remote(fork, "github.com"), gh("srctool", "graft"));
    let plain = [
        ("zeta", "git@github.com:z/z.git"),
        ("origin", "git@github.com:srctool/graft.git"),
        ("backup", "git@github.com:b/b.git"),
    ];
    assert_eq!(choose_remote(plain, "github.com"), gh("srctool", "graft"));
    let odd = [
        ("zeta", "git@github.com:z/z.git"),
        ("backup", "git@github.com:b/b.git"),
    ];
    assert_eq!(
        choose_remote(odd, "github.com"),
        gh("b", "b"),
        "the first by name"
    );
    // A remote that is not on the host is skipped, even when it is called origin.
    let mixed = [
        ("origin", "git@gitlab.com:g/p.git"),
        ("mirror", "git@github.com:m/m.git"),
    ];
    assert_eq!(choose_remote(mixed, "github.com"), gh("m", "m"));
    assert_eq!(choose_remote([], "github.com"), None);
}
