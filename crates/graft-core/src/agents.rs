// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Agent worktrees (Agent Worktrees and Review): every linked working tree with what it has done against its
//! base branch, and the making of a new one. An agent started outside Graft shows up the same way.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::git::{CancelToken, GitCommand, GitRunner};
use crate::worktree::{plain, Checkout, Worktree, WorktreeError, Worktrees};

/// An untracked file bigger than this has no line count.
const COUNTED: u64 = 1024 * 1024;

/// One changed file of an agent's worktree against its base, committed or not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentFile {
    pub path: String,
    /// Lines added and removed; `None` for a binary file.
    pub additions: Option<u32>,
    pub deletions: Option<u32>,
    pub untracked: bool,
    /// Another agent's worktree changes this file too.
    pub overlaps: bool,
}

/// A linked working tree, as the Agents panel shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub path: String,
    /// `None` when detached.
    pub branch: Option<String>,
    /// The branch it is compared with.
    pub base: String,
    /// The commit both started from.
    pub merge_base: String,
    /// Commits since the base.
    pub commits: u32,
    pub files: Vec<AgentFile>,
    /// When a changed file was last written, in Unix seconds.
    pub changed_at: Option<u64>,
}

/// The agent actions, run from any working tree of the repository.
pub struct Agents<'a> {
    pub runner: &'a GitRunner,
    pub cwd: &'a Path,
    pub cancel: &'a CancelToken,
}

fn base_key(branch: &str) -> String {
    format!("branch.{branch}.graftBase")
}

impl Agents<'_> {
    fn worktrees(&self) -> Worktrees<'_> {
        Worktrees {
            runner: self.runner,
            cwd: self.cwd,
            cancel: self.cancel,
        }
    }

    fn bytes(&self, command: GitCommand, cwd: &Path) -> Result<Vec<u8>, WorktreeError> {
        Ok(self.runner.run(&command, cwd, self.cancel)?.stdout)
    }

    fn line(&self, command: GitCommand, cwd: &Path) -> Result<String, WorktreeError> {
        let out = self.bytes(command, cwd)?;
        Ok(String::from_utf8_lossy(&out).trim().to_owned())
    }

    /// The branch checked out here, or the commit when detached.
    fn here(&self) -> Result<String, WorktreeError> {
        let name = GitCommand::read(["rev-parse", "--abbrev-ref", "HEAD"]);
        let name = self.line(name, self.cwd)?;
        if name != "HEAD" {
            return Ok(name);
        }
        self.line(GitCommand::read(["rev-parse", "HEAD"]), self.cwd)
    }

    /// Makes a working tree on a new `branch` from `base` and remembers the base. A mutating call.
    pub fn create(&self, base: &str, branch: &str) -> Result<PathBuf, WorktreeError> {
        // `HEAD` in the new worktree is its own tip, so what it means here is what is remembered.
        let resolved = match plain(base)? {
            "HEAD" => self.here()?,
            other => other.to_owned(),
        };
        let base = plain(&resolved)?;
        let checkout = Checkout::NewBranch {
            name: branch.to_owned(),
            start: base.to_owned(),
        };
        let folder = self.worktrees().add(&checkout, None)?;
        let remember = GitCommand::write(["config", &base_key(branch), base]);
        self.bytes(remember, self.cwd)?;
        Ok(folder)
    }

    /// The recorded base of `tree`'s branch, else what the main working tree has checked out.
    fn base(&self, tree: &Worktree, main: &Worktree) -> Option<String> {
        let recorded = tree.branch.as_deref().and_then(|branch| {
            let get = GitCommand::read(["config", "--get", &base_key(branch)]);
            self.line(get, self.cwd).ok()
        });
        recorded
            .filter(|base| plain(base).is_ok())
            .or_else(|| main.branch.clone())
            .or_else(|| main.head.clone())
    }

    fn describe(&self, tree: &Worktree, base: String) -> Result<Agent, WorktreeError> {
        let folder = Path::new(&tree.path);
        let merge_base = GitCommand::read(["merge-base", &base, "HEAD", "--"]);
        // A base that is gone or unrelated leaves only what is not committed.
        let merge_base = self
            .line(merge_base, folder)
            .or_else(|_| self.line(GitCommand::read(["rev-parse", "HEAD"]), folder))?;
        let range = format!("{merge_base}..HEAD");
        let count = GitCommand::read(["rev-list", "--count", &range, "--"]);
        let commits = self.line(count, folder)?.parse().unwrap_or(0);

        let numstat = GitCommand::read([
            "diff",
            "--numstat",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            &merge_base,
            "--",
        ]);
        let mut files = parse_numstat(&self.bytes(numstat, folder)?);
        let others = GitCommand::read(["ls-files", "--others", "--exclude-standard", "-z"]);
        for path in self.bytes(others, folder)?.split(|b| *b == 0) {
            if path.is_empty() {
                continue;
            }
            let path = String::from_utf8_lossy(path).into_owned();
            let additions = count_lines(&folder.join(&path));
            files.push(AgentFile {
                additions,
                deletions: additions.map(|_| 0),
                untracked: true,
                overlaps: false,
                path,
            });
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        let changed_at = files
            .iter()
            .filter_map(|file| {
                let written = folder.join(&file.path).symlink_metadata().ok()?;
                let since = written.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
                Some(since.as_secs())
            })
            .max();
        Ok(Agent {
            path: tree.path.clone(),
            branch: tree.branch.clone(),
            base,
            merge_base,
            commits,
            files,
            changed_at,
        })
    }

    /// Every linked working tree that has a folder and a commit, the main one aside.
    pub fn list(&self) -> Result<Vec<Agent>, WorktreeError> {
        let trees = self.worktrees().list()?;
        let Some((main, linked)) = trees.split_first() else {
            return Ok(Vec::new());
        };
        let mut agents = Vec::new();
        for tree in linked {
            if tree.bare || tree.head.is_none() || !Path::new(&tree.path).is_dir() {
                continue;
            }
            if let Some(base) = self.base(tree, main) {
                agents.push(self.describe(tree, base)?);
            }
        }
        mark_overlaps(&mut agents);
        Ok(agents)
    }
}

