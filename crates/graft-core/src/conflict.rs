// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! A path in conflict (Branches and Tags, Conflicts): its three versions, taking one side whole, writing a
//! resolution, or handing it to the user's own merge tool.
//!
//! A resolution is written only to a regular file inside the working tree, never through a link (Threat Model
//! T5), and only while the file is as it was when the user opened it.
//!
//! `take`, `resolve` and `mergetool` change the repository: the caller holds the write queue (ADR-3).

use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::file::{read_file_bytes, FileError, FileSource, MAX_FILE_BYTES};
use crate::git::{CancelToken, GitCommand, GitError, GitRunner};
use crate::text::GitPath;

#[derive(Debug, thiserror::Error)]
pub enum ConflictError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    File(#[from] FileError),
    #[error("that file is not in conflict")]
    NotInConflict,
    #[error("a submodule conflict is resolved in the submodule")]
    Submodule,
    #[error("the file changed since it was opened")]
    Changed,
    #[error("Graft does not write outside the working tree or through a link")]
    Outside,
    #[error("no merge tool is configured (git config merge.tool)")]
    NoTool,
    #[error("could not write the file: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Ours,
    Theirs,
}

/// One version of a conflicted file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Version {
    /// That side has no such file (it deleted it, or both added it and there is no base).
    Absent,
    Text(String),
    /// Not UTF-8, or too large to show.
    Binary,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub base: Version,
    pub ours: Version,
    pub theirs: Version,
    /// The file on disk, with git's markers; `Absent` when there is none.
    pub result: Version,
    /// The configured merge tool.
    pub tool: Option<String>,
}

pub struct Conflicts<'a> {
    pub runner: &'a GitRunner,
    pub cwd: &'a Path,
    pub cancel: &'a CancelToken,
}

fn literal(path: &GitPath) -> OsString {
    let mut spec = OsString::from(":(literal)");
    spec.push(path.to_os_string());
    spec
}

fn version(bytes: Vec<u8>) -> Version {
    if bytes.len() as u64 > MAX_FILE_BYTES || bytes.contains(&0) {
        return Version::Binary;
    }
    String::from_utf8(bytes).map_or(Version::Binary, Version::Text)
}

