// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Git's configuration with where each value comes from (Git Config Editor), and the edits Graft makes to the
//! global, local and worktree files. It goes through `git config`; the system file and Graft's managed block in
//! the global one are never changed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::git::{CancelToken, GitCommand, GitError, GitRunner};

const BEGIN: &str = "# >>> graft managed";
const END: &str = "# <<< graft managed";
const HIDDEN: &str = "••••••";

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error("{0}")]
    Invalid(String),
    #[error("Graft keeps that part of the file for profiles: change it in Profiles")]
    Managed,
    #[error("this repository has no worktree config yet")]
    NoWorktreeConfig,
    #[error("could not read the config file: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    System,
    Global,
    Local,
    Worktree,
}

impl Scope {
    pub fn name(self) -> &'static str {
        match self {
            Scope::System => "system",
            Scope::Global => "global",
            Scope::Local => "local",
            Scope::Worktree => "worktree",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "system" => Some(Scope::System),
            "global" => Some(Scope::Global),
            "local" => Some(Scope::Local),
            "worktree" => Some(Scope::Worktree),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub scope: Scope,
    /// The file it is in, as git names it.
    pub origin: String,
    pub key: String,
    /// `None` for a key written without `=`.
    pub value: Option<String>,
    /// The value holds a password and is not the one in the file.
    pub masked: bool,
    /// A later file sets the same key.
    pub overridden: bool,
    /// Whether Graft offers to change it here.
    pub editable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Include {
    /// The `includeIf` condition; `None` for a plain `include`.
    pub condition: Option<String>,
    pub path: String,
    /// The file it is written in.
    pub origin: String,
    /// Whether git reads it here.
    pub applies: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hook {
    pub name: String,
    pub runs: bool,
    /// The hook manager that wrote it, when it says.
    pub manager: Option<&'static str>,
}

/// What Graft knows about a key: its type and what it does, in our words.
pub fn known(key: &str) -> Option<(&'static str, &'static str)> {
    Some(match key {
        "user.name" => ("text", "The name new commits are made under."),
        "user.email" => ("text", "The email address new commits are made under."),
        "user.signingkey" => ("text", "The key commits and tags are signed with."),
        "commit.gpgsign" => ("bool", "Sign every commit."),
        "tag.gpgsign" => ("bool", "Sign every tag."),
        "gpg.format" => ("text", "How to sign: openpgp, x509 or ssh."),
        "init.defaultbranch" => ("text", "The first branch of a new repository."),
        "core.autocrlf" => (
            "text",
            "Line endings on checkout and commit: true, false or input.",
        ),
        "core.eol" => ("text", "Line endings for text files: lf, crlf or native."),
        "core.filemode" => ("bool", "Notice a change of a file's executable bit."),
        "core.ignorecase" => ("bool", "Treat names that differ only in case as one."),
        "core.editor" => ("program", "The editor git opens for messages."),
        "core.pager" => ("program", "The program long output is shown in."),
        "core.sshcommand" => ("program", "The ssh command used for remotes."),
        "core.hookspath" => ("path", "Where hooks are read from."),
        "core.excludesfile" => ("path", "Ignore patterns for all your repositories."),
        "core.fsmonitor" => ("program", "A watcher that tells git which files changed."),
        "pull.rebase" => (
            "text",
            "Rebase instead of merging on pull: true, false or merges.",
        ),
        "pull.ff" => (
            "text",
            "Whether a pull may only fast-forward: only, true or false.",
        ),
        "push.default" => ("text", "What a push without a branch sends."),
        "push.autosetupremote" => ("bool", "Set the upstream on a branch's first push."),
        "fetch.prune" => ("bool", "Drop remote branches that are gone on fetch."),
        "rebase.autostash" => ("bool", "Stash changes around a rebase."),
        "rebase.updaterefs" => ("bool", "Move stacked branches along in a rebase."),
        "merge.conflictstyle" => ("text", "How conflicts are written: merge, diff3 or zdiff3."),
        "diff.algorithm" => ("text", "myers, patience, minimal or histogram."),
        "rerere.enabled" => ("bool", "Remember how conflicts were resolved."),
        "gc.auto" => (
            "int",
            "Loose objects before git tidies up on its own; 0 turns it off.",
        ),
        "http.postbuffer" => ("int", "Bytes buffered when pushing over HTTP."),
        "extensions.worktreeconfig" => ("bool", "Let each working tree have settings of its own."),
        _ if key.starts_with("alias.") => ("program", "A shorthand for a git command."),
        _ => return None,
    })
}

/// `value` with a password taken out, and whether there was one.
fn mask(key: &str, value: &str) -> (String, bool) {
    let lower = key.to_ascii_lowercase();
    let secret = ["extraheader", "password", "token", "secret"]
        .iter()
        .any(|word| lower.rsplit('.').next().is_some_and(|k| k.contains(word)));
    if secret && !value.is_empty() {
        return (HIDDEN.to_owned(), true);
    }
    if let Some((scheme, rest)) = value.split_once("://") {
        let host_end = rest.find('/').unwrap_or(rest.len());
        if let Some(at) = rest[..host_end].rfind('@') {
            if let Some((user, _)) = rest[..at].split_once(':') {
                return (format!("{scheme}://{user}:{HIDDEN}{}", &rest[at..]), true);
            }
        }
    }
    (value.to_owned(), false)
}

/// `section.name` or `section.sub.name`, nothing git could read as an option.
fn check_key(key: &str) -> Result<(), ConfigError> {
    let section = |c: char| c.is_ascii_alphanumeric() || c == '-';
    let parts: Option<(&str, &str)> = key.split_once('.');
    let ok = !key.contains(['\0', '\n', '='])
        && parts.is_some_and(|(first, rest)| {
            let name = rest.rsplit('.').next().unwrap_or_default();
            !first.is_empty()
                && !first.starts_with('-')
                && first.chars().all(section)
                && name.starts_with(|c: char| c.is_ascii_alphabetic())
                && name.chars().all(section)
        });
    if ok {
        Ok(())
    } else {
        Err(ConfigError::Invalid(format!("`{key}` is not a config key")))
    }
}

fn check_value(key: &str, value: &str) -> Result<(), ConfigError> {
    if value.contains('\0') {
        return Err(ConfigError::Invalid("a value has no NUL byte".to_owned()));
    }
    let Some((kind, _)) = known(&key.to_ascii_lowercase()) else {
        return Ok(());
    };
    let ok = match kind {
        "bool" => ["true", "false", "yes", "no", "on", "off", "1", "0"]
            .contains(&value.to_ascii_lowercase().as_str()),
        "int" => value
            .trim_end_matches(['k', 'm', 'g', 'K', 'M', 'G'])
            .parse::<i64>()
            .is_ok(),
        _ => true,
    };
    if ok {
        Ok(())
    } else {
        Err(ConfigError::Invalid(format!("`{key}` takes a {kind}")))
    }
}

/// `scope NUL origin NUL key LF value NUL`, repeated.
fn parse(stdout: &[u8]) -> Vec<(Option<Scope>, String, String, Option<String>)> {
    let mut fields = stdout.split(|b| *b == 0);
    let mut out = Vec::new();
    while let (Some(scope), Some(origin), Some(pair)) =
        (fields.next(), fields.next(), fields.next())
    {
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        let origin = text(origin);
        let origin = origin.strip_prefix("file:").unwrap_or(&origin).to_owned();
        let pair = text(pair);
        let (key, value) = match pair.split_once('\n') {
            Some((key, value)) => (key.to_owned(), Some(value.to_owned())),
            None => (pair, None),
        };
        out.push((Scope::parse(&text(scope)), origin, key, value));
    }
    out
}

/// The managed block of a config file, markers included.
fn block(text: &str) -> Option<&str> {
    let start = text.find(BEGIN)?;
    let end = start + text[start..].find(END)?;
    Some(&text[start..end])
}

/// One value as git lists it: scope, file, key, value.
type Listed = (Scope, String, String, Option<String>);

pub struct Config<'a> {
    pub runner: &'a GitRunner,
    pub cwd: &'a Path,
    pub cancel: &'a CancelToken,
    /// The user's home, for `~/` in include paths.
    pub home: Option<PathBuf>,
}

impl Config<'_> {
    fn out(&self, command: GitCommand) -> Result<Vec<u8>, GitError> {
        Ok(self.runner.run(&command, self.cwd, self.cancel)?.stdout)
    }

    fn read(&self) -> Result<Vec<Listed>, ConfigError> {
        let command = GitCommand::read(["config", "--list", "--show-origin", "--show-scope", "-z"]);
        // What Graft itself passes on the command line is not the user's configuration.
        Ok(parse(&self.out(command)?)
            .into_iter()
            .filter_map(|(scope, origin, key, value)| Some((scope?, origin, key, value)))
            .collect())
    }

    /// Where `origin` is on disk: git names the repository's own files from the top of the working tree.
    fn file(&self, origin: &str) -> PathBuf {
        let path = Path::new(origin);
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.cwd.join(path)
        }
    }

