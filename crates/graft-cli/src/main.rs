// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! `graft` (CLI): what only Graft can tell or do, for a terminal and for agents. It reads the repository's
//! profile and never changes one, never edits `~/.gitconfig`, and prints no secret.

use std::collections::HashSet;
use std::path::PathBuf;
use std::process::ExitCode;

use graft_core::git::{CancelToken, GitCommand, GitRunner};
use graft_core::guard::{check_staged, GuardConfig, Severity};
use graft_core::history::{History, Options};
use graft_core::profile::{self, Profiles, Repository};
use graft_core::session::RepoPaths;
use graft_core::ssh::{Ssh, Tested};
use serde_json::{json, Value};

/// The shape of `--json` output.
const JSON_VERSION: u32 = 1;
const BLOCKED: u8 = 3;
const USAGE: &str = "usage: graft [-C <path>] <command> [--json]
  whoami                      the profile and identity that apply here
  doctor                      what other tools will use here
  guard --staged              check what is staged before a commit (exit 3 when blocked)
  snapshot [-m <label>] [--quiet]
                              take a local history snapshot now";

enum Failure {
    Usage(String),
    Other(String),
}

fn other(error: impl std::fmt::Display) -> Failure {
    Failure::Other(error.to_string())
}

#[derive(Default)]
struct Args {
    folder: Option<PathBuf>,
    command: String,
    json: bool,
    staged: bool,
    quiet: bool,
    message: Option<String>,
}

fn parse(mut given: impl Iterator<Item = String>) -> Result<Args, Failure> {
    let mut args = Args::default();
    let value = |given: &mut dyn Iterator<Item = String>, flag: &str| {
        given
            .next()
            .ok_or_else(|| Failure::Usage(format!("{flag} needs a value")))
    };
    while let Some(arg) = given.next() {
        match arg.as_str() {
            "-C" => args.folder = Some(value(&mut given, "-C")?.into()),
            "-m" => args.message = Some(value(&mut given, "-m")?),
            "--json" => args.json = true,
            "--staged" => args.staged = true,
            "--quiet" => args.quiet = true,
            "-h" | "--help" => args.command = "help".into(),
            "-V" | "--version" => args.command = "version".into(),
            name if args.command.is_empty() && !name.starts_with('-') => args.command = name.into(),
            other => return Err(Failure::Usage(format!("unknown argument {other}"))),
        }
    }
    Ok(args)
}

struct Here {
    runner: GitRunner,
    cancel: CancelToken,
    paths: RepoPaths,
}

impl Here {
    fn open(folder: PathBuf) -> Result<Self, Failure> {
        let runner = GitRunner::new("git");
        let cancel = CancelToken::new();
        let command = GitCommand::read([
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-dir",
            "--git-common-dir",
        ]);
        let out = runner.run(&command, &folder, &cancel).map_err(other)?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let mut lines = text.lines().map(PathBuf::from);
        let (Some(top_level), Some(git_dir), Some(common_dir)) =
            (lines.next(), lines.next(), lines.next())
        else {
            return Err(other("not inside a working tree"));
        };
        Ok(Here {
            runner,
            cancel,
            paths: RepoPaths {
                top_level,
                git_dir,
                common_dir,
            },
        })
    }

    fn repository(&self) -> Repository<'_> {
        Repository {
            runner: &self.runner,
            cwd: &self.paths.top_level,
            cancel: &self.cancel,
        }
    }

    fn config(&self, args: &[&str]) -> Option<String> {
        let command = GitCommand::read(["config", "--includes"].iter().chain(args).copied());
        let out = self
            .runner
            .run(&command, &self.paths.top_level, &self.cancel)
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout).trim_end().to_owned();
        (!text.is_empty()).then_some(text)
    }

    /// A setting and the file it comes from.
    fn sourced(&self, key: &str) -> Value {
        match self.config(&["--show-origin", "--get", key]) {
            Some(line) => match line.split_once('\t') {
                Some((origin, value)) => json!({
                    "value": value,
                    "from": origin.strip_prefix("file:").unwrap_or(origin),
                }),
                None => Value::Null,
            },
            None => Value::Null,
        }
    }
}

fn profiles() -> Result<Profiles, Failure> {
    Profiles::at_home().ok_or_else(|| other("could not find your home folder"))
}

