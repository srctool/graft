// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Shelves (Shelves, ADR-5): named sets of changes kept as commits under `refs/graft/shelves/<ulid>`, parent =
//! the commit they were made on, metadata in trailers (Storage Formats, Shelf commit v1).
//!
//! A deleted shelf moves to `refs/graft/shelves-trash/<ulid>` and is purged after [`KEEP_SECONDS`]; when it
//! was deleted is read from that ref's reflog.
//!
//! Everything but `list`, `files` and `export` changes the repository: the caller holds the write queue.

use std::collections::hash_map::RandomState;
use std::ffi::OsString;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::diff::{read_diff, DiffError, DiffOptions, DiffTarget, FileDiff};
use crate::git::{CancelToken, GitCommand, GitError, GitRunner};
use crate::stage::{apply_selection, build_patch, Direction, Selection, StageError};
use crate::text::GitPath;

pub const KEEP_SECONDS: u64 = 30 * 24 * 60 * 60;
/// An untracked file over this is shelved only when the user says so.
pub const LARGE_BYTES: u64 = 50 * 1024 * 1024;
const FORMAT_VERSION: u32 = 1;
const LIVE: &str = "refs/graft/shelves/";
const TRASH: &str = "refs/graft/shelves-trash/";

#[derive(Debug, thiserror::Error)]
pub enum ShelfError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Diff(#[from] DiffError),
    #[error(transparent)]
    Stage(#[from] StageError),
    #[error("that shelf is no longer there")]
    Gone,
    #[error("there is nothing to shelve")]
    Nothing,
    #[error("there is no commit to shelve against yet")]
    NoCommit,
    #[error("{0} is over 50 MB and would be copied into the repository")]
    Large(String),
    #[error("that shelf was made by a newer Graft and can only be read")]
    Newer,
    #[error("your local changes are in the way: commit or stash them first")]
    DirtyWorktree,
    #[error("that patch does not apply here")]
    Patch,
    #[error("the two shelves change the same lines")]
    Clash,
    #[error("{0} is not a valid name")]
    Name(String),
    #[error("could not write the shelf: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shelf {
    pub id: String,
    pub commit: String,
    pub base: String,
    /// Unix seconds.
    pub time: u64,
    pub name: String,
    pub description: String,
    pub branch: Option<String>,
    pub changelist: Option<String>,
    pub files: usize,
    /// Made by a newer Graft: shown, never rewritten.
    pub newer: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShelfFile {
    pub path: GitPath,
    pub status: char,
}

/// Part of a shelf or of the working tree: a whole file (`None`) or some of its hunks and lines.
pub type Picked = (GitPath, Option<Selection>);

#[derive(Clone, Debug, Default)]
pub struct ShelveOptions {
    pub name: String,
    pub description: String,
    pub changelist: Option<String>,
    /// Copy without removing from the working tree.
    pub keep: bool,
    pub allow_large: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Restored {
    Done,
    /// Files are in conflict; the shelf is kept.
    Conflicts,
}

pub struct Shelves<'a> {
    pub runner: &'a GitRunner,
    pub cwd: &'a Path,
    pub git_dir: &'a Path,
    pub cancel: &'a CancelToken,
}

/// A ULID: 48 bits of milliseconds and 80 random bits, in Crockford base 32.
fn ulid() -> String {
    const DIGITS: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let random = || u128::from(RandomState::new().build_hasher().finish());
    let value = (millis << 80) | ((random() << 64 | random()) & ((1 << 80) - 1));
    (0..26)
        .rev()
        .map(|at| char::from(DIGITS[(value >> (at * 5)) as usize & 31]))
        .collect()
}

fn literal(path: &GitPath) -> OsString {
    let mut spec = OsString::from(":(literal)");
    spec.push(path.to_os_string());
    spec
}

fn args<const N: usize>(
    fixed: [&str; N],
    rest: impl IntoIterator<Item = OsString>,
) -> Vec<OsString> {
    fixed.iter().map(OsString::from).chain(rest).collect()
}

/// The message of a shelf commit.
fn message(name: &str, description: &str, trailers: &[(&str, String)]) -> String {
    let mut text = format!("{}\n\n", name.trim().replace('\n', " "));
    if !description.trim().is_empty() {
        text.push_str(description.trim());
        text.push_str("\n\n");
    }
    text.push_str(&format!("Graft-Shelf-Version: {FORMAT_VERSION}\n"));
    for (key, value) in trailers {
        text.push_str(&format!("{key}: {value}\n"));
    }
    text
}

struct Parsed {
    name: String,
    description: String,
    version: u32,
    trailers: Vec<(String, String)>,
}

fn parse_message(text: &str) -> Parsed {
    let text = text.trim_end();
    let (head, tail) = text.rsplit_once("\n\n").unwrap_or((text, ""));
    let trailers: Vec<(String, String)> = tail
        .lines()
        .filter_map(|l| l.split_once(": "))
        .filter(|(k, _)| k.starts_with("Graft-"))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    let (name, description) = head.split_once('\n').unwrap_or((head, ""));
    let version = trailers
        .iter()
        .find(|(k, _)| k == "Graft-Shelf-Version")
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(FORMAT_VERSION);
    Parsed {
        name: name.trim().to_owned(),
        description: description.trim().to_owned(),
        version,
        trailers,
    }
}

impl Shelves<'_> {
    fn raw(&self, args: Vec<OsString>) -> Result<Vec<u8>, GitError> {
        let command = GitCommand::read(args);
        Ok(self.runner.run(&command, self.cwd, self.cancel)?.stdout)
    }

    fn read(&self, parts: &[&str]) -> Result<String, GitError> {
        let out = self.raw(parts.iter().map(OsString::from).collect())?;
        Ok(String::from_utf8_lossy(&out).trim_end().to_owned())
    }

    fn write(&self, args: Vec<OsString>, input: Option<Vec<u8>>) -> Result<String, GitError> {
        let mut command = GitCommand::write(args);
        if let Some(input) = input {
            command = command.with_input(input);
        }
        let out = self.runner.run(&command, self.cwd, self.cancel)?;
        Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
    }

    fn resolve(&self, name: &str) -> Option<String> {
        self.read(&["rev-parse", "--verify", "-q", name]).ok()
    }

    fn head(&self) -> Result<String, ShelfError> {
        self.resolve("HEAD^{commit}").ok_or(ShelfError::NoCommit)
    }

    fn branch(&self) -> Option<String> {
        self.read(&["symbolic-ref", "-q", "--short", "HEAD"]).ok()
    }

    /// Runs `job` with a throwaway index, so the real one is never touched.
    fn with_index<T>(
        &self,
        tree: &str,
        job: impl FnOnce(&Shelves<'_>) -> Result<T, ShelfError>,
    ) -> Result<T, ShelfError> {
        let index: PathBuf = self.git_dir.join("graft-shelf-index");
        let runner = self.runner.clone().with_env("GIT_INDEX_FILE", &index);
        let with = Shelves {
            runner: &runner,
            cwd: self.cwd,
            git_dir: self.git_dir,
            cancel: self.cancel,
        };
        let result = with
            .write(args(["read-tree", tree], []), None)
            .map_err(ShelfError::from)
            .and_then(|_| job(&with));
        let _ = fs::remove_file(&index);
        result
    }

    /// A shelf commit, made as Graft so it carries nothing personal.
    fn commit(&self, tree: &str, base: &str, message: &str) -> Result<String, ShelfError> {
        let mut runner = self.runner.clone();
        for (key, value) in [
            ("GIT_AUTHOR_NAME", "Graft"),
            ("GIT_AUTHOR_EMAIL", "graft@localhost"),
            ("GIT_COMMITTER_NAME", "Graft"),
            ("GIT_COMMITTER_EMAIL", "graft@localhost"),
        ] {
            runner = runner.with_env(key, value);
        }
        let with = Shelves {
            runner: &runner,
            ..*self
        };
        Ok(with.write(
            args(
                ["commit-tree", "--no-gpg-sign", tree, "-p", base, "-F", "-"],
                [],
            ),
            Some(message.as_bytes().to_vec()),
        )?)
    }

    /// Moves a ref only if it is still at `old` (empty: it must not exist).
    fn point(&self, name: &str, new: &str, old: &str) -> Result<(), ShelfError> {
        self.write(args(["update-ref", name, new, old], []), None)?;
        Ok(())
    }

    fn unpoint(&self, name: &str, old: &str) -> Result<(), ShelfError> {
        self.write(args(["update-ref", "-d", name, old], []), None)?;
        Ok(())
    }

    fn files_of(&self, commit: &str) -> Result<Vec<ShelfFile>, ShelfError> {
        let out = self.raw(args(
            [
                "diff-tree",
                "-r",
                "-z",
                "--no-renames",
                "--name-status",
                &format!("{commit}^1"),
                commit,
                "--",
            ],
            [],
        ))?;
        let mut parts = out.split(|b| *b == 0).filter(|p| !p.is_empty());
        let mut files = Vec::new();
        while let (Some(status), Some(path)) = (parts.next(), parts.next()) {
            files.push(ShelfFile {
                path: GitPath::from_bytes(path),
                status: status.first().map_or('M', |b| *b as char),
            });
        }
        Ok(files)
    }

    fn shelf(&self, id: &str, commit: &str) -> Result<Shelf, ShelfError> {
        let out = self.read(&["log", "-1", "--format=%P%x00%at%x00%B", commit, "--"])?;
        let mut f = out.splitn(3, '\0');
        let mut next = || f.next().unwrap_or_default();
        let (parents, time, body) = (next(), next(), next());
        let parsed = parse_message(body);
        let trailer = |key: &str| {
            parsed
                .trailers
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
        };
        Ok(Shelf {
            id: id.to_owned(),
            commit: commit.to_owned(),
            base: parents.split(' ').next().unwrap_or_default().to_owned(),
            time: time.parse().unwrap_or_default(),
            branch: trailer("Graft-Branch").filter(|b| b != "(detached)"),
            changelist: trailer("Graft-Changelist"),
            files: self.files_of(commit)?.len(),
            newer: parsed.version > FORMAT_VERSION,
            name: parsed.name,
            description: parsed.description,
        })
    }

    fn under(&self, prefix: &str) -> Result<Vec<Shelf>, ShelfError> {
        let out = self.read(&[
            "for-each-ref",
            "--format=%(refname)%00%(objectname)",
            prefix,
        ])?;
        let mut shelves = out
            .lines()
            .filter_map(|l| l.split_once('\0'))
            .filter_map(|(name, commit)| Some((name.strip_prefix(prefix)?, commit)))
            .map(|(id, commit)| self.shelf(id, commit))
            .collect::<Result<Vec<_>, _>>()?;
        // A ULID sorts by when it was made.
        shelves.sort_by(|a, b| b.id.cmp(&a.id));
        Ok(shelves)
    }

    /// Newest first.
    pub fn list(&self) -> Result<Vec<Shelf>, ShelfError> {
        self.under(LIVE)
    }

    pub fn deleted(&self) -> Result<Vec<Shelf>, ShelfError> {
        self.under(TRASH)
    }

    fn find(&self, id: &str) -> Result<Shelf, ShelfError> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(ShelfError::Gone);
        }
        let commit = self
            .resolve(&format!("{LIVE}{id}"))
            .ok_or(ShelfError::Gone)?;
        self.shelf(id, &commit)
    }

    fn writable(&self, id: &str) -> Result<Shelf, ShelfError> {
        let shelf = self.find(id)?;
        if shelf.newer {
            return Err(ShelfError::Newer);
        }
        Ok(shelf)
    }

    pub fn files(&self, id: &str) -> Result<Vec<ShelfFile>, ShelfError> {
        let shelf = self.find(id)?;
        self.files_of(&shelf.commit)
    }

    fn untracked(&self) -> Result<Vec<GitPath>, ShelfError> {
        let out = self.raw(args(
            ["ls-files", "-z", "--others", "--exclude-standard"],
            [],
        ))?;
        Ok(out
            .split(|b| *b == 0)
            .filter(|p| !p.is_empty())
            .map(GitPath::from_bytes)
            .collect())
    }

    /// The unstaged diff of one file, as the view read it.
    fn unstaged(&self, path: &GitPath, context: u32) -> Result<FileDiff, ShelfError> {
        let options = DiffOptions {
            context_lines: context,
            ..DiffOptions::default()
        };
        let diff = read_diff(
            self.runner,
            self.cwd,
            &DiffTarget::Unstaged,
            options,
            std::slice::from_ref(path),
            self.cancel,
        )?;
        diff.files
            .into_iter()
            .find(|f| f.file.path == *path)
            .ok_or(ShelfError::Nothing)
    }

    /// Puts `picked` aside and, unless `keep`, takes it out of the working tree. Returns the shelf's id.
    pub fn shelve(
        &self,
        picked: &[Picked],
        context: u32,
        options: &ShelveOptions,
    ) -> Result<String, ShelfError> {
        if options.name.trim().is_empty() {
            return Err(ShelfError::Name("an empty name".to_owned()));
        }
        let head = self.head()?;
        let untracked = self.untracked()?;
        let mut new_files = Vec::new();
        let mut partial = Vec::new();
        for (path, selection) in picked {
            if let Some(selection) = selection {
                partial.push((path, self.unstaged(path, context)?, selection));
                continue;
            }
            if untracked.contains(path) {
                let size = fs::symlink_metadata(self.cwd.join(path.to_os_string()))?.len();
                if size > LARGE_BYTES && !options.allow_large {
                    return Err(ShelfError::Large(path.display().into_owned()));
                }
                new_files.push(path.display().into_owned());
            }
        }
        if picked.is_empty() {
            return Err(ShelfError::Nothing);
        }
        let tree = self.with_index(&head, |with| {
            for (path, selection) in picked {
                if selection.is_none() {
                    with.write(args(["add", "-A", "-f", "--"], [literal(path)]), None)?;
                }
            }
            for (_, diff, selection) in &partial {
                apply_selection(
                    with.runner,
                    with.cwd,
                    diff,
                    selection,
                    Direction::Stage,
                    with.cancel,
                )?;
            }
            Ok(with.write(args(["write-tree"], []), None)?)
        })?;
        if Some(&tree) == self.resolve(&format!("{head}^{{tree}}")).as_ref() {
            return Err(ShelfError::Nothing);
        }
        let worktree = self.read(&["rev-parse", "--show-toplevel"])?;
        let folder = Path::new(&worktree)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut trailers = vec![
            (
                "Graft-Branch",
                self.branch().unwrap_or_else(|| "(detached)".to_owned()),
            ),
            ("Graft-Worktree", folder),
        ];
        // The trailer is a comma list, so a name that would break it is left out of it.
        new_files.retain(|p| !p.contains(", ") && !p.contains('\n'));
        if !new_files.is_empty() {
            trailers.push(("Graft-Untracked", new_files.join(", ")));
        }
        if let Some(list) = &options.changelist {
            trailers.push(("Graft-Changelist", list.replace('\n', " ")));
        }
        let commit = self.commit(
            &tree,
            &head,
            &message(&options.name, &options.description, &trailers),
        )?;
        let id = ulid();
        self.point(&format!("{LIVE}{id}"), &commit, "")?;

        if !options.keep {
            for (_, diff, selection) in &partial {
                if let Some((patch, zero)) = build_patch(diff, selection, Direction::Unstage)? {
                    let mut apply = args(["apply", "-R", "--whitespace=nowarn"], []);
                    if zero {
                        apply.push("--unidiff-zero".into());
                    }
                    apply.push("-".into());
                    self.write(apply, Some(patch))?;
                }
            }
            for (path, selection) in picked {
                if selection.is_none() {
                    self.discard(path, &head, untracked.contains(path))?;
                }
            }
        }
        Ok(id)
    }

    /// Takes a whole file back to `HEAD`, index and working tree.
    fn discard(&self, path: &GitPath, head: &str, untracked: bool) -> Result<(), ShelfError> {
        let file = self.cwd.join(path.to_os_string());
        let in_head = !self
            .raw(args(["ls-tree", "-z", head, "--"], [literal(path)]))?
            .is_empty();
        if in_head {
            self.write(
                args(
                    ["restore", "--staged", "--worktree", "--source", head, "--"],
                    [literal(path)],
                ),
                None,
            )?;
            return Ok(());
        }
        if !untracked {
            self.write(
                args(
                    ["rm", "--cached", "--quiet", "--force", "--"],
                    [literal(path)],
                ),
                None,
            )?;
        }
        if fs::symlink_metadata(&file).is_ok_and(|m| !m.is_dir()) {
            fs::remove_file(&file)?;
        }
        Ok(())
    }

    /// The tree of `commit`'s base with only `picked` of its changes.
    fn part(&self, shelf: &Shelf, picked: &[Picked], context: u32) -> Result<String, ShelfError> {
        let target = DiffTarget::Between {
            from: shelf.base.clone(),
            to: shelf.commit.clone(),
        };
        let mut hunks = Vec::new();
        for (path, selection) in picked {
            if let Some(selection) = selection {
                let options = DiffOptions {
                    context_lines: context,
                    ..DiffOptions::default()
                };
                let diff = read_diff(
                    self.runner,
                    self.cwd,
                    &target,
                    options,
                    std::slice::from_ref(path),
                    self.cancel,
                )?;
                let file = diff.files.into_iter().find(|f| f.file.path == *path);
                hunks.push((file.ok_or(ShelfError::Nothing)?, selection));
            }
        }
        self.with_index(&shelf.base, |with| {
            for (path, selection) in picked {
                if selection.is_some() {
                    continue;
                }
                let entry = with.raw(args(
                    ["ls-tree", "-z", &shelf.commit, "--"],
                    [literal(path)],
                ))?;
                if entry.is_empty() {
                    with.write(
                        args(
                            ["update-index", "--force-remove", "--"],
                            [path.to_os_string()],
                        ),
                        None,
                    )?;
                } else {
                    with.write(
                        args(["update-index", "-z", "--index-info"], []),
                        Some(entry),
                    )?;
                }
            }
            for (file, selection) in &hunks {
                apply_selection(
                    with.runner,
                    with.cwd,
                    file,
                    selection,
                    Direction::Stage,
                    with.cancel,
                )?;
            }
            Ok(with.write(args(["write-tree"], []), None)?)
        })
    }

    fn patch(&self, from: &str, to: &str) -> Result<Vec<u8>, ShelfError> {
        Ok(self.raw(args(
            [
                "diff",
                "--binary",
                "--full-index",
                "--no-renames",
                "--no-ext-diff",
                "--no-textconv",
                from,
                to,
                "--",
            ],
            [],
        ))?)
    }

    fn unmerged(&self) -> Result<bool, ShelfError> {
        Ok(!self.raw(args(["ls-files", "-u", "-z"], []))?.is_empty())
    }

    /// Applies a patch to the working tree, merging three ways when the files moved on.
    fn restore_patch(&self, patch: Vec<u8>, paths: &[GitPath]) -> Result<Restored, ShelfError> {
        let apply = |extra: &str| {
            let mut a = args(["apply", "--whitespace=nowarn"], []);
            if !extra.is_empty() {
                a.push(extra.into());
            }
            a.push("-".into());
            self.write(a, Some(patch.clone()))
        };
        if apply("").is_ok() {
            return Ok(Restored::Done);
        }
        // Three-way goes through the index; what was not staged before is unstaged again after.
        let staged = self.raw(args(["diff", "--cached", "--name-only", "-z"], []))?;
        let result = apply("--3way");
        let outcome = match result {
            Ok(_) => Restored::Done,
            Err(_) if self.unmerged()? => Restored::Conflicts,
            Err(GitError::Failed { .. }) => return Err(ShelfError::DirtyWorktree),
            Err(error) => return Err(error.into()),
        };
        let was_staged: Vec<&[u8]> = staged.split(|b| *b == 0).collect();
        let unmerged = self.raw(args(["diff", "--name-only", "--diff-filter=U", "-z"], []))?;
        let conflicted: Vec<&[u8]> = unmerged.split(|b| *b == 0).collect();
        let unstage: Vec<OsString> = paths
            .iter()
            .filter(|p| !was_staged.contains(&p.as_bytes()) && !conflicted.contains(&p.as_bytes()))
            .map(literal)
            .collect();
        if !unstage.is_empty() {
            self.write(args(["reset", "--quiet", "HEAD", "--"], unstage), None)?;
        }
        Ok(outcome)
    }

    /// Restores `picked` (empty: everything). With `remove`, what was restored leaves the shelf, unless it
    /// conflicts.
    pub fn restore(
        &self,
        id: &str,
        picked: &[Picked],
        context: u32,
        remove: bool,
    ) -> Result<Restored, ShelfError> {
        let shelf = if remove {
            self.writable(id)?
        } else {
            self.find(id)?
        };
        let all = self.files_of(&shelf.commit)?;
        let (tree, paths) = if picked.is_empty() {
            let paths = all.iter().map(|f| f.path.clone()).collect::<Vec<_>>();
            (shelf.commit.clone(), paths)
        } else {
            let paths = picked.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>();
            (self.part(&shelf, picked, context)?, paths)
        };
        let patch = self.patch(&shelf.base, &tree)?;
        if patch.is_empty() {
            return Err(ShelfError::Nothing);
        }
        // Worked out before anything is written: what stays on the shelf afterwards.
        let left = if remove && !picked.is_empty() {
            let shelved = format!("{}^{{tree}}", shelf.commit);
            let rest = self.with_index(&shelved, |with| {
                with.write(
                    args(["apply", "--cached", "-R", "--whitespace=nowarn", "-"], []),
                    Some(patch.clone()),
                )?;
                Ok(with.write(args(["write-tree"], []), None)?)
            })?;
            Some(rest)
        } else {
            None
        };
        let outcome = self.restore_patch(patch, &paths)?;
        if !remove || outcome == Restored::Conflicts {
            return Ok(outcome);
        }
        let base_tree = self.resolve(&format!("{}^{{tree}}", shelf.base));
        match left {
            Some(rest) if Some(&rest) != base_tree.as_ref() => self.rewrite(&shelf, &rest, None)?,
            _ => self.delete(id)?,
        }
        Ok(outcome)
    }

    /// Restores a shelf on a new branch made at the commit it was shelved on.
    pub fn restore_to_branch(&self, id: &str, branch: &str) -> Result<Restored, ShelfError> {
        if branch.starts_with('-')
            || self
                .read(&["check-ref-format", "--branch", branch])
                .is_err()
        {
            return Err(ShelfError::Name(branch.to_owned()));
        }
        let shelf = self.writable(id)?;
        self.write(args(["switch", "-c", branch, &shelf.base], []), None)
            .map_err(|_| ShelfError::DirtyWorktree)?;
        self.restore(id, &[], 3, true)
    }

    /// The same shelf commit with another tree or message, in place.
    fn rewrite(
        &self,
        shelf: &Shelf,
        tree: &str,
        words: Option<(&str, &str)>,
    ) -> Result<(), ShelfError> {
        let body = self.read(&["log", "-1", "--format=%B", &shelf.commit, "--"])?;
        let parsed = parse_message(&body);
        let trailers: Vec<(&str, String)> = parsed
            .trailers
            .iter()
            .filter(|(k, _)| k != "Graft-Shelf-Version")
            .map(|(k, v)| (k.as_str(), v.clone()))
            .collect();
        let (name, description) = words.unwrap_or((&parsed.name, &parsed.description));
        let commit = self.commit(tree, &shelf.base, &message(name, description, &trailers))?;
        self.point(&format!("{LIVE}{}", shelf.id), &commit, &shelf.commit)
    }

    pub fn rename(&self, id: &str, name: &str, description: &str) -> Result<(), ShelfError> {
        if name.trim().is_empty() {
            return Err(ShelfError::Name("an empty name".to_owned()));
        }
        let shelf = self.writable(id)?;
        let tree = format!("{}^{{tree}}", shelf.commit);
        let tree = self.resolve(&tree).ok_or(ShelfError::Gone)?;
        self.rewrite(&shelf, &tree, Some((name, description)))
    }

    /// Adds `other`'s changes to `id`'s, as a new shelf on `id`'s base. Both stay.
    pub fn merge(&self, id: &str, other: &str, name: &str) -> Result<String, ShelfError> {
        let (first, second) = (self.find(id)?, self.find(other)?);
        let patch = self.patch(&second.base, &second.commit)?;
        let tree = self.with_index(&format!("{}^{{tree}}", first.commit), |with| {
            with.write(
                args(
                    ["apply", "--cached", "--3way", "--whitespace=nowarn", "-"],
                    [],
                ),
                Some(patch.clone()),
            )
            .map_err(|_| ShelfError::Clash)?;
            with.write(args(["write-tree"], []), None)
                .map_err(|_| ShelfError::Clash)
        })?;
        let trailers = [(
            "Graft-Branch",
            first
                .branch
                .clone()
                .unwrap_or_else(|| "(detached)".to_owned()),
        )];
        let commit = self.commit(&tree, &first.base, &message(name, "", &trailers))?;
        let id = ulid();
        self.point(&format!("{LIVE}{id}"), &commit, "")?;
        Ok(id)
    }

    /// Moves a shelf to the recycle bin, and empties what has been there too long.
    pub fn delete(&self, id: &str) -> Result<(), ShelfError> {
        let shelf = self.find(id)?;
        self.write(
            args(
                [
                    "update-ref",
                    "--create-reflog",
                    "-m",
                    "shelf deleted",
                    &format!("{TRASH}{id}"),
                    &shelf.commit,
                ],
                [],
            ),
            None,
        )?;
        self.unpoint(&format!("{LIVE}{id}"), &shelf.commit)?;
        self.purge()
    }

    pub fn undelete(&self, id: &str) -> Result<(), ShelfError> {
        let shelf = self
            .deleted()?
            .into_iter()
            .find(|s| s.id == id)
            .ok_or(ShelfError::Gone)?;
        self.point(&format!("{LIVE}{id}"), &shelf.commit, "")?;
        self.unpoint(&format!("{TRASH}{id}"), &shelf.commit)
    }

    /// Removes what was deleted over 30 days ago.
    pub fn purge(&self) -> Result<(), ShelfError> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        for shelf in self.deleted()? {
            let name = format!("{TRASH}{}", shelf.id);
            let at = self.read(&["reflog", "show", "-1", "--date=unix", "--format=%gd", &name])?;
            let deleted: Option<u64> = at
                .rsplit_once("@{")
                .and_then(|(_, t)| t.strip_suffix('}'))
                .and_then(|t| t.parse().ok());
            if deleted.is_some_and(|t| now.saturating_sub(t) > KEEP_SECONDS) {
                self.unpoint(&name, &shelf.commit)?;
            }
        }
        Ok(())
    }

    /// The shelf as a patch that `git apply` takes.
    pub fn export(&self, id: &str) -> Result<Vec<u8>, ShelfError> {
        let shelf = self.find(id)?;
        self.patch(&shelf.base, &shelf.commit)
    }

    /// A shelf made from a patch, on `HEAD`. The working tree is not touched.
    pub fn import(&self, name: &str, patch: &[u8]) -> Result<String, ShelfError> {
        if name.trim().is_empty() {
            return Err(ShelfError::Name("an empty name".to_owned()));
        }
        let head = self.head()?;
        let tree = self.with_index(&head, |with| {
            with.write(
                args(["apply", "--cached", "--whitespace=nowarn", "-"], []),
                Some(patch.to_vec()),
            )
            .map_err(|_| ShelfError::Patch)?;
            Ok(with.write(args(["write-tree"], []), None)?)
        })?;
        let branch = self.branch().unwrap_or_else(|| "(detached)".to_owned());
        let commit = self.commit(
            &tree,
            &head,
            &message(name, "", &[("Graft-Branch", branch)]),
        )?;
        let id = ulid();
        self.point(&format!("{LIVE}{id}"), &commit, "")?;
        Ok(id)
    }
}
