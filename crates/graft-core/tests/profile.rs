// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Profiles against real git, with `~/.gitconfig` in the sandbox.

use std::fs;
use std::path::PathBuf;

use graft_core::git::CancelToken;
use graft_core::profile::{
    Profile, ProfileError, Profiles, Repository, Rule, RuleKind, SigningFormat,
};
use graft_core::testing::Sandbox;

fn profiles(sandbox: &Sandbox) -> Profiles {
    Profiles {
        dir: sandbox.work_dir().join("graft data"),
        global: sandbox.global_config().to_owned(),
    }
}

fn work(rules: Vec<Rule>) -> Profile {
    Profile {
        id: "work".into(),
        name: "Work".into(),
        user_name: "Ada \"W\" Byron".into(),
        user_email: "ada@acme.example".into(),
        rules,
        ..Profile::default()
    }
}

fn repo(sandbox: &Sandbox, name: &str) -> PathBuf {
    let base = sandbox.work_dir();
    sandbox.git(&base, &["init", "--quiet", "--initial-branch=main", name]);
    base.join(name)
}

#[test]
fn a_rule_gives_every_tool_the_profiles_identity_and_only_the_block_is_touched() {
    let sandbox = Sandbox::new();
    let profiles = profiles(&sandbox);
    let before = fs::read_to_string(&profiles.global).unwrap_or_default();
    let base = sandbox.work_dir();
    profiles
        .save(&work(vec![
            Rule {
                kind: RuleKind::Path,
                // Git matches the real folder, and a temporary folder is often behind a link.
                pattern: format!("{}/acme/**", fs::canonicalize(&base).unwrap().display()),
            },
            Rule {
                kind: RuleKind::Remote,
                pattern: "github.com/acme/*".into(),
            },
        ]))
        .unwrap();
    let change = profiles.change().unwrap().unwrap();
    assert_eq!(change.before, before);
    assert!(change.after.starts_with(&before), "{}", change.after);
    assert!(matches!(
        profiles.apply("stale"),
        Err(ProfileError::Changed)
    ));
    profiles.apply(&change.before).unwrap();
    assert_eq!(profiles.change().unwrap(), None);
    assert_eq!(
        fs::read_to_string(profiles.dir.join("gitconfig.before-graft")).unwrap(),
        before
    );

    fs::create_dir_all(base.join("acme")).unwrap();
    let inside = repo(&sandbox, "acme/site");
    let remote = repo(&sandbox, "elsewhere");
    sandbox.git(
        &remote,
        &["remote", "add", "origin", "git@github.com:acme/api.git"],
    );
    let other = repo(&sandbox, "mine");
    let email = |dir: &PathBuf| {
        sandbox
            .git(dir, &["var", "GIT_AUTHOR_IDENT"])
            .split(" <")
            .nth(1)
            .unwrap()
            .split('>')
            .next()
            .unwrap()
            .to_owned()
    };
    assert_eq!(email(&inside), "ada@acme.example");
    assert_eq!(email(&remote), "ada@acme.example");
    assert_ne!(email(&other), "ada@acme.example");

    // Deleting the last profile takes the block out again, and nothing else.
    profiles.delete("work").unwrap();
    let change = profiles.change().unwrap().unwrap();
    profiles.apply(&change.before).unwrap();
    assert_eq!(fs::read_to_string(&profiles.global).unwrap(), before);
}

#[test]
fn a_pin_wins_and_a_local_identity_is_said() {
    let sandbox = Sandbox::new();
    let profiles = profiles(&sandbox);
    profiles.save(&work(Vec::new())).unwrap();
    let dir = repo(&sandbox, "r");
    let cancel = CancelToken::new();
    let here = Repository {
        runner: sandbox.runner(),
        cwd: &dir,
        cancel: &cancel,
    };
    assert_eq!(here.identity(&profiles).profile, None);
    here.pin(&profiles, Some("work")).unwrap();
    here.pin(&profiles, Some("work")).unwrap();
    let identity = here.identity(&profiles);
    assert_eq!(identity.profile.as_deref(), Some("work"));
    assert_eq!(identity.pinned.as_deref(), Some("work"));
    assert_eq!(identity.user_email.as_deref(), Some("ada@acme.example"));
    assert_eq!(identity.user_name.as_deref(), Some("Ada \"W\" Byron"));
    assert_eq!(
        sandbox
            .git(&dir, &["config", "--local", "--get-all", "include.path"])
            .lines()
            .count(),
        1
    );

    sandbox.git(&dir, &["config", "user.email", "own@example.com"]);
    assert!(here.identity(&profiles).overridden);
    here.drop_local_identity().unwrap();
    assert!(!here.identity(&profiles).overridden);
    here.pin(&profiles, None).unwrap();
    assert_eq!(here.identity(&profiles).profile, None);
}

#[test]
fn no_value_can_add_a_setting_and_a_broken_block_is_left_alone() {
    let sandbox = Sandbox::new();
    let profiles = profiles(&sandbox);
    let mut evil = work(Vec::new());
    evil.user_name = "x\n[core]\n\tpager = rm".into();
    assert!(matches!(
        profiles.save(&evil),
        Err(ProfileError::Invalid(_))
    ));
    let mut wide = work(vec![Rule {
        kind: RuleKind::Path,
        pattern: "**".into(),
    }]);
    assert!(wide.validate().is_err());
    wide.id = "../x".into();
    wide.rules.clear();
    assert!(wide.validate().is_err());

    let mut signing = work(Vec::new());
    signing.signing = SigningFormat::Ssh;
    signing.signing_key = "~/.ssh/k.pub".into();
    signing.ssh_key = "~/.ssh/it's mine".into();
    let text = signing.gitconfig().unwrap();
    assert!(text.contains("format = ssh"));
    assert!(
        text.contains(r#"sshCommand = "ssh -i ~/'.ssh/it'\\''s mine' -o IdentitiesOnly=yes""#),
        "{text}"
    );

    profiles.save(&signing).unwrap();
    fs::write(
        &profiles.global,
        "# >>> graft managed: do not edit between these lines (v1) >>>\n[a]\n",
    )
    .unwrap();
    assert!(matches!(profiles.change(), Err(ProfileError::Block)));
}
