// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Test support: a [`Sandbox`] that keeps `git` away from the developer's own configuration,
//! and a [`Repo`] builder that makes the repository shapes the parsers and the graph need.
//!
//! Graft writes `~/.gitconfig`, `~/.ssh` and the keychain by design, so no test may run git
//! against the real ones (AGENTS.md section 4). Every test that runs git goes through a sandbox.
//!
//! Builder methods panic on failure: this is test code, and a failed setup step should stop the test
//! with git's own message.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use crate::git::{CancelToken, GitCommand, GitOutput, GitRunner};

/// Variables git reads that would point it at the developer's repositories or agents.
const REMOVED_ENV: &[&str] = &[
    "SSH_AUTH_SOCK",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_COMMON_DIR",
    "GIT_ASKPASS",
    "SSH_ASKPASS",
    "GIT_EDITOR",
];

/// Commit timestamps start here and advance one minute per commit, so ids are the same on every run.
const EPOCH: u64 = 1_700_000_000;

/// A throwaway `HOME` and global git config, and a [`GitRunner`] that uses them.
pub struct Sandbox {
    root: TempDir,
    home: PathBuf,
    xdg: PathBuf,
    config: PathBuf,
    runner: GitRunner,
}

impl Sandbox {
    pub fn new() -> Self {
        let root = tempfile::Builder::new()
            .prefix("graft-sandbox-")
            .tempdir()
            .expect("create sandbox directory");
        // Not canonicalized: on Windows that gives a `\\?\` path, an extended-length path that tools often mishandle as a working directory (not verified with git).
        let base = root.path().to_path_buf();
        let home = base.join("home");
        let xdg = base.join("xdg");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&xdg).unwrap();
        std::fs::create_dir_all(base.join("work")).unwrap();
        let config = base.join("gitconfig");
        std::fs::write(
            &config,
            "[user]\n\tname = Graft Test\n\temail = test@example.invalid\n\
             [init]\n\tdefaultBranch = main\n\
             [commit]\n\tgpgsign = false\n\
             [tag]\n\tgpgsign = false\n\
             [core]\n\tautocrlf = false\n",
        )
        .unwrap();

        let mut runner = GitRunner::default();
        for key in REMOVED_ENV {
            runner = runner.without_env(*key);
        }
        runner = runner
            .with_env("HOME", &home)
            .with_env("USERPROFILE", &home)
            .with_env("XDG_CONFIG_HOME", &xdg)
            .with_env("GIT_CONFIG_GLOBAL", &config)
            .with_env("GIT_CONFIG_NOSYSTEM", "1");
        Self {
            root,
            home,
            xdg,
            config,
            runner,
        }
    }

    /// The runner every sandboxed git call goes through.
    pub fn runner(&self) -> &GitRunner {
        &self.runner
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn xdg_config_home(&self) -> &Path {
        &self.xdg
    }

    /// The file `GIT_CONFIG_GLOBAL` points at.
    pub fn global_config(&self) -> &Path {
        &self.config
    }

    /// The directory that holds every repository the sandbox builds.
    pub fn work_dir(&self) -> PathBuf {
        self.root.path().join("work")
    }

    /// The variables the sandbox sets, for a test that shows them.
    pub fn env(&self) -> Vec<(&'static str, &OsStr)> {
        vec![
            ("HOME", self.home.as_os_str()),
            ("USERPROFILE", self.home.as_os_str()),
            ("XDG_CONFIG_HOME", self.xdg.as_os_str()),
            ("GIT_CONFIG_GLOBAL", self.config.as_os_str()),
            ("GIT_CONFIG_NOSYSTEM", OsStr::new("1")),
        ]
    }

    /// The variables the sandbox removes from the inherited environment.
    pub fn removed_env(&self) -> &'static [&'static str] {
        REMOVED_ENV
    }

    /// Runs `git args` in `cwd` as a mutating command and returns its stdout as text.
    pub fn git(&self, cwd: &Path, args: &[&str]) -> String {
        String::from_utf8_lossy(&self.git_output(cwd, args, &[]).stdout).into_owned()
    }

    fn git_output(&self, cwd: &Path, args: &[&str], env: &[(&str, String)]) -> GitOutput {
        let mut runner = self.runner.clone();
        for (key, value) in env {
            runner = runner.with_env(*key, value);
        }
        runner
            .run(&GitCommand::write(args), cwd, &CancelToken::new())
            .unwrap_or_else(|e| panic!("git {args:?} in {}: {e}", cwd.display()))
    }

    /// `git init` a new repository `name` under the sandbox's work directory, on branch `main`.
    pub fn repo(&self, name: &str) -> Repo<'_> {
        let path = self.work_dir().join(name);
        std::fs::create_dir_all(&path).unwrap();
        self.git(&path, &["init", "--quiet", "--initial-branch=main"]);
        Repo {
            sandbox: self,
            path,
            tick: std::cell::Cell::new(0),
        }
    }
}

impl Default for Sandbox {
    fn default() -> Self {
        Self::new()
    }
}

