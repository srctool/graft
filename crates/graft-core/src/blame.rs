// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Who last changed each line of a file, and how the file got there (Working Copy and Commit: "File history and
//! blame").

use std::collections::HashMap;
use std::path::Path;

use crate::file::{read_file_bytes, FileError, FileSource};
use crate::git::{CancelToken, GitCommand, GitError, GitRunner};
use crate::text::{decode, GitPath};

/// The file git itself suggests for commits blame should look past, such as a reformatting.
const IGNORE_REVS: &str = ".git-blame-ignore-revs";

/// As far as git looks for a NUL byte when it decides that a file is binary.
const BINARY_PROBE: usize = 8000;

/// A commit that wrote at least one line of the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlameCommit {
    /// All zeros for lines that are not committed yet.
    pub id: String,
    pub author: String,
    pub email: String,
    /// Unix seconds.
    pub time: i64,
    pub subject: String,
}

impl BlameCommit {
    pub fn is_uncommitted(&self) -> bool {
        self.id.bytes().all(|b| b == b'0')
    }
}

/// The version of the file before the commit that wrote a line: where "blame before this commit" goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Previous {
    pub id: String,
    pub path: GitPath,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlameLine {
    /// Index into [`Blame::commits`].
    pub commit: usize,
    /// The line's number in the commit that wrote it, from 1.
    pub original_line: u32,
    /// The line's number in the file that was blamed, from 1.
    pub final_line: u32,
    /// The file's name in that commit: not the blamed one after a rename or a copy.
    pub path: GitPath,
    pub previous: Option<Previous>,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Blame {
    pub commits: Vec<BlameCommit>,
    pub lines: Vec<BlameLine>,
}

/// One commit that changed the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileCommit {
    pub id: String,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub subject: String,
    /// git's letter: `A`, `M`, `D`, `R`, `C` or `T`.
    pub status: char,
    /// The file's name after this commit.
    pub path: GitPath,
    /// The name it had before, when this commit renamed or copied it.
    pub previous_path: Option<GitPath>,
}

