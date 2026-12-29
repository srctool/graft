// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Profiles (Profiles, ADR-13): the repository's profile lives in git's own configuration, so every tool that
//! runs `git` there gets the same identity.
//!
//! Each profile is `<dir>/profiles/<id>/profile.json` with a `profile.gitconfig` Graft writes from it. One
//! marked block in `~/.gitconfig` includes those files by the profiles' rules; a pinned repository includes one
//! from its own config. Graft changes nothing in `~/.gitconfig` outside its block.
//!
//! Every value is written so that it cannot end its line: a name or a pattern can never add a setting of its
//! own (Threat Model T14). The caller holds no queue for the profile files; pinning goes through the
//! repository's write queue.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::git::{CancelToken, GitCommand, GitError, GitRunner};

pub const VERSION: u32 = 1;
const BEGIN: &str = "# >>> graft managed: do not edit between these lines (v1) >>>";
const END: &str = "# <<< graft managed <<<";

#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error("{0}")]
    Invalid(&'static str),
    #[error("there is no such profile")]
    Gone,
    #[error("that profile was made by a newer Graft and can only be read")]
    Newer,
    #[error("the Graft block in your git config is broken: its two marker lines do not match")]
    Block,
    #[error("your git config changed since you looked at it")]
    Changed,
    #[error("could not read or write the profile: {0}")]
    Io(#[from] std::io::Error),
    #[error("a profile file is not valid: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SigningFormat {
    #[default]
    None,
    Gpg,
    Ssh,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleKind {
    /// A folder; repositories under it (`~/work/**`).
    Path,
    /// A remote (`github.com/acme/*`).
    Remote,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub kind: RuleKind,
    pub pattern: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Profile {
    pub version: u32,
    pub id: String,
    pub name: String,
    pub user_name: String,
    pub user_email: String,
    pub signing: SigningFormat,
    pub signing_key: String,
    /// A private key file for this profile; empty leaves SSH as the system has it.
    pub ssh_key: String,
    /// Where this profile's clones go; empty leaves it to the user.
    pub clone_folder: String,
    pub rules: Vec<Rule>,
}

/// What a change to `~/.gitconfig` would do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub before: String,
    pub after: String,
}

fn single_line(value: &str) -> Result<&str, ProfileError> {
    if value.chars().any(|c| c.is_control()) {
        return Err(ProfileError::Invalid("a value cannot hold line breaks"));
    }
    Ok(value)
}

/// A git config value or subsection between quotes.
fn quoted(value: &str) -> Result<String, ProfileError> {
    Ok(format!(
        "\"{}\"",
        single_line(value)?
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
    ))
}

/// One word of the shell git runs `core.sshCommand` in; a leading `~/` stays for the shell to expand.
fn shell_word(value: &str) -> String {
    let (home, rest) = value
        .strip_prefix("~/")
        .map_or(("", value), |rest| ("~/", rest));
    format!("{home}'{}'", rest.replace('\'', "'\\''"))
}

/// A folder rule as git matches it: forward slashes, without the trailing `**` and without the `\\?\` Windows
/// puts before a resolved path.
fn folder_pattern(pattern: &str) -> String {
    let pattern = pattern.strip_prefix(r"\\?\").unwrap_or(pattern);
    let pattern = pattern.replace('\\', "/");
    pattern
        .trim_end_matches('*')
        .trim_end_matches('/')
        .to_owned()
}

impl Profile {
    pub fn validate(&self) -> Result<(), ProfileError> {
        let id_ok = !self.id.is_empty()
            && self.id.len() <= 40
            && self
                .id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !self.id.starts_with('-');
        if !id_ok {
            return Err(ProfileError::Invalid("not a profile id"));
        }
        if self.name.trim().is_empty() {
            return Err(ProfileError::Invalid("a profile needs a name"));
        }
        if self.user_name.trim().is_empty() || self.user_email.trim().is_empty() {
            return Err(ProfileError::Invalid(
                "set the name and email of the profile",
            ));
        }
        if self.signing != SigningFormat::None && self.signing_key.trim().is_empty() {
            return Err(ProfileError::Invalid("signing needs a key"));
        }
        for value in [
            &self.name,
            &self.user_name,
            &self.user_email,
            &self.signing_key,
            &self.ssh_key,
            &self.clone_folder,
        ] {
            single_line(value)?;
        }
        for rule in &self.rules {
            let pattern = single_line(&rule.pattern)?.trim();
            if pattern.is_empty() || pattern == "*" || pattern == "**" || pattern == "~/" {
                return Err(ProfileError::Invalid("a rule is too wide or empty"));
            }
        }
        Ok(())
    }

    /// The file git reads for this profile.
    pub fn gitconfig(&self) -> Result<String, ProfileError> {
        self.validate()?;
        let mut text = format!(
            "# managed by Graft: profile {}\n[graft]\n\tprofile = {}\n[user]\n\tname = {}\n\temail = {}\n",
            quoted(&self.name)?,
            quoted(&self.id)?,
            quoted(&self.user_name)?,
            quoted(&self.user_email)?,
        );
        if self.signing != SigningFormat::None {
            let format = if self.signing == SigningFormat::Ssh {
                "ssh"
            } else {
                "openpgp"
            };
            text.push_str(&format!(
                "\tsigningkey = {}\n[gpg]\n\tformat = {format}\n[commit]\n\tgpgsign = true\n",
                quoted(&self.signing_key)?
            ));
        }
        if !self.ssh_key.trim().is_empty() {
            let command = format!("ssh -i {} -o IdentitiesOnly=yes", shell_word(&self.ssh_key));
            text.push_str(&format!("[core]\n\tsshCommand = {}\n", quoted(&command)?));
        }
        Ok(text)
    }

    /// The `includeIf` conditions of this profile's rules.
    fn conditions(&self) -> Vec<String> {
        let gitdir = if cfg!(any(target_os = "macos", windows)) {
            "gitdir/i"
        } else {
            "gitdir"
        };
        let mut all = Vec::new();
        for rule in &self.rules {
            let pattern = rule.pattern.trim();
            match rule.kind {
                RuleKind::Path => {
                    let folder = folder_pattern(pattern);
                    all.push(format!("{gitdir}:{folder}/"));
                }
                RuleKind::Remote => {
                    let pattern = pattern
                        .trim_start_matches("https://")
                        .trim_start_matches("ssh://")
                        .trim_start_matches("git@")
                        .replacen(':', "/", 1);
                    let (host, path) = pattern.split_once('/').unwrap_or((&pattern, "**"));
                    let path = if path.is_empty() { "**" } else { path };
                    let path = match path.strip_suffix("/*") {
                        // Every repository of an owner, with or without `.git`.
                        Some(owner) => format!("{owner}/**"),
                        None if path == "*" => "**".to_owned(),
                        None => path.to_owned(),
                    };
                    all.extend([
                        format!("hasconfig:remote.*.url:git@{host}:{path}"),
                        format!("hasconfig:remote.*.url:https://{host}/{path}"),
                        format!("hasconfig:remote.*.url:ssh://git@{host}/{path}"),
                    ]);
                }
            }
        }
        all
    }
}

/// Where the profiles are kept.
pub struct Profiles {
    pub dir: PathBuf,
    /// The user's `~/.gitconfig`.
    pub global: PathBuf,
}

/// The user's home folder.
pub fn home() -> Option<PathBuf> {
    let set = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    set("HOME")
        .or_else(|| set("USERPROFILE"))
        .map(PathBuf::from)
}

impl Profiles {
    /// `~/.config/graft` and the user's `~/.gitconfig` (`GIT_CONFIG_GLOBAL` when set), as this process sees them.
    pub fn at_home() -> Option<Self> {
        let home = home()?;
        let global = std::env::var_os("GIT_CONFIG_GLOBAL")
            .filter(|v| !v.is_empty())
            .map_or_else(|| home.join(".gitconfig"), PathBuf::from);
        Some(Profiles {
            dir: home.join(".config").join("graft"),
            global,
        })
    }
}

/// Writes through a temporary file, so a reader never sees half of it.
fn write_atomic(path: &Path, content: &str) -> Result<(), ProfileError> {
    // A linked config (dotfiles) is written where it points, not replaced by a file.
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let parent = path.parent().ok_or(ProfileError::Invalid("no folder"))?;
    fs::create_dir_all(parent)?;
    let temporary = path.with_extension("graft-tmp");
    let mode = fs::metadata(&path).ok().map(|m| m.permissions());
    let mut file = fs::File::create(&temporary)?;
    if let Some(mode) = mode {
        file.set_permissions(mode)?;
    }
    file.write_all(content.as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, &path)?;
    Ok(())
}

/// `text` with the lines between the markers replaced by `block`; an empty `block` takes markers and all out.
fn with_block(text: &str, block: &str) -> Result<String, ProfileError> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let at = |marker: &str| -> Vec<usize> {
        let found = lines.iter().enumerate();
        found
            .filter(|(_, l)| l.trim_end() == marker)
            .map(|(i, _)| i)
            .collect()
    };
    let (begins, ends) = (at(BEGIN), at(END));
    let managed = if block.is_empty() {
        String::new()
    } else {
        format!("{BEGIN}\n{block}{END}\n")
    };
    match (begins.as_slice(), ends.as_slice()) {
        ([], []) => {
            let mut out = text.to_owned();
            if !out.is_empty() && !out.ends_with('\n') && !managed.is_empty() {
                out.push('\n');
            }
            out.push_str(&managed);
            Ok(out)
        }
        ([begin], [end]) if begin < end => Ok(format!(
            "{}{managed}{}",
            lines[..*begin].concat(),
            lines[end + 1..].concat()
        )),
        _ => Err(ProfileError::Block),
    }
}

impl Profiles {
    fn folder(&self, id: &str) -> PathBuf {
        self.dir.join("profiles").join(id)
    }

    pub fn config_path(&self, id: &str) -> PathBuf {
        self.folder(id).join("profile.gitconfig")
    }

    pub fn list(&self) -> Result<Vec<Profile>, ProfileError> {
        let mut all = Vec::new();
        let entries = match fs::read_dir(self.dir.join("profiles")) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(all),
            Err(e) => return Err(e.into()),
        };
        for entry in entries {
            let file = entry?.path().join("profile.json");
            let Ok(text) = fs::read_to_string(&file) else {
                continue;
            };
            all.push(serde_json::from_str::<Profile>(&text)?);
        }
        all.sort_by_key(|p| p.name.to_lowercase());
        Ok(all)
    }

    pub fn get(&self, id: &str) -> Result<Profile, ProfileError> {
        self.list()?
            .into_iter()
            .find(|p| p.id == id)
            .ok_or(ProfileError::Gone)
    }

    /// Creates or replaces a profile. `~/.gitconfig` is not touched: see [`Self::change`].
    pub fn save(&self, profile: &Profile) -> Result<(), ProfileError> {
        let config = profile.gitconfig()?;
        if self.get(&profile.id).is_ok_and(|p| p.version > VERSION) {
            return Err(ProfileError::Newer);
        }
        let mut stored = profile.clone();
        stored.version = VERSION;
        let folder = self.folder(&profile.id);
        fs::create_dir_all(&folder)?;
        write_atomic(&folder.join("profile.gitconfig"), &config)?;
        write_atomic(
            &folder.join("profile.json"),
            &(serde_json::to_string_pretty(&stored)? + "\n"),
        )
    }

    /// Removes a profile's files. A repository pinned to it falls back to the rules, as git ignores an include
    /// of a file that is not there.
    pub fn delete(&self, id: &str) -> Result<(), ProfileError> {
        self.get(id)?;
        fs::remove_dir_all(self.folder(id))?;
        Ok(())
    }

    /// The block for the profiles there are. Later entries win in git, so it is in the order of the list.
    fn block(&self) -> Result<String, ProfileError> {
        let mut block = String::new();
        for profile in self.list()? {
            let path = self.config_path(&profile.id);
            let path = path.to_str().ok_or(ProfileError::Invalid("not UTF-8"))?;
            for condition in profile.conditions() {
                block.push_str(&format!(
                    "[includeIf {}]\n\tpath = {}\n",
                    quoted(&condition)?,
                    quoted(path)?
                ));
            }
        }
        Ok(block)
    }

    /// What applying the rules would change in `~/.gitconfig`; `None` when it is up to date.
    pub fn change(&self) -> Result<Option<Change>, ProfileError> {
        let before = match fs::read_to_string(&self.global) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        };
        let after = with_block(&before, &self.block()?)?;
        Ok((after != before).then_some(Change { before, after }))
    }

    /// Writes the change the user saw (`before`). The first edit keeps a copy of the file as it was.
    pub fn apply(&self, before: &str) -> Result<(), ProfileError> {
        let Some(change) = self.change()? else {
            return Ok(());
        };
        if change.before != before {
            return Err(ProfileError::Changed);
        }
        let backup = self.dir.join("gitconfig.before-graft");
        if !backup.exists() {
            write_atomic(&backup, &change.before)?;
        }
        write_atomic(&self.global, &change.after)
    }
}

