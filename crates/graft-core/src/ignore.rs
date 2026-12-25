// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Ignore and clean (the Ignore and Clean note): adding patterns, asking why a file is ignored, untracking, and
//! removing untracked files only after they were listed.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::git::{CancelToken, GitCommand, GitError, GitRunner};
use crate::session::RepoPaths;
use crate::text::{decode, GitPath};

#[derive(Debug, thiserror::Error)]
pub enum IgnoreError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error("could not write the ignore file: {0}")]
    Io(#[from] std::io::Error),
    #[error("an ignore pattern is one line of text")]
    Pattern,
    /// A link in the repository could send the write anywhere on the machine.
    #[error("{0} is a link, so Graft does not write to it")]
    Link(&'static str),
    #[error("Graft could not tell where the global ignore file is")]
    NoGlobalFile,
    #[error("the ignore file is not UTF-8 text, so Graft does not edit it")]
    NotText,
    #[error("the ignore file changed since it was opened")]
    Changed,
}

/// `github/gitignore`'s top-level templates (CC0-1.0); the file names the commit they were taken from.
const TEMPLATES: &str = include_str!("../templates/gitignore.json");

fn templates() -> &'static BTreeMap<String, String> {
    #[derive(serde::Deserialize)]
    struct Bundle {
        templates: BTreeMap<String, String>,
    }
    static READ: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    // The file is part of the binary and a test reads it, so it does not fail here.
    READ.get_or_init(|| {
        serde_json::from_str::<Bundle>(TEMPLATES)
            .map(|b| b.templates)
            .unwrap_or_default()
    })
}

/// The names of the bundled templates, in the order a list shows them.
pub fn template_names() -> Vec<&'static str> {
    let mut names: Vec<&str> = templates().keys().map(String::as_str).collect();
    names.sort_by_key(|name| name.to_lowercase());
    names
}

/// The text of one bundled template.
pub fn template(name: &str) -> Option<&'static str> {
    templates().get(name).map(String::as_str)
}

/// Where a pattern goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// The `.gitignore` at the root of the working tree, which is committed.
    Repository,
    /// `.git/info/exclude`, for this clone.
    Exclude,
    /// `core.excludesFile`, for every repository of this user.
    Global,
}

/// The rule that makes git ignore a path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reason {
    pub source: String,
    pub line: u32,
    pub pattern: String,
}

/// Which untracked files a clean list holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ignored {
    No,
    Also,
    Only,
}

/// Something `git clean` can remove: a file, or a folder that holds nothing tracked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Removable {
    pub path: GitPath,
    pub size: u64,
    pub folder: bool,
    /// A repository of its own: removed only when picked by itself.
    pub repository: bool,
    pub ignored: bool,
}

pub struct Ignore<'a> {
    pub runner: &'a GitRunner,
    pub paths: &'a RepoPaths,
    pub cancel: &'a CancelToken,
}

const LITERAL: &str = ":(literal)";

fn literal(path: &GitPath) -> std::ffi::OsString {
    let mut spec = std::ffi::OsString::from(LITERAL);
    spec.push(path.to_os_string());
    spec
}

fn check(pattern: &str) -> Result<&str, IgnoreError> {
    if pattern.trim().is_empty() || pattern.chars().any(|c| c.is_control() && c != '\t') {
        return Err(IgnoreError::Pattern);
    }
    Ok(pattern)
}

