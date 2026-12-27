// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! SSH setup (SSH, ADR-12) through the system's OpenSSH: list and make keys, add one to the agent, trust a
//! host key and test a connection. Graft never reimplements SSH and never turns host key checking off.
//!
//! A passphrase is never an argument. OpenSSH asks for it through `SSH_ASKPASS`, which points at Graft itself,
//! and the answer travels in the environment of that one child process (see [`ASKPASS_ENV`]).

use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Holds the passphrase for the askpass run of Graft's own binary.
pub const ASKPASS_ENV: &str = "GRAFT_ASKPASS";
/// GitHub's published ed25519 host key fingerprint.
const GITHUB_ED25519: &str = "SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU";
const PATIENCE: Duration = Duration::from_secs(30);

#[derive(Debug, thiserror::Error)]
pub enum SshError {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("could not run {0}; is OpenSSH installed?")]
    Missing(&'static str),
    #[error("{0} did not answer in time")]
    Slow(&'static str),
    #[error("{0}")]
    Failed(String),
    #[error("could not read or write in your .ssh folder: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    /// The private key's file.
    pub path: PathBuf,
    pub public: String,
    pub kind: String,
    pub fingerprint: String,
    pub comment: String,
    pub in_agent: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Tested {
    /// The server knows the key; the name it greeted, when it says one.
    Authenticated(Option<String>),
    UnknownHost,
    Denied,
    Failed(String),
}

#[derive(Debug, PartialEq, Eq)]
pub struct HostKey {
    /// The line for `known_hosts`.
    pub line: String,
    pub fingerprint: String,
    /// Compared with the provider's published fingerprint; `None` for a host Graft knows none of.
    pub verified: Option<bool>,
}

/// The programs and places SSH setup works with.
pub struct Ssh {
    pub home: PathBuf,
    /// What OpenSSH runs to ask for a passphrase.
    pub askpass: PathBuf,
    pub ssh: PathBuf,
    pub keygen: PathBuf,
    pub add: PathBuf,
    pub keyscan: PathBuf,
    /// The agent's socket; `None` leaves what the environment has, an empty value takes it away.
    pub agent: Option<OsString>,
}

struct Ran {
    ok: bool,
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn checked_host(host: &str) -> Result<&str, SshError> {
    let fine = !host.is_empty()
        && host.len() <= 253
        && !host.starts_with('-')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    fine.then_some(host)
        .ok_or(SshError::Invalid("not a host name"))
}

/// The last lines of what a program said.
fn tail(text: &str) -> String {
    let lines: Vec<&str> = text.trim().lines().collect();
    lines[lines.len().saturating_sub(4)..].join("\n")
}

/// `256 SHA256:… comment (ED25519)`.
fn fingerprint_line(line: &str) -> Option<(String, String, String)> {
    let (_, rest) = line.trim().split_once(' ')?;
    let (fingerprint, rest) = rest.split_once(' ')?;
    let (comment, kind) = rest.rsplit_once(" (")?;
    Some((
        fingerprint.to_owned(),
        comment.to_owned(),
        kind.trim_end_matches(')').to_owned(),
    ))
}

impl Ssh {
    pub fn new(home: PathBuf, askpass: PathBuf) -> Self {
        Ssh {
            home,
            askpass,
            ssh: "ssh".into(),
            keygen: "ssh-keygen".into(),
            add: "ssh-add".into(),
            keyscan: "ssh-keyscan".into(),
            agent: None,
        }
    }

    fn folder(&self) -> PathBuf {
        self.home.join(".ssh")
    }

    fn run(
        &self,
        name: &'static str,
        mut command: Command,
        secret: Option<&str>,
        input: Option<&str>,
    ) -> Result<Ran, SshError> {
        command
            .env("LC_ALL", "C")
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        match &self.agent {
            Some(socket) if socket.is_empty() => {
                command.env_remove("SSH_AUTH_SOCK");
            }
            Some(socket) => {
                command.env("SSH_AUTH_SOCK", socket);
            }
            None => {}
        }
        if let Some(secret) = secret {
            command
                .env("SSH_ASKPASS", &self.askpass)
                .env("SSH_ASKPASS_REQUIRE", "force")
                .env(ASKPASS_ENV, secret);
        }
        let mut child = command.spawn().map_err(|_| SshError::Missing(name))?;
        if let (Some(input), Some(mut pipe)) = (input, child.stdin.take()) {
            pipe.write_all(input.as_bytes())?;
        }
        let until = Instant::now() + PATIENCE;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if Instant::now() > until {
                let _ = child.kill();
                let _ = child.wait();
                return Err(SshError::Slow(name));
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        // Each of these programs says a few lines at most, so they wait in the pipes until now.
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        if let Some(mut pipe) = child.stdout.take() {
            pipe.read_to_end(&mut stdout)?;
        }
        if let Some(mut pipe) = child.stderr.take() {
            pipe.read_to_end(&mut stderr)?;
        }
        Ok(Ran {
            ok: status.success(),
            code: status.code(),
            stdout: String::from_utf8_lossy(&stdout).into_owned(),
            stderr: String::from_utf8_lossy(&stderr).into_owned(),
        })
    }

    /// The keys of `~/.ssh` that have a public file, with whether the agent holds each.
    pub fn keys(&self) -> Result<Vec<Key>, SshError> {
        let entries = match fs::read_dir(self.folder()) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut list = Command::new(&self.add);
        list.arg("-l");
        // No agent, or an empty one, holds nothing.
        let held: Vec<String> = match self.run("ssh-add", list, None, None) {
            Ok(ran) if ran.ok => ran
                .stdout
                .lines()
                .filter_map(|l| fingerprint_line(l).map(|f| f.0))
                .collect(),
            _ => Vec::new(),
        };
        let mut keys = Vec::new();
        for entry in entries {
            let public = entry?.path();
            if public.extension() != Some("pub".as_ref()) {
                continue;
            }
            let mut command = Command::new(&self.keygen);
            command.arg("-l").arg("-f").arg(&public);
            let ran = self.run("ssh-keygen", command, None, None)?;
            let Some((fingerprint, comment, kind)) = ran.stdout.lines().find_map(fingerprint_line)
            else {
                continue;
            };
            keys.push(Key {
                path: public.with_extension(""),
                public: fs::read_to_string(&public)?.trim().to_owned(),
                in_agent: held.contains(&fingerprint),
                kind,
                fingerprint,
                comment,
            });
        }
        keys.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(keys)
    }

    /// A new ed25519 key `graft_<name>_ed25519`; an existing file is never written over.
    pub fn generate(
        &self,
        name: &str,
        comment: &str,
        passphrase: &str,
    ) -> Result<PathBuf, SshError> {
        if !passphrase.is_empty() && passphrase.chars().count() < 5 {
            return Err(SshError::Invalid(
                "a passphrase needs at least 5 characters",
            ));
        }
        if passphrase
            .chars()
            .chain(comment.chars())
            .any(char::is_control)
        {
            return Err(SshError::Invalid("no line breaks here"));
        }
        let slug: String = name
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .take(32)
            .collect();
        let slug = slug.trim_matches('-');
        if slug.is_empty() {
            return Err(SshError::Invalid("a key needs a name"));
        }
        let folder = self.folder();
        fs::create_dir_all(&folder)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&folder, fs::Permissions::from_mode(0o700))?;
        }
        let path = (1..)
            .map(|n| match n {
                1 => folder.join(format!("graft_{slug}_ed25519")),
                n => folder.join(format!("graft_{slug}_ed25519_{n}")),
            })
            .find(|p| !p.exists() && !p.with_extension("pub").exists())
            .ok_or(SshError::Invalid("no free file name"))?;
        let mut command = Command::new(&self.keygen);
        command
            .args(["-q", "-t", "ed25519", "-C", comment, "-f"])
            .arg(&path);
        let ran = self.run("ssh-keygen", command, Some(passphrase), None)?;
        if !ran.ok {
            return Err(SshError::Failed(tail(&ran.stderr)));
        }
        Ok(path)
    }

    /// Adds one of [`Self::keys`] to the agent; macOS keeps its passphrase in the keychain.
    pub fn add_to_agent(&self, key: &Path, passphrase: &str) -> Result<(), SshError> {
        if !self.keys()?.iter().any(|k| k.path == key) {
            return Err(SshError::Invalid("not one of your keys"));
        }
        let mut command = Command::new(&self.add);
        if cfg!(target_os = "macos") {
            command.arg("--apple-use-keychain");
        }
        command.arg(key);
        let ran = self.run("ssh-add", command, Some(passphrase), None)?;
        if !ran.ok {
            let said = tail(&ran.stderr);
            return Err(SshError::Failed(if said.is_empty() {
                "the key was not added: check the passphrase and that an SSH agent runs".to_owned()
            } else {
                said
            }));
        }
        Ok(())
    }

    /// Whether `git@host` lets this key (or, with none, SSH as it is set up) in.
    pub fn test(&self, host: &str, key: Option<&Path>) -> Result<Tested, SshError> {
        let host = checked_host(host)?;
        let mut command = Command::new(&self.ssh);
        command.args(["-T", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10"]);
        command.args(["-o", "StrictHostKeyChecking=yes"]);
        if let Some(key) = key {
            command
                .arg("-i")
                .arg(key)
                .args(["-o", "IdentitiesOnly=yes"]);
        }
        command.arg(format!("git@{host}"));
        let ran = self.run("ssh", command, None, None)?;
        let said = format!("{}\n{}", ran.stdout, ran.stderr);
        // GitHub ends a good test with exit code 1: what it says counts.
        if said.contains("successfully authenticated") || said.contains("Welcome to GitLab") {
            let login = said
                .split_once("Hi ")
                .or_else(|| said.split_once("Welcome to GitLab, @"))
                .and_then(|(_, rest)| rest.split_once('!'))
                .map(|(name, _)| name.to_owned());
            return Ok(Tested::Authenticated(login));
        }
        Ok(if said.contains("Host key verification failed") {
            Tested::UnknownHost
        } else if said.contains("Permission denied") {
            Tested::Denied
        } else if ran.ok && ran.code == Some(0) {
            Tested::Authenticated(None)
        } else {
            Tested::Failed(tail(&said))
        })
    }

    fn fingerprint(&self, line: &str) -> Result<String, SshError> {
        let mut command = Command::new(&self.keygen);
        command.args(["-l", "-f", "-"]);
        let ran = self.run("ssh-keygen", command, None, Some(&format!("{line}\n")))?;
        ran.stdout
            .split_whitespace()
            .nth(1)
            .map(str::to_owned)
            .ok_or(SshError::Invalid("not a host key"))
    }

    fn host_key(&self, host: &str, line: String) -> Result<HostKey, SshError> {
        let fingerprint = self.fingerprint(&line)?;
        let verified = (host == "github.com").then(|| fingerprint == GITHUB_ED25519);
        Ok(HostKey {
            line,
            fingerprint,
            verified,
        })
    }

    /// Asks the host for its ed25519 key, to be shown before it is trusted.
    pub fn scan(&self, host: &str) -> Result<HostKey, SshError> {
        let host = checked_host(host)?;
        let mut command = Command::new(&self.keyscan);
        command.args(["-T", "10", "-t", "ed25519", host]);
        let ran = self.run("ssh-keyscan", command, None, None)?;
        let prefix = format!("{host} ssh-ed25519 ");
        let line = ran.stdout.lines().find(|l| l.starts_with(&prefix));
        let line = line.ok_or_else(|| SshError::Failed(format!("{host} gave no host key")))?;
        self.host_key(host, line.to_owned())
    }

    /// Writes the key the user saw to `known_hosts`. A key that contradicts the published one is refused.
    pub fn trust(&self, host: &str, line: &str) -> Result<(), SshError> {
        let host = checked_host(host)?;
        let blob = line.strip_prefix(&format!("{host} ssh-ed25519 "));
        let whole = blob.is_some_and(|b| {
            !b.is_empty()
                && b.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"+/=".contains(&c))
        });
        if !whole {
            return Err(SshError::Invalid("not a host key of that host"));
        }
        if self.host_key(host, line.to_owned())?.verified == Some(false) {
            return Err(SshError::Invalid(
                "this key does not match the one the provider publishes",
            ));
        }
        fs::create_dir_all(self.folder())?;
        let file = self.folder().join("known_hosts");
        let old = match fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        };
        if old.lines().any(|l| l == line) {
            return Ok(());
        }
        let gap = if old.is_empty() || old.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        let mut out = fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&file)?;
        writeln!(out, "{gap}{line}")?;
        Ok(())
    }
}
