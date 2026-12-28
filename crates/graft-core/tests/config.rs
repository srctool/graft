// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The config editor on real repositories and a sandboxed global file.

use graft_core::config::{Config, ConfigError, Entry, Scope};
use graft_core::git::CancelToken;
use graft_core::testing::{Repo, Sandbox};

fn with<T>(sandbox: &Sandbox, repo: &Repo<'_>, job: impl FnOnce(&Config<'_>) -> T) -> T {
    let cancel = CancelToken::new();
    job(&Config {
        runner: sandbox.runner(),
        cwd: repo.path(),
        cancel: &cancel,
        home: None,
    })
}

fn values(entries: &[Entry], key: &str) -> Vec<(Scope, Option<String>, bool)> {
    entries
        .iter()
        .filter(|e| e.key == key)
        .map(|e| (e.scope, e.value.clone(), e.overridden))
        .collect()
}

#[test]
fn each_writable_scope_is_edited_and_an_override_is_told() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("config");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    let set = |scope, key: &str, value: &str| {
        with(&sandbox, &repo, |c| {
            c.set(scope, key, value, false, None, false)
        })
    };
    set(Scope::Global, "pull.rebase", "false").unwrap();
    set(Scope::Local, "pull.rebase", "true").unwrap();
    let entries = with(&sandbox, &repo, |c| c.entries()).unwrap();
    assert_eq!(
        values(&entries, "pull.rebase"),
        [
            (Scope::Global, Some("false".to_owned()), true),
            (Scope::Local, Some("true".to_owned()), false)
        ]
    );

    assert!(matches!(
        set(Scope::Worktree, "core.pager", "less"),
        Err(ConfigError::NoWorktreeConfig)
    ));
    with(&sandbox, &repo, |c| {
        c.set(Scope::Worktree, "core.pager", "less", false, None, true)
    })
    .unwrap();

    // Several values of one key: add one, change one, remove one.
    let key = "remote.up.fetch";
    for value in ["a", "b"] {
        with(&sandbox, &repo, |c| {
            c.set(Scope::Local, key, value, true, None, false)
        })
        .unwrap();
    }
    with(&sandbox, &repo, |c| {
        c.set(Scope::Local, key, "c", false, Some("b"), false)
    })
    .unwrap();
    with(&sandbox, &repo, |c| c.unset(Scope::Local, key, Some("a"))).unwrap();
    assert_eq!(repo.git(&["config", "--get-all", key]).trim(), "c");

    for bad in ["nodot", "-c.x", "a.b=c", "x.1y"] {
        assert!(set(Scope::Local, bad, "v").is_err(), "{bad}");
    }
    assert!(set(Scope::Local, "commit.gpgsign", "maybe").is_err());
    assert!(set(Scope::System, "user.name", "x").is_err());
}

#[test]
fn the_managed_block_stays_and_includes_attributes_and_hooks_are_shown() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("managed");
    repo.commit("init", |t| {
        t.file("a.txt", "a\n");
        t.file(".gitattributes", "*.txt text eol=lf\n");
    });
    let extra = sandbox.work_dir().join("extra");
    std::fs::write(&extra, "[core]\n\tabbrev = 9\n").unwrap();
    let block = format!(
        "# >>> graft managed: do not edit between these lines (v1) >>>\n[includeIf \"gitdir:managed/\"]\n\tpath = {}\n# <<< graft managed <<<\n",
        // As Profiles writes it: the backslashes of a Windows path doubled.
        extra.display().to_string().replace('\\', "\\\\")
    );
    let global = sandbox.global_config();
    let before = std::fs::read_to_string(global).unwrap_or_default();
    std::fs::write(global, format!("{before}{block}")).unwrap();

    let entries = with(&sandbox, &repo, |c| c.entries()).unwrap();
    let ours = entries
        .iter()
        .find(|e| e.key.starts_with("includeif."))
        .unwrap();
    assert!(!ours.editable, "{ours:?}");
    let includes = with(&sandbox, &repo, |c| c.includes()).unwrap();
    assert!(includes[0].applies, "{includes:?}");
    assert!(matches!(
        with(&sandbox, &repo, |c| c.unset(Scope::Global, &ours.key, None)),
        Err(ConfigError::Managed)
    ));
    assert!(std::fs::read_to_string(global).unwrap().contains(&block));

    let attributes = with(&sandbox, &repo, |c| c.attributes("a.txt")).unwrap();
    assert!(attributes.contains(&("eol".to_owned(), "lf".to_owned())));
    std::fs::write(
        repo.path().join(".git/hooks/pre-commit"),
        "#!/bin/sh\n# husky\n",
    )
    .unwrap();
    let (_, hooks) = with(&sandbox, &repo, |c| c.hooks()).unwrap();
    assert_eq!(hooks.len(), 1);
    assert_eq!(
        (hooks[0].name.as_str(), hooks[0].manager),
        ("pre-commit", Some("husky"))
    );
}
