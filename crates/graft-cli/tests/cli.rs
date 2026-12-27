// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The built `graft` binary against throwaway repositories and a sandboxed home.

use std::path::Path;
use std::process::Command;

use graft_core::testing::Sandbox;
use serde_json::Value;

fn graft(sandbox: &Sandbox, cwd: &Path, args: &[&str]) -> (i32, String, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_graft"));
    command.current_dir(cwd).args(args);
    for name in sandbox.removed_env() {
        command.env_remove(name);
    }
    command.envs(sandbox.env());
    let out = command.output().unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn whoami_and_doctor_say_who_commits_here() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("who");
    let (code, out, err) = graft(&sandbox, repo.path(), &["whoami", "--json"]);
    assert_eq!(code, 0, "{err}");
    let found: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(found["version"], 1);
    assert_eq!(found["userEmail"]["value"], "test@example.invalid");
    assert_eq!(found["profile"], Value::Null);

    let (code, out, _) = graft(&sandbox, repo.path(), &["doctor"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("ok   identity"), "{out}");
}

#[test]
fn guard_blocks_a_staged_token_without_showing_it_and_snapshot_keeps_the_state() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("guarded");
    repo.commit("init", |t| t.file("a.txt", "one\n"));
    // Built at run time, so no scanner reads this file as holding a token.
    let token = format!("ghp_{}", "a1B2c3D4e5".repeat(4));
    std::fs::write(repo.path().join("k.txt"), format!("token = {token}\n")).unwrap();
    repo.git(&["add", "k.txt"]);

    let (code, out, err) = graft(&sandbox, repo.path(), &["guard", "--staged"]);
    assert_eq!(code, 3, "{out}{err}");
    assert!(out.starts_with("BLOCK k.txt:1"), "{out}");
    assert!(!out.contains(&token) && !err.contains(&token));

    let (code, out, _) = graft(&sandbox, repo.path(), &["snapshot", "-m", "before"]);
    assert_eq!(code, 0);
    assert!(out.starts_with("snapshot "), "{out}");
}

#[test]
fn a_wrong_call_exits_2_and_a_folder_without_git_exits_1() {
    let sandbox = Sandbox::new();
    let base = sandbox.work_dir();
    assert_eq!(graft(&sandbox, &base, &["guard"]).0, 2);
    assert_eq!(graft(&sandbox, &base, &["nothing"]).0, 2);
    let (code, _, err) = graft(&sandbox, &base, &["whoami", "--json"]);
    assert_eq!(code, 1);
    assert!(serde_json::from_str::<Value>(&err).unwrap()["error"].is_string());
}