fn whoami(here: &Here) -> Result<Value, Failure> {
    let profiles = profiles()?;
    let identity = here.repository().identity(&profiles);
    let name = identity
        .profile
        .as_deref()
        .and_then(|id| profiles.get(id).ok())
        .map(|p| p.name);
    Ok(json!({
        "profile": identity.profile,
        "profileName": name,
        "pinned": identity.pinned.is_some(),
        "userName": here.sourced("user.name"),
        "userEmail": here.sourced("user.email"),
        "signingKey": here.sourced("user.signingkey"),
        "sshCommand": here.sourced("core.sshCommand"),
    }))
}

fn say_whoami(found: &Value) {
    let profile = found["profileName"].as_str();
    let pinned = if found["pinned"] == true {
        ", pinned"
    } else {
        ""
    };
    println!(
        "profile: {}{pinned}",
        profile.unwrap_or("none (your own git config)")
    );
    for (label, key) in [
        ("name", "userName"),
        ("email", "userEmail"),
        ("signing key", "signingKey"),
        ("ssh command", "sshCommand"),
    ] {
        match (found[key]["value"].as_str(), found[key]["from"].as_str()) {
            (Some(value), Some(from)) => println!("{label}: {value}  ({from})"),
            _ => println!("{label}: not set"),
        }
    }
}

/// The host of an SSH remote (`git@host:path`, `ssh://git@host/path`).
fn ssh_host(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("ssh://git@")
        .or_else(|| url.strip_prefix("git@"))?;
    rest.split([':', '/']).next()
}

fn doctor(here: &Here) -> Result<Value, Failure> {
    let profiles = profiles()?;
    let identity = here.repository().identity(&profiles);
    let mut checks = Vec::new();
    let mut check = |name: &str, ok: bool, said: String| {
        checks.push(json!({ "check": name, "ok": ok, "message": said }));
    };
    match (&identity.user_name, &identity.user_email) {
        (Some(name), Some(email)) => check("identity", true, format!("{name} <{email}>")),
        _ => check(
            "identity",
            false,
            "no name and email: a commit would fail".into(),
        ),
    }
    if identity.overridden {
        check(
            "local config",
            false,
            "this repository's own user.name or user.email beat the profile's".into(),
        );
    }
    let set: Vec<&str> = [
        "GIT_AUTHOR_NAME",
        "GIT_AUTHOR_EMAIL",
        "GIT_COMMITTER_NAME",
        "GIT_COMMITTER_EMAIL",
        "GIT_SSH_COMMAND",
    ]
    .into_iter()
    .filter(|name| std::env::var_os(name).is_some())
    .collect();
    if !set.is_empty() {
        check(
            "environment",
            false,
            format!("{} override the git config", set.join(", ")),
        );
    }
    if profiles.change().map_err(other)?.is_some() {
        check(
            "profile rules",
            false,
            "not all written to ~/.gitconfig: open Profiles in Graft".into(),
        );
    }
    let origin = here.config(&["--get", "remote.origin.url"]);
    if let Some(host) = origin.as_deref().and_then(ssh_host) {
        let home = profile::home().ok_or_else(|| other("could not find your home folder"))?;
        let ssh = Ssh::new(home, std::env::current_exe().map_err(other)?);
        let key = identity
            .profile
            .as_deref()
            .and_then(|id| profiles.get(id).ok())
            .map(|p| p.ssh_key)
            .filter(|k| !k.is_empty())
            .map(|k| expand(&k, &ssh.home));
        let (ok, said) = match ssh.test(host, key.as_deref()).map_err(other)? {
            Tested::Authenticated(login) => (
                true,
                login.map_or_else(
                    || format!("{host} lets you in"),
                    |l| format!("{host} knows you as {l}"),
                ),
            ),
            Tested::UnknownHost => (false, format!("{host} is not a trusted host yet")),
            Tested::Denied => (false, format!("{host} refused the key")),
            Tested::Failed(said) => (false, said),
        };
        check("ssh", ok, said);
    }
    let ok = checks.iter().all(|c| c["ok"] == true);
    Ok(json!({ "ok": ok, "checks": checks }))
}

