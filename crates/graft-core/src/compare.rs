// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Two revisions side by side (Compare Branches): what each has that the other doesn't, the files that differ,
//! and whether merging them would conflict. Nothing in the repository's refs or working tree is touched.

use std::path::Path;

use crate::diff::{
    changed_files_command, parse_changed_files, patch_command, ChangedFile, DiffOptions, DiffTarget,
};
use crate::git::{CancelToken, GitCommand, GitError, GitRunner, ParseError};
use crate::text::{decode, GitPath};

/// The most commits listed on one side; the counts say how many there are.
pub const COMMIT_LIMIT: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub id: String,
    pub time: i64,
    pub author: String,
    pub subject: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comparison {
    pub base: String,
    pub target: String,
    /// `None` when the two share no history.
    pub merge_base: Option<String>,
    /// How many commits the target has that the base lacks, and the other way round.
    pub ahead: usize,
    pub behind: usize,
    pub ahead_commits: Vec<Commit>,
    pub behind_commits: Vec<Commit>,
    pub files: Vec<ChangedFile>,
    /// The files a merge of the target into the base would leave in conflict; `None` when it can't be tried.
    pub conflicts: Option<Vec<GitPath>>,
}

#[derive(Debug, thiserror::Error)]
pub enum CompareError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Parse(#[from] ParseError),
    #[error("{0} is not a branch, tag or commit of this repository")]
    NoCommit(String),
}

struct Repo<'a> {
    runner: &'a GitRunner,
    cwd: &'a Path,
    cancel: &'a CancelToken,
}

impl Repo<'_> {
    fn text<const N: usize>(&self, args: [&str; N]) -> Result<String, GitError> {
        let out = self
            .runner
            .run(&GitCommand::read(args), self.cwd, self.cancel)?;
        Ok(decode(&out.stdout).trim().to_owned())
    }

    fn resolve(&self, name: &str) -> Result<String, CompareError> {
        let spec = format!("{name}^{{commit}}");
        match self.text(["rev-parse", "--verify", "-q", "--end-of-options", &spec]) {
            Ok(id) => Ok(id),
            Err(GitError::Failed { .. }) => Err(CompareError::NoCommit(name.to_owned())),
            Err(e) => Err(e.into()),
        }
    }

    fn merge_base(&self, a: &str, b: &str) -> Result<Option<String>, CompareError> {
        match self.text(["merge-base", a, b]) {
            Ok(id) => Ok(Some(id)),
            // Exit 1 and no words: unrelated histories.
            Err(GitError::Failed { code: Some(1), .. }) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// The newest commits of `range`, an `a..b` of object names.
    fn commits(&self, range: &str) -> Result<Vec<Commit>, CompareError> {
        let max = format!("--max-count={COMMIT_LIMIT}");
        let command = GitCommand::read([
            "log",
            "--no-show-signature",
            "-z",
            "--format=%H%x00%ct%x00%an%x00%s",
            &max,
            range,
            "--",
        ]);
        let out = self.runner.run(&command, self.cwd, self.cancel)?.stdout;
        let fields: Vec<&[u8]> = out.split(|b| *b == 0).collect();
        fields
            .chunks_exact(4)
            .map(|f| {
                Ok(Commit {
                    id: decode(f[0]).into_owned(),
                    time: decode(f[1])
                        .parse()
                        .map_err(|_| ParseError("a commit has no time".to_owned()))?,
                    author: decode(f[2]).into_owned(),
                    subject: decode(f[3]).into_owned(),
                })
            })
            .collect()
    }

    fn conflicts(&self, base: &str, target: &str) -> Result<Option<Vec<GitPath>>, CompareError> {
        // Exit 1 is the answer "there are conflicts", with the files on stdout.
        let command = GitCommand::read([
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            "-z",
            base,
            target,
        ])
        .allowing_exit(1);
        match self.runner.run(&command, self.cwd, self.cancel) {
            Ok(out) => Ok(Some(
                out.stdout
                    .split(|b| *b == 0)
                    .skip(1)
                    .filter(|f| !f.is_empty())
                    .map(GitPath::from_bytes)
                    .collect(),
            )),
            Err(GitError::Failed { .. }) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}

/// The tree the target's changes are read from: with `direct` the base as it is now, else the merge base (what
/// a pull request shows).
fn from(base: &str, merge_base: Option<&str>, direct: bool) -> String {
    match merge_base {
        Some(shared) if !direct => shared.to_owned(),
        _ => base.to_owned(),
    }
}

/// Compares the revisions `base` and `target`.
pub fn compare(
    runner: &GitRunner,
    cwd: &Path,
    base: &str,
    target: &str,
    direct: bool,
    cancel: &CancelToken,
) -> Result<Comparison, CompareError> {
    let repo = Repo {
        runner,
        cwd,
        cancel,
    };
    let base = repo.resolve(base)?;
    let target = repo.resolve(target)?;
    let merge_base = repo.merge_base(&base, &target)?;
    let range = format!("{base}...{target}");
    let counts = repo.text(["rev-list", "--left-right", "--count", &range, "--"])?;
    let mut counts = counts.split_whitespace().map(str::parse::<usize>);
    let (Some(Ok(behind)), Some(Ok(ahead))) = (counts.next(), counts.next()) else {
        return Err(ParseError("rev-list printed no counts".to_owned()).into());
    };
    let trees = DiffTarget::Between {
        from: from(&base, merge_base.as_deref(), direct),
        to: target.clone(),
    };
    let files = runner.run(
        &changed_files_command(&trees, DiffOptions::default(), &[]),
        cwd,
        cancel,
    )?;
    Ok(Comparison {
        ahead_commits: repo.commits(&format!("{base}..{target}"))?,
        behind_commits: repo.commits(&format!("{target}..{base}"))?,
        files: parse_changed_files(&files.stdout)?,
        conflicts: repo.conflicts(&base, &target)?,
        base,
        target,
        merge_base,
        ahead,
        behind,
    })
}

/// The unified patch of one file of a comparison; `old_path` is where it was before a rename.
#[allow(clippy::too_many_arguments)]
pub fn file_patch(
    runner: &GitRunner,
    cwd: &Path,
    base: &str,
    target: &str,
    direct: bool,
    path: &GitPath,
    old_path: Option<&GitPath>,
    cancel: &CancelToken,
) -> Result<String, CompareError> {
    let repo = Repo {
        runner,
        cwd,
        cancel,
    };
    let base = repo.resolve(base)?;
    let target = repo.resolve(target)?;
    let merge_base = repo.merge_base(&base, &target)?;
    let trees = DiffTarget::Between {
        from: from(&base, merge_base.as_deref(), direct),
        to: target,
    };
    let mut paths = vec![path.clone()];
    paths.extend(old_path.cloned());
    let out = runner.run(
        &patch_command(&trees, DiffOptions::default(), &paths),
        cwd,
        cancel,
    )?;
    Ok(decode(&out.stdout).into_owned())
}
