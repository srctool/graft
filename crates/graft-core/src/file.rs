// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! A file's text where the diff reads it: in the working tree, in the index, or in a commit. The Markdown
//! preview shows a file as it is on the side the diff shows (Markdown Preview: "same repository calls as the
//! diff"). Text only: a file that is not UTF-8, or over [`MAX_FILE_BYTES`], is refused with a reason the view
//! can show, never cut short or guessed at.
//!
//! The working tree is read from disk, but only a regular file that really lies inside the repository: a
//! symlink (to a file or to a folder), or a path that leaves the repository through one, is refused, so a
//! repository cannot make the preview read `~/.ssh/id_rsa` (Threat Model T5).

use std::fs::File;
use std::io::Read;
use std::path::Path;

use crate::git::{CancelToken, GitCommand, GitError, GitRunner};
use crate::text::GitPath;

/// The most text Graft reads from one file for a preview: 8 MiB. The view asks before drawing more than 1 MiB.
pub const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;

/// Where to read a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileSource {
    /// The file on disk.
    Worktree,
    /// The staged version.
    Index,
    /// The version in a commit; the name is a hash or a ref and is never read as an option.
    Commit(String),
}

/// A file read as text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileText {
    pub text: String,
    /// The size in bytes, before decoding (a UTF-8 byte-order mark is dropped from `text`).
    pub size: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error(transparent)]
    Git(#[from] GitError),
    /// No such file on that side.
    #[error("no such file on that side")]
    NotFound,
    /// A folder, a symlink, a submodule or something else that is not a regular file.
    #[error("not a regular file")]
    NotAFile,
    #[error("the file is {size} bytes; the limit is {limit}")]
    TooLarge { size: u64, limit: u64 },
    #[error("the file is not UTF-8 text")]
    NotText,
    #[error("could not read the file: {0}")]
    Io(#[source] std::io::Error),
}

/// Reads `path` on `source` as text.
pub fn read_file_text(
    runner: &GitRunner,
    cwd: &Path,
    source: &FileSource,
    path: &GitPath,
    cancel: &CancelToken,
) -> Result<FileText, FileError> {
    let bytes = read_file_bytes(runner, cwd, source, path, cancel)?;
    let size = bytes.len() as u64;
    let text = String::from_utf8(bytes).map_err(|_| FileError::NotText)?;
    let text = match text.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_owned(),
        None => text,
    };
    Ok(FileText { text, size })
}

/// Reads `path` on `source` as it is stored, with the same checks and limit as [`read_file_text`].
pub fn read_file_bytes(
    runner: &GitRunner,
    cwd: &Path,
    source: &FileSource,
    path: &GitPath,
    cancel: &CancelToken,
) -> Result<Vec<u8>, FileError> {
    if path
        .as_bytes()
        .split(|b| *b == b'/')
        .any(|part| part == b"." || part == b"..")
    {
        return Err(FileError::NotFound);
    }
    let bytes = match source {
        FileSource::Worktree => read_worktree(cwd, path)?,
        FileSource::Index => read_object(runner, cwd, list_index(path), path, cancel)?,
        FileSource::Commit(commit) => {
            if commit.is_empty()
                || commit.starts_with('-')
                || commit.contains(['\0', '\n', ' ', ':'])
            {
                return Err(FileError::NotFound);
            }
            read_object(runner, cwd, list_commit(commit, path), path, cancel)?
        }
    };
    Ok(bytes)
}

fn read_worktree(cwd: &Path, path: &GitPath) -> Result<Vec<u8>, FileError> {
    let full = cwd.join(path.to_os_string());
    let meta = std::fs::symlink_metadata(&full).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => FileError::NotFound,
        _ => FileError::Io(e),
    })?;
    if !meta.file_type().is_file() {
        return Err(FileError::NotAFile);
    }
    // A folder on the way may itself be a link that leaves the repository.
    let real = std::fs::canonicalize(&full).map_err(FileError::Io)?;
    let root = std::fs::canonicalize(cwd).map_err(FileError::Io)?;
    if !real.starts_with(&root) {
        return Err(FileError::NotAFile);
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(FileError::TooLarge {
            size: meta.len(),
            limit: MAX_FILE_BYTES,
        });
    }
    // One byte more than the limit: a file that grew since `symlink_metadata` is still caught.
    let mut bytes = Vec::new();
    File::open(&real)
        .map_err(FileError::Io)?
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(FileError::Io)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(FileError::TooLarge {
            size: bytes.len() as u64,
            limit: MAX_FILE_BYTES,
        });
    }
    Ok(bytes)
}

/// `git ls-files --stage` for one path: `<mode> <oid> <stage>\t<path>`.
fn list_index(path: &GitPath) -> GitCommand {
    let mut spec = std::ffi::OsString::from(":(literal)");
    spec.push(path.to_os_string());
    GitCommand::read([
        std::ffi::OsString::from("ls-files"),
        "-z".into(),
        "--stage".into(),
        "--".into(),
        spec,
    ])
}

/// `git ls-tree` for one path: `<mode> <type> <oid>\t<path>`.
fn list_commit(commit: &str, path: &GitPath) -> GitCommand {
    GitCommand::read([
        std::ffi::OsString::from("ls-tree"),
        "-z".into(),
        "--full-name".into(),
        commit.into(),
        "--".into(),
        path.to_os_string(),
    ])
}

/// Finds the one blob the listing names, checks its size, then reads it.
fn read_object(
    runner: &GitRunner,
    cwd: &Path,
    listing: GitCommand,
    path: &GitPath,
    cancel: &CancelToken,
) -> Result<Vec<u8>, FileError> {
    let listed = match runner.run(&listing, cwd, cancel) {
        Ok(out) => out.stdout,
        // `ls-tree` fails on a name that is not a commit: there is no such file there.
        Err(GitError::Failed { .. }) => return Err(FileError::NotFound),
        Err(e) => return Err(e.into()),
    };
    // Entries end with NUL; the head is `<mode> <type or stage> ...` up to a tab.
    let entry = listed
        .split(|b| *b == 0)
        .find(|e| !e.is_empty())
        .ok_or(FileError::NotFound)?;
    let mut parts = entry.splitn(2, |b| *b == b'\t');
    let head = parts
        .next()
        .map(String::from_utf8_lossy)
        .unwrap_or_default();
    // A pathspec also matches what is under a folder: only the entry for exactly this path is the file.
    if parts.next() != Some(path.as_bytes()) {
        return Err(FileError::NotAFile);
    }
    let fields: Vec<&str> = head.split(' ').collect();
    let (mode, oid) = match fields.as_slice() {
        // ls-files --stage: mode, oid, stage (only stage 0: a conflicted path has no one version)
        [mode, oid, stage] if *stage == "0" => (*mode, *oid),
        // ls-tree: mode, type, oid
        [mode, "blob", oid] => (*mode, *oid),
        _ => return Err(FileError::NotAFile),
    };
    // 120000 is a symlink and 160000 a submodule: neither is a file with text.
    if !(mode == "100644" || mode == "100755") {
        return Err(FileError::NotAFile);
    }
    let size = runner
        .run(&GitCommand::read(["cat-file", "-s", oid]), cwd, cancel)?
        .stdout;
    let size: u64 = String::from_utf8_lossy(&size).trim().parse().unwrap_or(0);
    if size > MAX_FILE_BYTES {
        return Err(FileError::TooLarge {
            size,
            limit: MAX_FILE_BYTES,
        });
    }
    Ok(runner
        .run(&GitCommand::read(["cat-file", "blob", oid]), cwd, cancel)?
        .stdout)
}