/// `added TAB removed TAB path NUL`, with `-` for a binary file.
fn parse_numstat(bytes: &[u8]) -> Vec<AgentFile> {
    bytes
        .split(|b| *b == 0)
        .filter_map(|record| {
            let mut fields = record.splitn(3, |b| *b == b'\t');
            let additions = std::str::from_utf8(fields.next()?).ok()?.parse().ok();
            let deletions = std::str::from_utf8(fields.next()?).ok()?.parse().ok();
            let path = String::from_utf8_lossy(fields.next()?).into_owned();
            Some(AgentFile {
                path,
                additions,
                deletions,
                untracked: false,
                overlaps: false,
            })
        })
        .collect()
}

/// The lines of a small text file; a link is not followed.
fn count_lines(path: &Path) -> Option<u32> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > COUNTED {
        return None;
    }
    let content = std::fs::read(path).ok()?;
    if content.contains(&0) {
        return None;
    }
    let ends = content.iter().filter(|b| **b == b'\n').count();
    let unended = usize::from(content.last().is_some_and(|b| *b != b'\n'));
    u32::try_from(ends + unended).ok()
}

fn mark_overlaps(agents: &mut [Agent]) {
    let mut seen: HashMap<String, usize> = HashMap::new();
    for file in agents.iter().flat_map(|a| &a.files) {
        *seen.entry(file.path.clone()).or_default() += 1;
    }
    for file in agents.iter_mut().flat_map(|a| &mut a.files) {
        file.overlaps = seen.get(&file.path).is_some_and(|n| *n > 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_counts_and_binary_files() {
        let files = parse_numstat(b"3\t1\tsrc/a.rs\0-\t-\timg.png\0");
        assert_eq!(files.len(), 2);
        assert_eq!((files[0].additions, files[0].deletions), (Some(3), Some(1)));
        assert_eq!(files[0].path, "src/a.rs");
        assert_eq!(files[1].additions, None);
    }
}