/// One repository's side of it.
pub struct Repository<'a> {
    pub runner: &'a GitRunner,
    pub cwd: &'a Path,
    pub cancel: &'a CancelToken,
}

/// What git itself says applies in a repository.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Identity {
    /// The profile whose file git included, if any.
    pub profile: Option<String>,
    /// The profile pinned in the repository's own config.
    pub pinned: Option<String>,
    pub user_name: Option<String>,
    pub user_email: Option<String>,
    /// The repository's own `user.name` or `user.email` beat the profile's.
    pub overridden: bool,
}

impl Repository<'_> {
    fn config(&self, args: &[&str]) -> Option<String> {
        let command = GitCommand::read(["config"].iter().chain(args).copied());
        let out = self.runner.run(&command, self.cwd, self.cancel).ok()?;
        let text = String::from_utf8_lossy(&out.stdout).trim_end().to_owned();
        (!text.is_empty()).then_some(text)
    }

    /// The `include.path` values of the repository's config that are Graft's profile files.
    fn pins(&self, profiles: &Profiles) -> Vec<(String, String)> {
        let root = profiles.dir.join("profiles");
        self.config(&["--local", "--get-all", "include.path"])
            .unwrap_or_default()
            .lines()
            .filter_map(|value| {
                let rest = Path::new(value).strip_prefix(&root).ok()?;
                let id = rest.parent()?.to_str()?.to_owned();
                Some((value.to_owned(), id))
            })
            .collect()
    }

    pub fn identity(&self, profiles: &Profiles) -> Identity {
        let effective = |key: &str| self.config(&["--includes", "--get", key]);
        let local = |key: &str| self.config(&["--local", "--get", key]);
        let profile = effective("graft.profile");
        Identity {
            overridden: profile.is_some()
                && (local("user.name").is_some() || local("user.email").is_some()),
            pinned: self.pins(profiles).pop().map(|(_, id)| id),
            user_name: effective("user.name"),
            user_email: effective("user.email"),
            profile,
        }
    }

    fn write(&self, args: &[&str]) -> Result<(), ProfileError> {
        let command = GitCommand::write(["config", "--local"].iter().chain(args).copied());
        self.runner.run(&command, self.cwd, self.cancel)?;
        Ok(())
    }

    /// Pins the repository to a profile, or back to the rules with `None`. A mutating call.
    pub fn pin(&self, profiles: &Profiles, id: Option<&str>) -> Result<(), ProfileError> {
        let add = match id {
            Some(id) => {
                profiles.get(id)?;
                let path = profiles.config_path(id);
                Some(
                    path.to_str()
                        .ok_or(ProfileError::Invalid("not UTF-8"))?
                        .to_owned(),
                )
            }
            None => None,
        };
        for (value, _) in self.pins(profiles) {
            self.write(&["--fixed-value", "--unset-all", "include.path", &value])?;
        }
        if let Some(path) = add {
            self.write(&["--add", "include.path", &path])?;
        }
        Ok(())
    }

    /// Removes the repository's own `user.name` and `user.email`, so the profile's apply. A mutating call.
    pub fn drop_local_identity(&self) -> Result<(), ProfileError> {
        for key in ["user.name", "user.email"] {
            if self.config(&["--local", "--get", key]).is_some() {
                self.write(&["--unset-all", key])?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_folder_rule_is_written_the_way_git_matches_it() {
        assert_eq!(super::folder_pattern("~/work/**"), "~/work");
        assert_eq!(super::folder_pattern(r"C:\work\**"), "C:/work");
        assert_eq!(super::folder_pattern(r"\\?\C:\a/acme/**"), "C:/a/acme");
    }
}