    fn managed(&self, origin: &str) -> Option<String> {
        let text = std::fs::read_to_string(self.file(origin)).ok()?;
        block(&text).map(str::to_owned)
    }

    pub fn entries(&self) -> Result<Vec<Entry>, ConfigError> {
        let read = self.read()?;
        let mut last: HashMap<&str, usize> = HashMap::new();
        for (at, (_, _, key, _)) in read.iter().enumerate() {
            last.insert(key, at);
        }
        let mut blocks: HashMap<&str, String> = HashMap::new();
        for (scope, origin, ..) in &read {
            if *scope == Scope::Global && !blocks.contains_key(origin.as_str()) {
                blocks.insert(origin, self.managed(origin).unwrap_or_default());
            }
        }
        let entries = read
            .iter()
            .map(|(scope, origin, key, value)| {
                let (value, masked) = match value {
                    Some(value) => {
                        let (shown, masked) = mask(key, value);
                        (Some(shown), masked)
                    }
                    None => (None, false),
                };
                let winner = &read[last[key.as_str()]];
                // Graft's include lines, and the files they name, are Profiles' to change.
                let ours = blocks.get(origin.as_str()).is_some_and(|b| {
                    // The file has the backslashes of a Windows path doubled.
                    key.starts_with("includeif.")
                        && value
                            .as_deref()
                            .is_some_and(|v| b.contains(&v.replace('\\', "\\\\")))
                });
                let included = origin.replace('\\', "/").contains("/.config/graft/");
                Entry {
                    scope: *scope,
                    origin: origin.clone(),
                    key: key.clone(),
                    value,
                    masked,
                    overridden: winner.1 != *origin || winner.0 != *scope,
                    editable: *scope != Scope::System && !ours && !included,
                }
            })
            .collect();
        Ok(entries)
    }

