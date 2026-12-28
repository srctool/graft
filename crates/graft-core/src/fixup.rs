// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Fixup and absorb (Fixup and Absorb): staged changes go into an earlier commit of the branch, picked by hand
//! or found by blame. Nothing below the branch's base or past a merge commit is touched.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::git::{CancelToken, GitCommand, GitError, GitRunner};
use crate::integrate::{Integrate, IntegrateError, Outcome};

/// The most commits offered.
const LIMIT: usize = 100;

/// A commit of the branch that can be fixed up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub id: String,
    pub subject: String,
    /// On a remote already: rewriting it means a force push.
    pub pushed: bool,
    /// A `fixup!`, `squash!` or `amend!` commit waiting to be squashed.
    pub fixup: bool,
}

/// One staged change and the commit it belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub path: String,
    /// The first line in the file as `HEAD` has it; 0 for a whole file.
    pub line: u32,
    /// The changed lines, removed then added, for the preview.
    pub preview: String,
    /// `None` when no one commit of the branch last touched these lines.
    pub target: Option<String>,
}

/// What an absorb would do, and what the staged changes were when it was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub token: String,
    pub hunks: Vec<Hunk>,
    pub commits: Vec<Commit>,
}

#[derive(Debug, thiserror::Error)]
pub enum FixupError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Integrate(#[from] IntegrateError),
    #[error("stage the changes first")]
    NothingStaged,
    #[error("that commit is not one of this branch's commits")]
    NotOffered,
    #[error("there is no fixup to squash")]
    NothingToSquash,
    #[error("the staged changes or the branch changed since the preview: look again")]
    Moved,
    #[error("a new message can't be empty")]
    EmptyMessage,
}

/// One `@@` header: where the lines were in `HEAD` and where they are in the index, from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Range {
    old: u32,
    old_len: u32,
    new: u32,
    new_len: u32,
}

fn ranges(diff: &[u8]) -> Vec<Range> {
    let pair = |text: &str| -> Option<(u32, u32)> {
        let (start, len) = text.split_once(',').unwrap_or((text, "1"));
        Some((start.parse().ok()?, len.parse().ok()?))
    };
    diff.split(|b| *b == b'\n')
        .filter_map(|line| {
            let line = std::str::from_utf8(line.get(..line.len().min(80))?).ok();
            let mut words = line?.strip_prefix("@@ -")?.split(' ');
            let (old, old_len) = pair(words.next()?)?;
            let (new, new_len) = pair(words.next()?.strip_prefix('+')?)?;
            Some(Range {
                old,
                old_len,
                new,
                new_len,
            })
        })
        .collect()
}

fn lines(content: &[u8]) -> Vec<&[u8]> {
    content.split_inclusive(|b| *b == b'\n').collect()
}

/// `old` with the chosen hunks of the change to `new` made.
fn applied(old: &[u8], new: &[u8], chosen: &[Range]) -> Vec<u8> {
    let (old, new) = (lines(old), lines(new));
    let mut out = Vec::new();
    let mut at = 0;
    for r in chosen {
        // With no lines of its own, a hunk sits after the line its header names.
        let from = r.old as usize - usize::from(r.old_len > 0);
        out.extend(old[at..from].concat());
        let added = r.new as usize - usize::from(r.new_len > 0);
        out.extend(new[added..added + r.new_len as usize].concat());
        at = from + r.old_len as usize;
    }
    out.extend(old[at..].concat());
    out
}

/// A staged path: its change, and its entry in the index (`None` when deleted).
struct Staged {
    path: String,
    /// `M` is the only kind that is split into hunks.
    status: char,
    entry: Option<(String, String)>,
}

pub struct Fixups<'a> {
    pub runner: &'a GitRunner,
    pub cwd: &'a Path,
    pub git_dir: &'a Path,
    pub cancel: &'a CancelToken,
}