impl Conflicts<'_> {
    fn run(&self, args: Vec<OsString>, write: bool) -> Result<Vec<u8>, GitError> {
        let command = if write {
            GitCommand::write(args)
        } else {
            GitCommand::read(args)
        };
        Ok(self.runner.run(&command, self.cwd, self.cancel)?.stdout)
    }

    /// The index stages of `path`: 1 base, 2 ours, 3 theirs, as `(mode, object)`.
    fn stages(&self, path: &GitPath) -> Result<[Option<(String, String)>; 3], ConflictError> {
        let out = self.run(
            vec![
                "ls-files".into(),
                "-u".into(),
                "-z".into(),
                "--".into(),
                literal(path),
            ],
            false,
        )?;
        let mut stages: [Option<(String, String)>; 3] = [None, None, None];
        for entry in out.split(|b| *b == 0).filter(|e| !e.is_empty()) {
            let Some(tab) = entry.iter().position(|b| *b == b'\t') else {
                continue;
            };
            let head = String::from_utf8_lossy(&entry[..tab]);
            let mut fields = head.split(' ');
            if let (Some(mode), Some(object), Some(stage)) =
                (fields.next(), fields.next(), fields.next())
            {
                if let Ok(at @ 1..=3) = stage.parse::<usize>() {
                    stages[at - 1] = Some((mode.to_owned(), object.to_owned()));
                }
            }
        }
        if stages.iter().all(Option::is_none) {
            return Err(ConflictError::NotInConflict);
        }
        if stages.iter().flatten().any(|(mode, _)| mode == "160000") {
            return Err(ConflictError::Submodule);
        }
        Ok(stages)
    }

    fn tool(&self) -> Option<String> {
        ["merge.guitool", "merge.tool"].iter().find_map(|key| {
            let out = self
                .run(vec!["config".into(), "--get".into(), (*key).into()], false)
                .ok()?;
            let name = String::from_utf8_lossy(&out).trim().to_owned();
            (!name.is_empty()).then_some(name)
        })
    }

    fn on_disk(&self, path: &GitPath) -> Result<Version, ConflictError> {
        match read_file_bytes(
            self.runner,
            self.cwd,
            &FileSource::Worktree,
            path,
            self.cancel,
        ) {
            Ok(bytes) => Ok(version(bytes)),
            Err(FileError::NotFound) => Ok(Version::Absent),
            Err(FileError::TooLarge { .. }) => Ok(Version::Binary),
            Err(e) => Err(e.into()),
        }
    }

    pub fn read(&self, path: &GitPath) -> Result<Conflict, ConflictError> {
        let stages = self.stages(path)?;
        let mut versions = [Version::Absent, Version::Absent, Version::Absent];
        for (at, stage) in stages.iter().enumerate() {
            if let Some((_, object)) = stage {
                let blob = vec!["cat-file".into(), "blob".into(), object.into()];
                versions[at] = version(self.run(blob, false)?);
            }
        }
        let [base, ours, theirs] = versions;
        Ok(Conflict {
            base,
            ours,
            theirs,
            result: self.on_disk(path)?,
            tool: self.tool(),
        })
    }

    /// Resolves the path with one side as it is: its file, or its deletion.
    pub fn take(&self, path: &GitPath, side: Side) -> Result<(), ConflictError> {
        let stages = self.stages(path)?;
        let (stage, flag) = match side {
            Side::Ours => (&stages[1], "--ours"),
            Side::Theirs => (&stages[2], "--theirs"),
        };
        if stage.is_none() {
            let remove = vec!["rm".into(), "--quiet".into(), "--force".into()];
            let args = [remove, vec!["--".into(), literal(path)]].concat();
            self.run(args, true)?;
            return Ok(());
        }
        let checkout = vec!["checkout".into(), flag.into(), "--".into(), literal(path)];
        self.run(checkout, true)?;
        self.add(path)
    }

    fn add(&self, path: &GitPath) -> Result<(), ConflictError> {
        self.run(vec!["add".into(), "--".into(), literal(path)], true)?;
        Ok(())
    }

    /// Where `path` may be written: inside the working tree, outside `.git`, and not a link.
    fn writable(&self, path: &GitPath) -> Result<PathBuf, ConflictError> {
        let relative = PathBuf::from(path.to_os_string());
        let inside = relative.components().all(|c| match c {
            Component::Normal(part) => !part.eq_ignore_ascii_case(".git"),
            _ => false,
        });
        if !inside {
            return Err(ConflictError::Outside);
        }
        let full = self.cwd.join(relative);
        if fs::symlink_metadata(&full).is_ok_and(|m| !m.is_file()) {
            return Err(ConflictError::Outside);
        }
        let root = fs::canonicalize(self.cwd)?;
        let parent = full.parent().ok_or(ConflictError::Outside)?;
        if !fs::canonicalize(parent)?.starts_with(root) {
            return Err(ConflictError::Outside);
        }
        Ok(full)
    }

    /// Writes `content` as the resolution and stages it. `before` is the text the editor was opened with.
    pub fn resolve(
        &self,
        path: &GitPath,
        content: &str,
        before: &str,
    ) -> Result<(), ConflictError> {
        self.stages(path)?;
        let now = match self.on_disk(path)? {
            Version::Text(text) => text,
            Version::Absent => String::new(),
            Version::Binary => return Err(ConflictError::Changed),
        };
        if now != before {
            return Err(ConflictError::Changed);
        }
        fs::write(self.writable(path)?, content)?;
        self.add(path)
    }

    /// Runs the user's merge tool on the path and waits for it. Git stages the file when the tool succeeds.
    pub fn mergetool(&self, path: &GitPath) -> Result<(), ConflictError> {
        self.stages(path)?;
        if self.tool().is_none() {
            return Err(ConflictError::NoTool);
        }
        let mut args: Vec<OsString> = [
            "-c",
            "mergetool.keepBackup=false",
            "mergetool",
            "--no-prompt",
            "--gui",
            "--",
        ]
        .iter()
        .map(OsString::from)
        .collect();
        args.push(path.to_os_string());
        self.run(args, true)?;
        Ok(())
    }
}