    pub fn includes(&self) -> Result<Vec<Include>, ConfigError> {
        let read = self.read()?;
        let files: Vec<PathBuf> = read.iter().map(|e| self.file(&e.1)).collect();
        Ok(read
            .iter()
            .filter_map(|(_, origin, key, value)| {
                let value = value.as_deref()?;
                let condition = if key == "include.path" {
                    None
                } else {
                    Some(
                        key.strip_prefix("includeif.")?
                            .strip_suffix(".path")?
                            .to_owned(),
                    )
                };
                let target = match (value.strip_prefix("~/"), &self.home) {
                    (Some(rest), Some(home)) => home.join(rest),
                    _ => self
                        .file(origin)
                        .parent()
                        .map_or_else(|| PathBuf::from(value), |dir| dir.join(value)),
                };
                Some(Include {
                    condition,
                    path: value.to_owned(),
                    origin: origin.clone(),
                    applies: files.contains(&target),
                })
            })
            .collect())
    }

    /// Runs a `git config` write, and takes it back if it reached into the managed block.
    fn change(&self, scope: Scope, args: Vec<String>) -> Result<(), ConfigError> {
        if scope == Scope::System {
            return Err(ConfigError::Invalid(
                "the system file is read-only".to_owned(),
            ));
        }
        let mut kept: Vec<(PathBuf, Vec<u8>, String)> = Vec::new();
        if scope == Scope::Global {
            for (at, origin, ..) in self.read()? {
                let file = self.file(&origin);
                if at != Scope::Global || kept.iter().any(|k| k.0 == file) {
                    continue;
                }
                if let Some(managed) = self.managed(&origin) {
                    kept.push((file.clone(), std::fs::read(&file)?, managed));
                }
            }
        }
        let mut all = vec!["config".to_owned(), format!("--{}", scope.name())];
        all.extend(args);
        self.out(GitCommand::write(all))?;
        for (file, before, managed) in kept {
            let now = std::fs::read_to_string(&file)?;
            if block(&now) != Some(managed.as_str()) {
                std::fs::write(&file, before)?;
                return Err(ConfigError::Managed);
            }
        }
        Ok(())
    }