#[derive(Debug, thiserror::Error)]
pub enum BlameError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    File(#[from] FileError),
    #[error("a binary file has no lines to blame")]
    Binary,
    #[error("{0} is not a commit of this repository")]
    NoCommit(String),
    #[error("git's output is not what was asked for: {0}")]
    Output(&'static str),
}

/// Blames `path` in `rev`, or in the working tree. Moves within a file and renames are followed, whitespace-only
/// changes are looked past, and so are the commits in `.git-blame-ignore-revs`. A binary file, and one over
/// [`crate::file::MAX_FILE_BYTES`], is refused.
pub fn blame(
    runner: &GitRunner,
    cwd: &Path,
    path: &GitPath,
    rev: Option<&str>,
    cancel: &CancelToken,
) -> Result<Blame, BlameError> {
    let commit = rev.map(|r| resolve(runner, cwd, r, cancel)).transpose()?;
    let source = match &commit {
        Some(id) => FileSource::Commit(id.clone()),
        None => FileSource::Worktree,
    };
    let bytes = read_file_bytes(runner, cwd, &source, path, cancel)?;
    if bytes.iter().take(BINARY_PROBE).any(|b| *b == 0) {
        return Err(BlameError::Binary);
    }

    // `--no-textconv`: a repository's configuration must not get a program run just because a file was opened.
    let mut args: Vec<std::ffi::OsString> = [
        "--literal-pathspecs",
        "blame",
        "--line-porcelain",
        "--no-textconv",
        "-w",
        "-M",
    ]
    .iter()
    .map(Into::into)
    .collect();
    // Not through a link: git would read, and quote in its error, whatever it points to.
    if std::fs::symlink_metadata(cwd.join(IGNORE_REVS)).is_ok_and(|m| m.is_file()) {
        args.push("--ignore-revs-file".into());
        args.push(IGNORE_REVS.into());
    }
    if let Some(id) = &commit {
        args.push(id.into());
    }
    args.push("--".into());
    args.push(path.to_os_string());
    let out = runner.run(&GitCommand::read(args), cwd, cancel)?;
    parse_blame(&out.stdout)
}

/// The commits that changed `path`, newest first, following renames; from `rev` or `HEAD`; at most `limit`.
pub fn file_history(
    runner: &GitRunner,
    cwd: &Path,
    path: &GitPath,
    rev: Option<&str>,
    limit: usize,
    cancel: &CancelToken,
) -> Result<Vec<FileCommit>, BlameError> {
    let commit = resolve(runner, cwd, rev.unwrap_or("HEAD"), cancel)?;
    let max = format!("--max-count={limit}");
    let mut args: Vec<std::ffi::OsString> = [
        "--literal-pathspecs",
        "log",
        "--follow",
        "-M",
        "-z",
        "--name-status",
        "--no-show-signature",
        "--format=%x01%H%x00%an%x00%ae%x00%at%x00%s",
        max.as_str(),
        commit.as_str(),
        "--",
    ]
    .iter()
    .map(Into::into)
    .collect();
    args.push(path.to_os_string());
    let out = runner.run(&GitCommand::read(args), cwd, cancel)?;
    parse_history(&out.stdout)
}

/// The full id of the commit `rev` names.
fn resolve(
    runner: &GitRunner,
    cwd: &Path,
    rev: &str,
    cancel: &CancelToken,
) -> Result<String, BlameError> {
    let spec = format!("{rev}^{{commit}}");
    let command = GitCommand::read(["rev-parse", "--verify", "-q", "--end-of-options", &spec]);
    match runner.run(&command, cwd, cancel) {
        Ok(out) => Ok(decode(&out.stdout).trim().to_owned()),
        Err(GitError::Failed { .. }) => Err(BlameError::NoCommit(rev.to_owned())),
        Err(e) => Err(e.into()),
    }
}

/// `--line-porcelain`: for every line a header `<id> <original> <final> [<count>]`, the commit's fields, and the
/// line itself after a tab.
fn parse_blame(out: &[u8]) -> Result<Blame, BlameError> {
    let mut blame = Blame::default();
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut rows = out.split(|b| *b == b'\n');
    while let Some(header) = rows.next() {
        if header.is_empty() {
            continue;
        }
        let header = decode(header);
        let mut words = header.split(' ');
        let id = words.next().unwrap_or_default().to_owned();
        let mut number = || {
            words
                .next()
                .and_then(|w| w.parse().ok())
                .ok_or(BlameError::Output("a blamed line has no number"))
        };
        let original_line = number()?;
        let final_line = number()?;
        let mut commit = BlameCommit {
            id: id.clone(),
            author: String::new(),
            email: String::new(),
            time: 0,
            subject: String::new(),
        };
        let mut file = GitPath::from("");
        let mut previous = None;
        let text = loop {
            let row = rows
                .next()
                .ok_or(BlameError::Output("a blamed line is cut short"))?;
            if let Some(text) = row.strip_prefix(b"\t") {
                break decode(text.strip_suffix(b"\r").unwrap_or(text)).into_owned();
            }
            let at = row.iter().position(|b| *b == b' ').unwrap_or(row.len());
            let (key, value) = (&row[..at], row.get(at + 1..).unwrap_or_default());
            match key {
                b"author" => commit.author = decode(value).into_owned(),
                b"author-mail" => {
                    commit.email = decode(value)
                        .trim_start_matches('<')
                        .trim_end_matches('>')
                        .to_owned();
                }
                b"author-time" => {
                    commit.time = decode(value)
                        .parse()
                        .map_err(|_| BlameError::Output("a commit has no time"))?;
                }
                b"summary" => commit.subject = decode(value).into_owned(),
                b"filename" => file = unquote(value),
                b"previous" => {
                    let value_at = value.iter().position(|b| *b == b' ');
                    previous = value_at.map(|at| Previous {
                        id: decode(&value[..at]).into_owned(),
                        path: unquote(&value[at + 1..]),
                    });
                }
                _ => {}
            }
        };
        let index = *seen.entry(id).or_insert_with(|| {
            blame.commits.push(commit);
            blame.commits.len() - 1
        });
        blame.lines.push(BlameLine {
            commit: index,
            original_line,
            final_line,
            path: file,
            previous,
            text,
        });
    }
    Ok(blame)
}

/// A path as porcelain output writes it: as it is, or in C quotes when it holds a quote, a backslash or a
/// control character.
fn unquote(value: &[u8]) -> GitPath {
    let Some(inner) = value
        .strip_prefix(b"\"")
        .and_then(|v| v.strip_suffix(b"\""))
    else {
        return GitPath::from_bytes(value);
    };
    let mut out = Vec::with_capacity(inner.len());
    let mut bytes = inner.iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        if byte != b'\\' {
            out.push(byte);
            continue;
        }
        match bytes.next() {
            Some(b'a') => out.push(7),
            Some(b'b') => out.push(8),
            Some(b'f') => out.push(12),
            Some(b'n') => out.push(b'\n'),
            Some(b'r') => out.push(b'\r'),
            Some(b't') => out.push(b'\t'),
            Some(b'v') => out.push(11),
            Some(first @ b'0'..=b'7') => {
                let mut code = u32::from(first - b'0');
                for _ in 0..2 {
                    if let Some(next @ b'0'..=b'7') = bytes.peek().copied() {
                        code = code * 8 + u32::from(next - b'0');
                        bytes.next();
                    }
                }
                out.push(code as u8);
            }
            Some(other) => out.push(other),
            None => out.push(b'\\'),
        }
    }
    GitPath::from_bytes(out)
}

/// `log -z --name-status` with a format that starts each commit with 0x01: five fields, then the status on a
/// line of its own, then one path, or two for a rename or a copy.
fn parse_history(out: &[u8]) -> Result<Vec<FileCommit>, BlameError> {
    const CUT: BlameError = BlameError::Output("a history entry is cut short");
    let mut fields = out.split(|b| *b == 0).peekable();
    let mut commits = Vec::new();
    while let Some(first) = fields.next() {
        let Some(id) = first.strip_prefix(b"\x01") else {
            continue;
        };
        let mut next = || fields.next().ok_or(CUT);
        let author = decode(next()?).into_owned();
        let email = decode(next()?).into_owned();
        let time = decode(next()?)
            .parse()
            .map_err(|_| BlameError::Output("a commit has no time"))?;
        let subject = decode(next()?).into_owned();
        let status = next()?;
        let status = status
            .iter()
            .find(|b| b.is_ascii_uppercase())
            .map(|b| char::from(*b))
            .ok_or(BlameError::Output("a history entry has no status"))?;
        let mut path = GitPath::from_bytes(next()?);
        let mut previous_path = None;
        if matches!(status, 'R' | 'C') {
            previous_path = Some(path);
            path = GitPath::from_bytes(next()?);
        }
        commits.push(FileCommit {
            id: decode(id).into_owned(),
            author,
            email,
            time,
            subject,
            status,
            path,
            previous_path,
        });
    }
    Ok(commits)
}