impl Fixups<'_> {
    fn bytes(&self, command: GitCommand) -> Result<Vec<u8>, GitError> {
        Ok(self.runner.run(&command, self.cwd, self.cancel)?.stdout)
    }

    fn line(&self, command: GitCommand) -> Result<String, GitError> {
        Ok(String::from_utf8_lossy(&self.bytes(command)?)
            .trim_end()
            .to_owned())
    }

    fn resolve(&self, name: &str) -> Option<String> {
        let spec = format!("{name}^{{commit}}");
        self.line(GitCommand::read(["rev-parse", "--verify", "-q", &spec]))
            .ok()
    }

    /// Where the branch starts: its stack parent or recorded base, else the main branch, else its upstream.
    fn base(&self) -> Option<String> {
        let get = |args: &[&str]| self.line(GitCommand::read(args.iter().copied())).ok();
        let branch = get(&["symbolic-ref", "--quiet", "--short", "HEAD"])?;
        let mut names: Vec<String> = ["graftParent", "graftBase"]
            .iter()
            .filter_map(|key| get(&["config", "--get", &format!("branch.{branch}.{key}")]))
            .collect();
        names.extend(get(&[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ]));
        names.extend(["main", "master"].map(String::from));
        names.retain(|n| *n != branch && !n.starts_with('-'));
        names.push(format!("{branch}@{{upstream}}"));
        names.iter().find_map(|n| self.resolve(n))
    }

    /// The branch's commits, newest first, down to its base or the first merge.
    pub fn commits(&self) -> Result<Vec<Commit>, FixupError> {
        if self.resolve("HEAD").is_none() {
            return Ok(Vec::new());
        }
        let range = self
            .base()
            .map_or_else(|| "HEAD".to_owned(), |base| format!("{base}..HEAD"));
        let limit = LIMIT.to_string();
        let log = GitCommand::read([
            "log",
            "--first-parent",
            "-z",
            "--format=%H%x00%P%x00%s",
            "-n",
            &limit,
            &range,
            "--",
        ]);
        let text = String::from_utf8_lossy(&self.bytes(log)?).into_owned();
        let unpushed = GitCommand::read(["rev-list", &range, "--not", "--remotes", "--"]);
        let unpushed = self.line(unpushed)?;
        let unpushed: BTreeSet<&str> = unpushed.lines().collect();
        let fields: Vec<&str> = text.split('\0').collect();
        let mut commits = Vec::new();
        for c in fields.chunks_exact(3) {
            if c[1].split_whitespace().count() > 1 {
                break;
            }
            let fixup = ["fixup! ", "squash! ", "amend! "]
                .iter()
                .any(|p| c[2].starts_with(p));
            commits.push(Commit {
                id: c[0].to_owned(),
                subject: c[2].to_owned(),
                pushed: !unpushed.contains(c[0]),
                fixup,
            });
        }
        Ok(commits)
    }

    fn offered(&self, target: &str) -> Result<Commit, FixupError> {
        self.commits()?
            .into_iter()
            .find(|c| c.id == target)
            .ok_or(FixupError::NotOffered)
    }

    fn staged(&self) -> Result<Vec<Staged>, FixupError> {
        let names = GitCommand::read(["diff", "--cached", "--name-status", "--no-renames", "-z"]);
        let out = self.bytes(names)?;
        let mut fields = out.split(|b| *b == 0);
        let mut staged = Vec::new();
        while let (Some(status), Some(path)) = (fields.next(), fields.next()) {
            // A path that isn't UTF-8 stays staged, out of the absorb.
            let Ok(path) = std::str::from_utf8(path) else {
                continue;
            };
            let status = status.first().map_or('M', |b| char::from(*b));
            let entry = GitCommand::read(["ls-files", "-s", "-z", "--", path]);
            let entry = self.line(entry)?;
            let mut words = entry.split_whitespace();
            let entry = words
                .next()
                .zip(words.next())
                .map(|(mode, id)| (mode.to_owned(), id.to_owned()));
            staged.push(Staged {
                path: path.to_owned(),
                status,
                entry,
            });
        }
        Ok(staged)
    }

    fn diff(&self, path: &str) -> Result<Vec<Range>, GitError> {
        let diff = GitCommand::read([
            "diff",
            "--cached",
            "-U0",
            "--no-renames",
            "--no-ext-diff",
            "--no-textconv",
            "--",
            path,
        ]);
        Ok(ranges(&self.bytes(diff)?))
    }

    fn blob(&self, spec: &str) -> Result<Vec<u8>, GitError> {
        self.bytes(GitCommand::read(["cat-file", "blob", spec]))
    }

    /// The one offered commit that last touched the hunk's lines (for added lines, the lines around them).
    fn owner(
        &self,
        path: &str,
        range: Range,
        total: u32,
        offered: &[Commit],
    ) -> Result<Option<String>, GitError> {
        let (from, to) = if range.old_len > 0 {
            (range.old, range.old + range.old_len - 1)
        } else {
            (range.old.max(1), (range.old + 1).min(total))
        };
        if total == 0 || from > to {
            return Ok(None);
        }
        let span = format!("{from},{to}");
        let blame = GitCommand::read(["blame", "--porcelain", "-L", &span, "HEAD", "--", path]);
        let out = self.line(blame)?;
        let mut owners = BTreeSet::new();
        let mut outside = false;
        for line in out.lines() {
            let Some(id) = line.split(' ').next() else {
                continue;
            };
            if id.len() < 40 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
                continue;
            }
            match offered.iter().find(|c| c.id == id && !c.fixup) {
                Some(c) => {
                    owners.insert(c.id.clone());
                }
                None => outside = true,
            }
        }
        // Lines added next to older code still belong to the one branch commit beside them.
        let alone = !outside || range.old_len == 0;
        Ok(if owners.len() == 1 && alone {
            owners.pop_first()
        } else {
            None
        })
    }

    fn token(&self) -> Result<String, GitError> {
        let head = self.line(GitCommand::read(["rev-parse", "HEAD"]))?;
        // `write-tree` writes objects, not refs or the index.
        let tree = self.line(GitCommand::write(["write-tree"]))?;
        Ok(format!("{head}:{tree}"))
    }

    /// Each staged hunk with the commit it would go into.
    pub fn plan(&self) -> Result<Plan, FixupError> {
        let commits = self.commits()?;
        let mut hunks = Vec::new();
        for file in self.staged()? {
            let ranges = if file.status == 'M' {
                self.diff(&file.path)?
            } else {
                Vec::new()
            };
            if ranges.is_empty() {
                hunks.push(Hunk {
                    path: file.path,
                    line: 0,
                    preview: match file.status {
                        'A' => "new file",
                        'D' => "file deleted",
                        _ => "binary or mode change",
                    }
                    .to_owned(),
                    target: None,
                });
                continue;
            }
            let old = self.blob(&format!("HEAD:{}", file.path))?;
            let new = self.blob(&format!(":{}", file.path))?;
            let (old, new) = (lines(&old), lines(&new));
            let total = u32::try_from(old.len()).unwrap_or(u32::MAX);
            for range in ranges {
                let part = |all: &[&[u8]], start: u32, len: u32, sign: char| -> String {
                    let from = (start as usize).saturating_sub(1);
                    all.iter()
                        .skip(from)
                        .take(len.min(6) as usize)
                        .map(|l| format!("{sign}{}\n", String::from_utf8_lossy(l).trim_end()))
                        .collect()
                };
                let preview = part(&old, range.old, range.old_len, '-')
                    + &part(&new, range.new, range.new_len, '+');
                hunks.push(Hunk {
                    target: self.owner(&file.path, range, total, &commits)?,
                    path: file.path.clone(),
                    line: range.old.max(1),
                    preview,
                });
            }
        }
        if hunks.is_empty() {
            return Err(FixupError::NothingStaged);
        }
        Ok(Plan {
            token: self.token()?,
            hunks,
            commits,
        })
    }

    fn index(&self, path: &str, entry: Option<&(String, String)>) -> Result<(), GitError> {
        let command = match entry {
            Some((mode, id)) => GitCommand::write([
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("{mode},{id},{path}"),
            ]),
            None => GitCommand::write(["update-index", "--force-remove", "--", path]),
        };
        self.bytes(command)?;
        Ok(())
    }

    fn restore(&self, staged: &[Staged]) -> Result<(), GitError> {
        for file in staged {
            self.index(&file.path, file.entry.as_ref())?;
        }
        // An entry written by id has no file times: without this, git takes the file for changed and an undo
        // (`reset --keep`) refuses. It exits 1 when some file really differs.
        let refresh = GitCommand::write(["update-index", "-q", "--refresh"]).allowing_exit(1);
        self.bytes(refresh)?;
        Ok(())
    }

    /// Makes one fixup commit per target from the hunks chosen for it, then squashes them. `targets[i]` is for
    /// hunk `i` of the plan; a `None` hunk stays staged.
    pub fn absorb(&self, token: &str, targets: &[Option<String>]) -> Result<Outcome, FixupError> {
        let plan = self.plan()?;
        if plan.token != token || targets.len() != plan.hunks.len() {
            return Err(FixupError::Moved);
        }
        for target in targets.iter().flatten() {
            if !plan.commits.iter().any(|c| c.id == *target && !c.fixup) {
                return Err(FixupError::NotOffered);
            }
        }
        let staged = self.staged()?;
        // Oldest target first, so each fixup sits on what the ones before it added.
        let order: Vec<&str> = plan
            .commits
            .iter()
            .rev()
            .map(|c| c.id.as_str())
            .filter(|id| targets.iter().any(|t| t.as_deref() == Some(*id)))
            .collect();
        if order.is_empty() {
            return Err(FixupError::NotOffered);
        }

        // Hunk `i` is the n-th of its file, in the order git listed them.
        let mut files: BTreeMap<&str, Vec<(usize, Range)>> = BTreeMap::new();
        for file in &staged {
            let first = plan.hunks.iter().position(|h| h.path == file.path);
            let (Some(first), 'M') = (first, file.status) else {
                continue;
            };
            let ranges = self.diff(&file.path)?;
            let chosen = ranges.into_iter().enumerate();
            files.insert(&file.path, chosen.map(|(n, r)| (first + n, r)).collect());
        }
        let mut contents = BTreeMap::new();
        for path in files.keys() {
            let old = self.blob(&format!("HEAD:{path}"))?;
            let new = self.blob(&format!(":{path}"))?;
            contents.insert(*path, (old, new));
        }

        let commit = |done: usize| -> Result<(), GitError> {
            let ids = &order[..=done];
            self.bytes(GitCommand::write(["read-tree", "HEAD"]))?;
            for (path, hunks) in &files {
                let chosen: Vec<Range> = hunks
                    .iter()
                    .filter(|(i, _)| targets[*i].as_deref().is_some_and(|t| ids.contains(&t)))
                    .map(|(_, r)| *r)
                    .collect();
                if chosen.is_empty() {
                    continue;
                }
                let (old, new) = &contents[path];
                let blob = GitCommand::write(["hash-object", "-w", "--stdin"])
                    .with_input(applied(old, new, &chosen));
                let id = self.line(blob)?;
                let mode = staged
                    .iter()
                    .find(|s| s.path == *path)
                    .and_then(|s| s.entry.as_ref())
                    .map_or("100644", |(mode, _)| mode.as_str());
                self.index(path, Some(&(mode.to_owned(), id)))?;
            }
            let fixup = format!("--fixup={}", order[done]);
            self.bytes(GitCommand::write(["commit", "--quiet", &fixup]))?;
            Ok(())
        };
        for done in 0..order.len() {
            if let Err(error) = commit(done) {
                self.restore(&staged)?;
                return Err(error.into());
            }
        }
        self.restore(&staged)?;
        let outcome = self.squash()?;
        // The autostash brings the files back unstaged; what was left out goes back into the index.
        if outcome == Outcome::Done {
            self.restore(&staged)?;
        }
        Ok(outcome)
    }

    fn commit_staged(&self) -> Result<(), FixupError> {
        if self.staged()?.is_empty() {
            return Err(FixupError::NothingStaged);
        }
        Ok(())
    }

    /// The staged changes as a `fixup!` commit for `target`.
    pub fn fixup(&self, target: &str) -> Result<(), FixupError> {
        self.offered(target)?;
        self.commit_staged()?;
        let fixup = format!("--fixup={target}");
        self.bytes(GitCommand::write(["commit", "--quiet", &fixup]))?;
        Ok(())
    }

    /// A commit that only gives `target` a new message when squashed.
    pub fn reword(&self, target: &str, message: &str) -> Result<(), FixupError> {
        let commit = self.offered(target)?;
        if message.trim().is_empty() {
            return Err(FixupError::EmptyMessage);
        }
        let subject = format!("amend! {}", commit.subject);
        self.bytes(GitCommand::write([
            "commit",
            "--quiet",
            "--allow-empty",
            "--only",
            "-m",
            &subject,
            "-m",
            message,
        ]))?;
        Ok(())
    }

    /// Melts every waiting fixup into its commit (`rebase --autosquash`, with no editor).
    pub fn squash(&self) -> Result<Outcome, FixupError> {
        let commits = self.commits()?;
        if !commits.iter().any(|c| c.fixup) {
            return Err(FixupError::NothingToSquash);
        }
        let Some(oldest) = commits.last() else {
            return Err(FixupError::NothingToSquash);
        };
        let parent = self.resolve(&format!("{}^", oldest.id));
        let runner = self.runner.clone().with_env("GIT_SEQUENCE_EDITOR", "true");
        let integrate = Integrate {
            runner: &runner,
            cwd: self.cwd,
            git_dir: self.git_dir,
            cancel: self.cancel,
        };
        Ok(integrate.autosquash(parent.as_deref())?)
    }
}