    fn ready(&self, scope: Scope, enable: bool) -> Result<(), ConfigError> {
        if scope != Scope::Worktree {
            return Ok(());
        }
        let on = self
            .read()?
            .iter()
            .any(|e| e.2 == "extensions.worktreeconfig" && e.3.as_deref() == Some("true"));
        if on {
            Ok(())
        } else if enable {
            self.change(
                Scope::Local,
                vec!["extensions.worktreeConfig".to_owned(), "true".to_owned()],
            )
        } else {
            Err(ConfigError::NoWorktreeConfig)
        }
    }

    /// Sets `key`: another value beside the others with `add`, or in place of `replaces`.
    pub fn set(
        &self,
        scope: Scope,
        key: &str,
        value: &str,
        add: bool,
        replaces: Option<&str>,
        enable_worktree: bool,
    ) -> Result<(), ConfigError> {
        check_key(key)?;
        check_value(key, value)?;
        self.ready(scope, enable_worktree)?;
        let mut args = Vec::new();
        match replaces {
            _ if add => args.push("--add".to_owned()),
            Some(_) => args.extend(["--fixed-value", "--replace-all"].map(str::to_owned)),
            None => {}
        }
        args.extend(["--".to_owned(), key.to_owned(), value.to_owned()]);
        if let (false, Some(old)) = (add, replaces) {
            args.push(old.to_owned());
        }
        self.change(scope, args)
    }

    /// Removes `key`, or only its values equal to `value`.
    pub fn unset(&self, scope: Scope, key: &str, value: Option<&str>) -> Result<(), ConfigError> {
        check_key(key)?;
        let mut args = Vec::new();
        match value {
            Some(_) => args.extend(["--fixed-value", "--unset-all"].map(str::to_owned)),
            None => args.push("--unset-all".to_owned()),
        }
        args.extend(["--".to_owned(), key.to_owned()]);
        args.extend(value.map(str::to_owned));
        self.change(scope, args)
    }

    /// The attributes that apply to `path`, as `(name, value)`.
    pub fn attributes(&self, path: &str) -> Result<Vec<(String, String)>, ConfigError> {
        let command = GitCommand::read(["check-attr", "-a", "-z", "--", path]);
        let out = self.out(command)?;
        let mut fields = out
            .split(|b| *b == 0)
            .map(|b| String::from_utf8_lossy(b).into_owned());
        let mut found = Vec::new();
        while let (Some(_), Some(name), Some(value)) = (fields.next(), fields.next(), fields.next())
        {
            found.push((name, value));
        }
        Ok(found)
    }

    /// The hooks folder and what is in it, samples left out.
    pub fn hooks(&self) -> Result<(String, Vec<Hook>), ConfigError> {
        let command = GitCommand::read(["rev-parse", "--git-path", "hooks"]);
        let folder = String::from_utf8_lossy(&self.out(command)?)
            .trim_end()
            .to_owned();
        let mut hooks = Vec::new();
        for entry in std::fs::read_dir(self.file(&folder))
            .into_iter()
            .flatten()
            .flatten()
        {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".sample") || !entry.path().is_file() {
                continue;
            }
            #[cfg(unix)]
            let runs = {
                use std::os::unix::fs::PermissionsExt;
                entry
                    .metadata()
                    .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
            };
            #[cfg(not(unix))]
            let runs = true;
            let text = std::fs::read(entry.path()).unwrap_or_default();
            let text = String::from_utf8_lossy(&text[..text.len().min(4096)]).to_lowercase();
            let manager = ["husky", "lefthook", "pre-commit.com", "overcommit"]
                .into_iter()
                .find(|m| text.contains(m));
            hooks.push(Hook {
                name,
                runs,
                manager,
            });
        }
        hooks.sort_by(|a, b| a.name.cmp(&b.name));
        Ok((folder, hooks))
    }
}

#[cfg(test)]
mod tests {
    use super::mask;

    #[test]
    fn passwords_are_hidden_and_other_values_are_not() {
        assert!(mask("http.https://x/.extraheader", "Authorization: basic abc").1);
        let (shown, masked) = mask("remote.o.url", "https://me:hunter2@example.com/r.git");
        assert!(masked && !shown.contains("hunter2") && shown.contains("example.com"));
        assert!(!mask("remote.o.url", "git@github.com:o/r.git").1);
        assert!(!mask("user.email", "a@b.c").1);
    }
}
