// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Submodules (Submodules): their states, nested ones too, and the actions on the repository's own. Removing
//! one with changes inside is refused, and its git directory is kept, so no commit of it is lost.

use std::path::Path;

use crate::git::{CancelToken, GitCommand, GitError, GitRunner};

/// How deep nested submodules are read.
const DEPTH: u32 = 5;

#[derive(Debug, thiserror::Error)]
pub enum SubmoduleError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error("{0}")]
    Invalid(&'static str),
    #[error("there is no such submodule")]
    Unknown,
    #[error("it has changes inside: commit or stash them first")]
    Dirty,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Submodule {
    /// Its folder from the repository's top; nested ones include their parents'.
    pub path: String,
    pub name: String,
    pub url: String,
    pub branch: Option<String>,
    pub depth: u32,
    pub initialized: bool,
    /// The commit its parent records; `None` while the pointer is in conflict.
    pub recorded: Option<String>,
    pub head: Option<String>,
    /// Commits the checked-out one has and lacks against the recorded one, when both are there.
    pub ahead_behind: Option<(u32, u32)>,
    pub dirty: bool,
    pub conflict: bool,
    /// `.gitmodules` names another URL than the repository's config.
    pub url_differs: bool,
}

/// A value from a request: never something git could read as an option.
fn plain(value: &str) -> Result<&str, SubmoduleError> {
    let fine = !value.is_empty() && !value.starts_with('-') && !value.contains(['\0', '\n']);
    fine.then_some(value)
        .ok_or(SubmoduleError::Invalid("not a valid value"))
}

/// A URL git may fetch: a remote helper (`ext::…`) can run any command.
fn url(value: &str) -> Result<&str, SubmoduleError> {
    let value = plain(value)?;
    if value.contains("::") && !value.contains("://") {
        return Err(SubmoduleError::Invalid(
            "this kind of address is not allowed",
        ));
    }
    Ok(value)
}

pub struct Submodules<'a> {
    pub runner: &'a GitRunner,
    /// The repository's top folder.
    pub top: &'a Path,
    pub cancel: &'a CancelToken,
}