/// A repository made by the builder, in the style of the Testing Strategy's DSL:
/// `commit`, `branch`, `merge`, `tag`, renames and raw (non-UTF-8) paths.
pub struct Repo<'a> {
    sandbox: &'a Sandbox,
    path: PathBuf,
    tick: std::cell::Cell<u64>,
}

impl Repo<'_> {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Applies `changes` to the working tree and index, then commits. Empty commits are allowed.
    /// Only the paths `changes` touches are staged, so entries added with [`Tree::raw_file`] stay.
    pub fn commit(&self, message: &str, changes: impl FnOnce(&Tree<'_>)) -> &Self {
        changes(&Tree { repo: self });
        self.git_dated(&["commit", "--quiet", "--allow-empty", "-m", message]);
        self
    }

    /// Creates `name` at the current commit, runs `block` on it, then switches back.
    pub fn branch(&self, name: &str, block: impl FnOnce(&Self)) -> &Self {
        let previous = self.git(&["rev-parse", "--abbrev-ref", "HEAD"]);
        self.git(&["switch", "--quiet", "-c", name]);
        block(self);
        self.git(&["switch", "--quiet", previous.trim()]);
        self
    }

    /// A merge commit that is never a fast-forward.
    pub fn merge(&self, branch: &str) -> &Self {
        self.merge_all(&[branch], &format!("Merge {branch}"))
    }

    /// One merge commit with several parents (an octopus when `branches` has more than one).
    pub fn merge_all(&self, branches: &[&str], message: &str) -> &Self {
        let mut args = vec!["merge", "--quiet", "--no-ff", "-m", message];
        args.extend_from_slice(branches);
        self.git_dated(&args);
        self
    }

    /// A lightweight tag, or an annotated one when `message` is given.
    pub fn tag(&self, name: &str, message: Option<&str>) -> &Self {
        match message {
            None => self.git(&["tag", name]),
            Some(m) => self.git_dated(&["tag", "-a", "-m", m, name]),
        };
        self
    }

    /// Runs `git args` in the repository and returns its stdout as text.
    pub fn git(&self, args: &[&str]) -> String {
        self.sandbox.git(&self.path, args)
    }

    /// Runs `git args` and returns the raw stdout bytes (for `-z` output).
    pub fn git_bytes(&self, args: &[&str]) -> Vec<u8> {
        self.sandbox.git_output(&self.path, args, &[]).stdout
    }

    /// Runs a command that records an author or committer date, with the next fixed one.
    fn git_dated(&self, args: &[&str]) -> String {
        let tick = self.tick.get() + 1;
        self.tick.set(tick);
        let date = format!("{} +0000", EPOCH + tick * 60);
        let out = self.sandbox.git_output(
            &self.path,
            args,
            &[
                ("GIT_AUTHOR_DATE", date.clone()),
                ("GIT_COMMITTER_DATE", date),
            ],
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }
}

/// Working-tree changes inside [`Repo::commit`]. Each one is staged as it is made.
pub struct Tree<'a> {
    repo: &'a Repo<'a>,
}

impl Tree<'_> {
    /// Writes (or overwrites) a file and stages it. `relative` uses `/` on every platform.
    pub fn file(&self, relative: &str, content: impl AsRef<[u8]>) {
        let target = self.repo.path.join(relative);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&target, content).unwrap();
        self.repo.git(&["add", "--", relative]);
    }

    /// Deletes a file and stages the deletion.
    pub fn delete(&self, relative: &str) {
        self.repo.git(&["rm", "--quiet", "-f", "--", relative]);
    }

    /// Renames a file with `git mv`, so the commit records a rename that `-M` detects.
    pub fn rename(&self, from: &str, to: &str) {
        if let Some(parent) = self.repo.path.join(to).parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        self.repo.git(&["mv", "--", from, to]);
    }

    /// Adds a file whose path is raw bytes, not necessarily UTF-8, straight into the index.
    ///
    /// It never touches the working tree: macOS file systems refuse such names, and git itself
    /// stores them as plain bytes. A later `git status` therefore reports the file as deleted in
    /// the working tree, until the commit that holds it is checked out on a file system that allows it.
    #[cfg(unix)]
    pub fn raw_file(&self, path: &[u8], content: &[u8]) {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        let blob = self
            .repo
            .sandbox
            .runner
            .run(
                &GitCommand::write(["hash-object", "-w", "--stdin"]).with_input(content),
                &self.repo.path,
                &CancelToken::new(),
            )
            .expect("git hash-object");
        let id = String::from_utf8(blob.stdout).unwrap().trim().to_owned();
        // The path is the last part of `--cacheinfo <mode>,<sha1>,<path>`: build that argument as bytes.
        let mut cacheinfo = format!("100644,{id},").into_bytes();
        cacheinfo.extend_from_slice(path);
        let argv = [
            OsString::from("update-index"),
            OsString::from("--add"),
            OsString::from("--cacheinfo"),
            OsString::from_vec(cacheinfo),
        ];
        self.repo
            .sandbox
            .runner
            .run(
                &GitCommand::write(argv),
                &self.repo.path,
                &CancelToken::new(),
            )
            .expect("git update-index");
    }
}
