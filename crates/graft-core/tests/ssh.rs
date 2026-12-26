// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! SSH setup with real `ssh-keygen` in a throwaway home and no agent; `ssh` and `ssh-keyscan` are stand-ins, so
//! no test reaches a server. Unix only: the stand-ins are shell scripts.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use graft_core::ssh::{Ssh, SshError, Tested};

fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    // On Linux a script cannot run while a child another test is starting still holds it open for writing
    // ("text file busy"). Run it until it starts; after that no one can hold it.
    let mut command = Command::new(&path);
    command.stdin(std::process::Stdio::null());
    while command
        .output()
        .is_err_and(|e| e.raw_os_error() == Some(libc::ETXTBSY))
    {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    path
}

fn ssh(dir: &Path) -> Ssh {
    let askpass = script(dir, "askpass", "printf '%s\\n' \"$GRAFT_ASKPASS\"");
    let mut ssh = Ssh::new(dir.join("home"), askpass);
    ssh.agent = Some("".into());
    ssh
}

#[test]
fn a_key_is_made_with_its_passphrase_and_no_file_is_written_over() {
    let dir = tempfile::tempdir().unwrap();
    let ssh = ssh(dir.path());
    let first = ssh
        .generate("Work", "ada@acme.example", "correct horse")
        .unwrap();
    let second = ssh.generate("Work", "second", "").unwrap();
    assert!(first.ends_with(".ssh/graft_work_ed25519"));
    assert!(second.ends_with(".ssh/graft_work_ed25519_2"));
    // Only the passphrase opens the first key.
    let opens = |passphrase: &str| {
        Command::new("ssh-keygen")
            .args(["-y", "-P", passphrase, "-f"])
            .arg(&first)
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(opens("correct horse"));
    assert!(!opens(""));

    let keys = ssh.keys().unwrap();
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0].comment, "ada@acme.example");
    assert_eq!(keys[0].kind, "ED25519");
    assert!(keys[0].fingerprint.starts_with("SHA256:"));
    assert!(keys[0].public.starts_with("ssh-ed25519 "));
    assert!(!keys[0].in_agent);
    assert!(matches!(
        ssh.generate("x", "c", "abc"),
        Err(SshError::Invalid(_))
    ));
    assert!(matches!(
        ssh.add_to_agent(Path::new("/etc/hosts"), ""),
        Err(SshError::Invalid(_))
    ));
}

#[test]
fn a_test_says_what_the_server_said() {
    let dir = tempfile::tempdir().unwrap();
    let mut ssh = ssh(dir.path());
    for (said, expected) in [
        (
            "Hi ada! You've successfully authenticated, but GitHub does not provide shell access.",
            Tested::Authenticated(Some("ada".into())),
        ),
        ("Host key verification failed.", Tested::UnknownHost),
        (
            "git@github.com: Permission denied (publickey).",
            Tested::Denied,
        ),
    ] {
        ssh.ssh = script(
            dir.path(),
            "ssh",
            &format!("cat >&2 <<'END'\n{said}\nEND\nexit 1"),
        );
        assert_eq!(ssh.test("github.com", None).unwrap(), expected);
    }
    assert!(matches!(
        ssh.test("-oProxyCommand=x", None),
        Err(SshError::Invalid(_))
    ));
}

#[test]
fn a_host_key_is_trusted_once_and_never_against_the_published_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut ssh = ssh(dir.path());
    let other = ssh.generate("host", "h", "").unwrap();
    let public = fs::read_to_string(other.with_extension("pub")).unwrap();
    let blob = public.split_whitespace().nth(1).unwrap().to_owned();
    ssh.keyscan = script(
        dir.path(),
        "keyscan",
        &format!("echo \"$5 ssh-ed25519 {blob}\""),
    );

    let key = ssh.scan("git.acme.example").unwrap();
    assert_eq!(key.verified, None);
    ssh.trust("git.acme.example", &key.line).unwrap();
    ssh.trust("git.acme.example", &key.line).unwrap();
    let known = fs::read_to_string(dir.path().join("home/.ssh/known_hosts")).unwrap();
    assert_eq!(known.lines().count(), 1);

    // The same key said to be GitHub's does not match what GitHub publishes.
    let fake = ssh.scan("github.com").unwrap();
    assert_eq!(fake.verified, Some(false));
    assert!(matches!(
        ssh.trust("github.com", &fake.line),
        Err(SshError::Invalid(_))
    ));
}
