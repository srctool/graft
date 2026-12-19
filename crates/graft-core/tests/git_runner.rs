// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! `GitRunner` against real `git` in temporary directories, with the developer's
//! own configuration kept out (AGENTS.md section 4).

use std::path::Path;

use graft_core::git::{CancelToken, GitCommand, GitError, GitRunner};
use tempfile::TempDir;

struct Sandbox {
    _home: TempDir,
    runner: GitRunner,
}

fn sandbox() -> Sandbox {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join("gitconfig");
    std::fs::write(
        &config,
        "[user]\n\tname = Test\n\temail = test@example.invalid\n[init]\n\tdefaultBranch = main\n",
    )
    .unwrap();
    let runner = GitRunner::default()
        .with_env("HOME", home.path())
        .with_env("USERPROFILE", home.path())
        .with_env("XDG_CONFIG_HOME", home.path().join("xdg"))
        .with_env("GIT_CONFIG_GLOBAL", &config)
        .with_env("GIT_CONFIG_NOSYSTEM", "1")
        .without_env("SSH_AUTH_SOCK");
    Sandbox {
        _home: home,
        runner,
    }
}

fn run(s: &Sandbox, cwd: &Path, args: &[&str]) -> Result<graft_core::git::GitOutput, GitError> {
    s.runner
        .run(&GitCommand::read(args), cwd, &CancelToken::new())
}

#[test]
fn reads_machine_readable_output_as_raw_bytes() {
    let s = sandbox();
    let dir = tempfile::tempdir().unwrap();
    run(&s, dir.path(), &["init", "-q"]).unwrap();
    std::fs::write(dir.path().join("a.txt"), "x").unwrap();

    let out = run(&s, dir.path(), &["status", "--porcelain=v2", "-z"]).unwrap();
    assert_eq!(out.stdout, b"? a.txt\0");
}

#[test]
fn non_ascii_paths_are_not_quoted() {
    let s = sandbox();
    let dir = tempfile::tempdir().unwrap();
    run(&s, dir.path(), &["init", "-q"]).unwrap();
    std::fs::write(dir.path().join("caf\u{e9}.txt"), "x").unwrap();

    // Without -z, core.quotepath=false keeps the name as plain bytes.
    let out = run(&s, dir.path(), &["status", "--porcelain=v1"]).unwrap();
    assert_eq!(out.stdout, "?? caf\u{e9}.txt\n".as_bytes());
}

#[test]
fn argv_is_not_interpreted_by_a_shell() {
    let s = sandbox();
    let dir = tempfile::tempdir().unwrap();
    run(&s, dir.path(), &["init", "-q"]).unwrap();
    let nasty = "a; touch pwned $(id) `id` 'q' \"d\"";
    run(&s, dir.path(), &["config", "test.value", nasty]).unwrap();

    let out = run(&s, dir.path(), &["config", "--get", "test.value"]).unwrap();
    assert_eq!(out.stdout, format!("{nasty}\n").as_bytes());
    assert!(!dir.path().join("pwned").exists());
}

#[test]
fn locale_is_c_and_prompting_is_off() {
    let s = sandbox();
    let dir = tempfile::tempdir().unwrap();
    // `git var` doesn't show the environment, so ask a child through an alias.
    let runner = s.runner.clone().with_env("LC_ALL", "de_DE.UTF-8");
    let cmd = GitCommand::read([
        "-c",
        "alias.show-env=!echo \"$LC_ALL|$GIT_TERMINAL_PROMPT|$GIT_OPTIONAL_LOCKS\"",
        "show-env",
    ]);
    if cfg!(unix) {
        let out = runner.run(&cmd, dir.path(), &CancelToken::new()).unwrap();
        assert_eq!(out.stdout, b"C|0|0\n");

        let write = GitCommand::write([
            "-c",
            "alias.show-env=!echo \"$GIT_OPTIONAL_LOCKS\"",
            "show-env",
        ]);
        let out = runner.run(&write, dir.path(), &CancelToken::new()).unwrap();
        assert_eq!(out.stdout, b"\n", "writes keep optional locks");
    }
}