fn expand(path: &str, home: &std::path::Path) -> PathBuf {
    path.strip_prefix("~/")
        .map_or_else(|| PathBuf::from(path), |rest| home.join(rest))
}

fn guard(here: &Here) -> Result<Value, Failure> {
    let report = check_staged(
        &here.runner,
        &here.paths.top_level,
        &GuardConfig::default(),
        &HashSet::new(),
        &here.cancel,
    )
    .map_err(other)?;
    let findings: Vec<Value> = report
        .findings
        .iter()
        .map(|f| {
            json!({
                "rule": f.rule,
                "blocks": f.severity == Severity::Block,
                "path": f.path.display().to_string(),
                "line": f.line,
                "match": f.masked,
                "message": f.message,
            })
        })
        .collect();
    Ok(json!({ "blocked": report.blocks(), "findings": findings }))
}

fn snapshot(here: &Here, label: Option<&str>) -> Result<Value, Failure> {
    let history = History {
        runner: &here.runner,
        paths: &here.paths,
        cancel: &here.cancel,
        options: Options::default(),
    };
    let entry = history.take("cli", label).map_err(other)?;
    Ok(json!({ "snapshot": entry.map(|e| e.id) }))
}

fn run() -> Result<u8, Failure> {
    let args = parse(std::env::args().skip(1))?;
    match args.command.as_str() {
        "help" | "" => {
            println!("{USAGE}");
            return Ok(0);
        }
        "version" => {
            println!("graft {}", env!("CARGO_PKG_VERSION"));
            return Ok(0);
        }
        "whoami" | "doctor" | "guard" | "snapshot" => {}
        unknown => return Err(Failure::Usage(format!("unknown command {unknown}"))),
    }
    if args.command == "guard" && !args.staged {
        return Err(Failure::Usage("guard needs --staged".into()));
    }
    let folder = match args.folder {
        Some(folder) => folder,
        None => std::env::current_dir().map_err(other)?,
    };
    let here = Here::open(folder)?;
    let (mut found, code) = match args.command.as_str() {
        "whoami" => (whoami(&here)?, 0),
        "doctor" => {
            let found = doctor(&here)?;
            let code = u8::from(found["ok"] != true);
            (found, code)
        }
        "guard" => {
            let found = guard(&here)?;
            let code = if found["blocked"] == true { BLOCKED } else { 0 };
            (found, code)
        }
        _ => (snapshot(&here, args.message.as_deref())?, 0),
    };
    if args.json {
        found["version"] = json!(JSON_VERSION);
        println!("{found}");
        return Ok(code);
    }
    match args.command.as_str() {
        "whoami" => say_whoami(&found),
        "doctor" => {
            for check in found["checks"].as_array().into_iter().flatten() {
                let mark = if check["ok"] == true { "ok" } else { "FAIL" };
                println!(
                    "{mark:4} {}: {}",
                    check["check"].as_str().unwrap_or(""),
                    check["message"].as_str().unwrap_or("")
                );
            }
        }
        "guard" => {
            let findings = found["findings"].as_array().cloned().unwrap_or_default();
            if findings.is_empty() {
                println!("nothing found");
            }
            for f in findings {
                let kind = if f["blocks"] == true { "BLOCK" } else { "warn" };
                let line = f["line"]
                    .as_u64()
                    .map_or(String::new(), |l| format!(":{l}"));
                println!(
                    "{kind} {}{line}: {}",
                    f["path"].as_str().unwrap_or(""),
                    f["message"].as_str().unwrap_or("")
                );
            }
        }
        _ if !args.quiet => match found["snapshot"].as_str() {
            Some(id) => println!("snapshot {id}"),
            None => println!("nothing changed since the last snapshot"),
        },
        _ => {}
    }
    Ok(code)
}

fn main() -> ExitCode {
    let json = std::env::args().any(|a| a == "--json");
    let (code, message) = match run() {
        Ok(code) => return ExitCode::from(code),
        Err(Failure::Usage(message)) => (2, format!("{message}\n{USAGE}")),
        Err(Failure::Other(message)) => (1, message),
    };
    if json {
        eprintln!("{}", json!({ "version": JSON_VERSION, "error": message }));
    } else {
        eprintln!("graft: {message}");
    }
    ExitCode::from(code)
}