impl Submodules<'_> {
    fn text(&self, command: GitCommand, cwd: &Path) -> Result<String, SubmoduleError> {
        let out = self.runner.run(&command, cwd, self.cancel)?;
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// Git says "no" to a missing key or file with a failure: that is an empty answer here.
    fn ask(&self, args: &[&str], cwd: &Path) -> String {
        let command = GitCommand::read(args.iter().copied());
        self.text(command, cwd).unwrap_or_default()
    }

    /// The submodules `.gitmodules` in `folder` names: name, path, url, branch.
    fn declared(&self, folder: &Path) -> Vec<(String, String, String, Option<String>)> {
        if !folder.join(".gitmodules").is_file() {
            return Vec::new();
        }
        let listing = self.ask(&["config", "-f", ".gitmodules", "-z", "--list"], folder);
        let mut found: Vec<(String, String, String, Option<String>)> = Vec::new();
        for entry in listing.split('\0') {
            let Some((key, value)) = entry.split_once('\n') else {
                continue;
            };
            let Some((name, field)) = key
                .strip_prefix("submodule.")
                .and_then(|k| k.rsplit_once('.'))
            else {
                continue;
            };
            let at = match found.iter().position(|f| f.0 == name) {
                Some(at) => at,
                None => {
                    found.push((name.to_owned(), String::new(), String::new(), None));
                    found.len() - 1
                }
            };
            match field {
                "path" => found[at].1 = value.to_owned(),
                "url" => found[at].2 = value.to_owned(),
                "branch" => found[at].3 = Some(value.to_owned()),
                _ => {}
            }
        }
        // A path that leaves the folder is not one git would check out.
        found.retain(|f| {
            !f.1.is_empty() && !f.1.starts_with('/') && !f.1.split('/').any(|part| part == "..")
        });
        found.sort_by(|a, b| a.1.cmp(&b.1));
        found
    }

    fn walk(&self, folder: &Path, prefix: &str, depth: u32, into: &mut Vec<Submodule>) {
        for (name, path, url, branch) in self.declared(folder) {
            let staged = self.ask(
                &[
                    "ls-files",
                    "--stage",
                    "-z",
                    "--",
                    &format!(":(literal){path}"),
                ],
                folder,
            );
            let mut recorded = None;
            let mut conflict = false;
            // `160000 <id> <stage>\t<path>`.
            for entry in staged.split('\0').filter(|e| e.starts_with("160000 ")) {
                let mut fields = entry.split(['\t', ' ']).skip(1);
                match (fields.next(), fields.next()) {
                    (Some(id), Some("0")) => recorded = Some(id.to_owned()),
                    _ => conflict = true,
                }
            }
            let inside = folder.join(&path);
            let initialized = inside.join(".git").exists();
            let head = initialized
                .then(|| self.ask(&["rev-parse", "--verify", "--quiet", "HEAD"], &inside))
                .map(|h| h.trim().to_owned())
                .filter(|h| !h.is_empty());
            let ahead_behind = match (&recorded, &head) {
                (Some(recorded), Some(head)) if recorded != head => {
                    let range = format!("{recorded}...{head}");
                    let counts =
                        self.ask(&["rev-list", "--left-right", "--count", &range], &inside);
                    counts.trim().split_once('\t').and_then(|(behind, ahead)| {
                        Some((ahead.parse().ok()?, behind.parse().ok()?))
                    })
                }
                _ => None,
            };
            let dirty = initialized && !self.ask(&["status", "--porcelain"], &inside).is_empty();
            let configured = self.ask(
                &["config", "--get", &format!("submodule.{name}.url")],
                folder,
            );
            let configured = configured.trim();
            let relative = url.starts_with("./") || url.starts_with("../");
            let full = format!("{prefix}{path}");
            into.push(Submodule {
                url_differs: !configured.is_empty() && !relative && configured != url,
                path: full.clone(),
                name,
                url,
                branch,
                depth,
                initialized,
                recorded,
                head,
                ahead_behind,
                dirty,
                conflict,
            });
            if initialized && depth < DEPTH {
                self.walk(&inside, &format!("{full}/"), depth + 1, into);
            }
        }
    }

    pub fn list(&self) -> Vec<Submodule> {
        let mut all = Vec::new();
        self.walk(self.top, "", 0, &mut all);
        all
    }

    /// One of the repository's own submodules.
    fn own(&self, path: &str) -> Result<(String, String), SubmoduleError> {
        self.declared(self.top)
            .into_iter()
            .find(|f| f.1 == path)
            .map(|f| (f.0, format!(":(literal){}", f.1)))
            .ok_or(SubmoduleError::Unknown)
    }

    fn run(&self, args: &[&str]) -> Result<(), SubmoduleError> {
        self.text(GitCommand::write(args.iter().copied()), self.top)?;
        Ok(())
    }

    /// Checks out what is recorded (cloning first when needed), or with `remote` the tip of the tracked branch.
    pub fn update(&self, path: Option<&str>, remote: bool) -> Result<(), SubmoduleError> {
        let mut args = vec!["submodule", "update", "--init", "--recursive"];
        if remote {
            args.push("--remote");
        }
        let spec;
        if let Some(path) = path {
            spec = self.own(path)?.1;
            args.extend(["--", &spec]);
        }
        self.run(&args)
    }

    pub fn sync(&self) -> Result<(), SubmoduleError> {
        self.run(&["submodule", "sync", "--recursive"])
    }

    pub fn add(
        &self,
        address: &str,
        path: &str,
        branch: Option<&str>,
    ) -> Result<(), SubmoduleError> {
        let address = url(address)?;
        let path = plain(path)?;
        let mut args = vec!["submodule", "add"];
        if let Some(branch) = branch {
            args.extend(["-b", plain(branch)?]);
        }
        args.extend(["--", address, path]);
        self.run(&args)
    }

    pub fn remove(&self, path: &str) -> Result<(), SubmoduleError> {
        let (_, spec) = self.own(path)?;
        let inside = self.top.join(path);
        if inside.join(".git").exists() && !self.ask(&["status", "--porcelain"], &inside).is_empty()
        {
            return Err(SubmoduleError::Dirty);
        }
        // Without `-f`, git refuses on its own to throw changes away.
        self.run(&["submodule", "deinit", "--", &spec])?;
        self.run(&["rm", "--quiet", "--", &spec])
    }

    /// Changes the URL or branch in `.gitmodules`, and brings the config up to date.
    pub fn set(
        &self,
        path: &str,
        address: Option<&str>,
        branch: Option<&str>,
    ) -> Result<(), SubmoduleError> {
        let (name, spec) = self.own(path)?;
        if let Some(address) = address {
            let key = format!("submodule.{name}.url");
            self.run(&["config", "-f", ".gitmodules", &key, url(address)?])?;
            self.run(&["submodule", "sync", "--", &spec])?;
        }
        if let Some(branch) = branch {
            let key = format!("submodule.{name}.branch");
            self.run(&["config", "-f", ".gitmodules", &key, plain(branch)?])?;
        }
        Ok(())
    }

    /// Records the submodule's checked-out commit in the parent's index.
    pub fn stage(&self, path: &str) -> Result<(), SubmoduleError> {
        let (_, spec) = self.own(path)?;
        self.run(&["add", "--", &spec])
    }
}