#[test]
fn failure_keeps_argv_exit_code_and_stderr() {
    let s = sandbox();
    let dir = tempfile::tempdir().unwrap();
    let err = run(&s, dir.path(), &["rev-parse", "--verify", "nope"]).unwrap_err();
    match err {
        GitError::Failed { args, code, stderr } => {
            assert!(args.iter().any(|a| a == "nope"));
            assert_eq!(code, Some(128));
            assert!(!stderr.is_empty());
        }
        other => panic!("expected Failed, got {other:?}"),
    }
}

#[test]
fn missing_program_is_a_spawn_error() {
    let dir = tempfile::tempdir().unwrap();
    let err = GitRunner::new("graft-no-such-git")
        .run(
            &GitCommand::read(["--version"]),
            dir.path(),
            &CancelToken::new(),
        )
        .unwrap_err();
    assert!(matches!(err, GitError::Spawn(_)), "{err:?}");
}

#[test]
fn stdin_is_written_and_closed() {
    let s = sandbox();
    let dir = tempfile::tempdir().unwrap();
    run(&s, dir.path(), &["init", "-q"]).unwrap();
    let out = s
        .runner
        .run(
            &GitCommand::write(["hash-object", "--stdin"]).with_input("hello\n"),
            dir.path(),
            &CancelToken::new(),
        )
        .unwrap();
    assert_eq!(out.stdout, b"ce013625030ba8dba906f756967f9e9ca394464a\n");
}

#[test]
fn already_cancelled_token_does_not_start_git() {
    let s = sandbox();
    let dir = tempfile::tempdir().unwrap();
    let token = CancelToken::new();
    token.cancel();
    let err = s
        .runner
        .run(&GitCommand::read(["--version"]), dir.path(), &token)
        .unwrap_err();
    assert!(matches!(err, GitError::Cancelled));
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::time::{Duration, Instant};

    /// A git command that runs `script` under `sh`, through an alias.
    fn shell(script: &str) -> GitCommand {
        GitCommand::read([
            "-c".to_owned(),
            format!("alias.t=!{script}"),
            "t".to_owned(),
        ])
    }

    #[test]
    fn big_stdout_and_stderr_are_read_concurrently() {
        let s = sandbox();
        let dir = tempfile::tempdir().unwrap();
        // 1 MB on each pipe, stderr first: a reader that drains one pipe and then
        // the other deadlocks, because the pipe buffer is 64 KB at most.
        let cmd = shell("head -c 1000000 /dev/zero >&2; head -c 1000000 /dev/zero");
        let started = Instant::now();
        let out = s.runner.run(&cmd, dir.path(), &CancelToken::new()).unwrap();
        assert_eq!(out.stdout.len(), 1_000_000);
        assert_eq!(out.stderr.len(), 1_000_000);
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    fn alive(pid: i32) -> bool {
        // SAFETY: signal 0 only checks that the process exists.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    #[test]
    fn cancel_kills_the_whole_process_tree() {
        let s = sandbox();
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("grandchild.pid");
        // sh -> sleep (a grandchild of the runner) that outlives a plain kill of git.
        let cmd = shell(&format!(
            "sleep 60 & echo $! > '{}'; wait",
            pidfile.display()
        ));

        let token = CancelToken::new();
        let canceller = {
            let token = token.clone();
            let pidfile = pidfile.clone();
            std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(10);
                while !pidfile.exists()
                    || std::fs::read_to_string(&pidfile).unwrap().trim().is_empty()
                {
                    assert!(Instant::now() < deadline, "grandchild never started");
                    std::thread::sleep(Duration::from_millis(10));
                }
                token.cancel();
            })
        };

        let started = Instant::now();
        let err = s.runner.run(&cmd, dir.path(), &token).unwrap_err();
        canceller.join().unwrap();
        assert!(matches!(err, GitError::Cancelled), "{err:?}");
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "cancel must not wait for sleep"
        );

        let pid: i32 = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        // Give the kernel a moment to reap.
        let deadline = Instant::now() + Duration::from_secs(5);
        while alive(pid) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!alive(pid), "grandchild {pid} survived the cancel");
    }
}