impl Ignore<'_> {
    fn run(&self, command: &GitCommand) -> Result<Vec<u8>, GitError> {
        Ok(self
            .runner
            .run(command, &self.paths.top_level, self.cancel)?
            .stdout)
    }

    fn list(&self, args: &[String]) -> Result<Vec<GitPath>, GitError> {
        let mut all = vec![
            "ls-files".to_owned(),
            "-z".to_owned(),
            "--others".to_owned(),
        ];
        all.extend(args.iter().cloned());
        Ok(self
            .run(&GitCommand::read(all))?
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .map(GitPath::from_bytes)
            .collect())
    }

    /// The untracked files `pattern` alone would ignore.
    pub fn matching(&self, pattern: &str) -> Result<Vec<GitPath>, IgnoreError> {
        let pattern = check(pattern)?;
        Ok(self.list(&["--ignored".to_owned(), format!("--exclude={pattern}")])?)
    }

    fn global_file(&self) -> Result<PathBuf, IgnoreError> {
        let command = GitCommand::read(["config", "--path", "--get", "core.excludesFile"]);
        match self.run(&command) {
            Ok(out) => {
                let path = decode(&out).trim_end_matches(['\r', '\n']).to_owned();
                // A relative one is read from the working tree's root.
                if !path.is_empty() {
                    return Ok(self.paths.top_level.join(path));
                }
            }
            // Exit 1: not set, so git reads its default file.
            Err(GitError::Failed { code: Some(1), .. }) => {}
            Err(e) => return Err(e.into()),
        }
        let set = |key| self.runner.variable(key).filter(|v| !v.is_empty());
        set("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| set("HOME").map(|home| PathBuf::from(home).join(".config")))
            .or_else(|| set("USERPROFILE").map(|home| PathBuf::from(home).join(".config")))
            .map(|config| config.join("git").join("ignore"))
            .ok_or(IgnoreError::NoGlobalFile)
    }

    /// The target's ignore file, refused when the repository made it a link.
    fn file(&self, target: Target) -> Result<PathBuf, IgnoreError> {
        let (file, name) = match target {
            Target::Repository => (self.paths.top_level.join(".gitignore"), ".gitignore"),
            Target::Exclude => (
                self.paths.common_dir.join("info").join("exclude"),
                ".git/info/exclude",
            ),
            Target::Global => (self.global_file()?, ""),
        };
        if !name.is_empty() && fs::symlink_metadata(&file).is_ok_and(|m| m.is_symlink()) {
            return Err(IgnoreError::Link(name));
        }
        Ok(file)
    }

    /// The target's file and its text; empty when there is no file yet.
    pub fn read(&self, target: Target) -> Result<(PathBuf, String), IgnoreError> {
        let file = self.file(target)?;
        let text = String::from_utf8(bytes_of(&file)?).map_err(|_| IgnoreError::NotText)?;
        Ok((file, text))
    }

    /// Writes `content` over the target's file, only while it still holds `before`, the text it was opened with.
    pub fn save(&self, target: Target, content: &str, before: &str) -> Result<(), IgnoreError> {
        let (file, now) = self.read(target)?;
        if now != before {
            return Err(IgnoreError::Changed);
        }
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&file, content)?;
        Ok(())
    }

    /// Appends `pattern` to the target's file, unless the line is there, and returns the file.
    pub fn add(&self, pattern: &str, target: Target) -> Result<PathBuf, IgnoreError> {
        let pattern = check(pattern)?;
        let file = self.file(target)?;
        let now = bytes_of(&file)?;
        if now
            .split(|b| *b == b'\n')
            .any(|line| line.strip_suffix(b"\r").unwrap_or(line) == pattern.as_bytes())
        {
            return Ok(file);
        }
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut out = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&file)?;
        let gap = if now.is_empty() || now.ends_with(b"\n") {
            ""
        } else {
            "\n"
        };
        out.write_all(format!("{gap}{pattern}\n").as_bytes())?;
        Ok(file)
    }

    /// The rule that ignores `path`; `None` when nothing does.
    pub fn why(&self, path: &GitPath) -> Result<Option<Reason>, IgnoreError> {
        // `-z` is only allowed with `--stdin`.
        let mut input = path.as_bytes().to_vec();
        input.push(0);
        let command = GitCommand::read(["check-ignore", "-v", "-z", "--stdin"]).with_input(input);
        match self.run(&command) {
            Ok(out) => {
                let fields: Vec<&[u8]> = out.split(|b| *b == 0).collect();
                Ok(match fields[..] {
                    [source, line, pattern, ..] => Some(Reason {
                        source: decode(source).into_owned(),
                        line: decode(line).parse().unwrap_or_default(),
                        pattern: decode(pattern).into_owned(),
                    }),
                    _ => None,
                })
            }
            Err(GitError::Failed { code: Some(1), .. }) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Stops tracking `path` and leaves the file on disk.
    pub fn untrack(&self, path: &GitPath) -> Result<(), IgnoreError> {
        let mut args: Vec<std::ffi::OsString> = ["rm", "-r", "--cached", "--quiet", "--"]
            .map(Into::into)
            .to_vec();
        args.push(literal(path));
        self.run(&GitCommand::write(args))?;
        Ok(())
    }

    /// What a clean could remove, largest first.
    pub fn removable(&self, ignored: Ignored) -> Result<Vec<Removable>, IgnoreError> {
        let mut found = Vec::new();
        let base = ["--directory".to_owned(), "--exclude-standard".to_owned()];
        if ignored != Ignored::Only {
            found.extend(self.list(&base)?.into_iter().map(|p| self.entry(p, false)));
        }
        if ignored != Ignored::No {
            let mut args = base.to_vec();
            args.push("--ignored".to_owned());
            found.extend(self.list(&args)?.into_iter().map(|p| self.entry(p, true)));
        }
        found.sort_by(|a, b| {
            b.size
                .cmp(&a.size)
                .then_with(|| a.path.as_bytes().cmp(b.path.as_bytes()))
        });
        Ok(found)
    }

    fn entry(&self, listed: GitPath, ignored: bool) -> Removable {
        let folder = listed.as_bytes().ends_with(b"/");
        let path = GitPath::from_bytes(
            listed
                .as_bytes()
                .strip_suffix(b"/")
                .unwrap_or(listed.as_bytes()),
        );
        let full = self.paths.top_level.join(path.to_os_string());
        Removable {
            size: size_of(&full),
            repository: folder && full.join(".git").exists(),
            folder,
            ignored,
            path,
        }
    }

    /// Removes the picked entries of [`removable`](Self::removable); a path that list does not hold is left alone.
    pub fn clean(&self, ignored: Ignored, picked: &[GitPath]) -> Result<(), IgnoreError> {
        let listed = self.removable(ignored)?;
        let chosen: Vec<&Removable> = listed.iter().filter(|r| picked.contains(&r.path)).collect();
        // Each kind gets only the force it needs: `-X` cannot reach a file that isn't ignored, and `-ff` is
        // only ever given the repositories that were picked.
        for (ignored, repository) in [(false, false), (true, false), (false, true), (true, true)] {
            let paths: Vec<std::ffi::OsString> = chosen
                .iter()
                .filter(|r| r.ignored == ignored && r.repository == repository)
                .map(|r| literal(&r.path))
                .collect();
            if paths.is_empty() {
                continue;
            }
            let mut args: Vec<std::ffi::OsString> = vec!["clean".into(), "-d".into(), "-f".into()];
            if repository {
                args.push("-f".into());
            }
            if ignored {
                args.push("-X".into());
            }
            args.push("--".into());
            args.extend(paths);
            self.run(&GitCommand::write(args))?;
        }
        Ok(())
    }
}

/// The file's bytes; none when it is not there.
fn bytes_of(file: &Path) -> Result<Vec<u8>, IgnoreError> {
    match fs::read(file) {
        Ok(bytes) => Ok(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

/// The bytes under `path`, without following links.
fn size_of(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    fs::read_dir(path)
        .map(|entries| entries.flatten().map(|e| size_of(&e.path())).sum())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bundled_template_is_patterns_and_not_a_link_to_another() {
        let names = template_names();
        assert_eq!(names.len(), 164);
        for name in names {
            let text = template(name).unwrap_or_default();
            let link = text.trim().ends_with(".gitignore") && !text.trim().contains('\n');
            assert!(!text.is_empty() && !link, "{name}");
        }
        assert!(template("Rust").unwrap_or_default().contains("target"));
        assert!(template("../Rust").is_none());
    }
}
