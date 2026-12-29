// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Clone and new repository.
//!
//! * A clone takes `https`, `ssh`, `git`, `file`, an `scp`-like address or a local path. A transport helper
//!   (`ext::`, `fd::`, any `name::`) runs a program of the address's choosing, so it is refused, and so is
//!   anything git would read as an option.
//! * A clone only goes into a folder that does not exist or is empty. When it fails or is cancelled, what it
//!   made is removed: git cleans up after its own failures but not when it is killed.
//! * **New repository** works in a folder that already has files. It never overwrites one, and its first commit
//!   takes only the files it wrote itself.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::git::{CancelToken, GitCommand, GitError, GitRunner};
use crate::sync::{Progress, ProgressParser, SyncError};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CloneOptions {
    /// Only the newest `depth` commits.
    pub depth: Option<u32>,
    /// Only the default branch's history.
    pub single_branch: bool,
    /// Clone the submodules too.
    pub submodules: bool,
    /// Leave file contents on the server until they are needed (`--filter=blob:none`).
    pub blobless: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InitOptions {
    /// The first branch; git's `init.defaultBranch` when not set.
    pub branch: Option<String>,
    /// The name of a bundled `.gitignore` template.
    pub gitignore: Option<String>,
    pub readme: bool,
    pub first_commit: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum CloneError {
    #[error(transparent)]
    Git(GitError),
    /// The address is not one Graft clones from. The address is not repeated: it may hold a password.
    #[error("Graft clones from https, ssh, git and local addresses only")]
    Url,
    #[error("the folder must be a full path")]
    Relative,
    /// The folder has something in it, or is a file.
    #[error("{} is not an empty folder", .0.display())]
    NotEmpty(PathBuf),
    #[error("{} is already a repository", .0.display())]
    Repository(PathBuf),
    #[error("not a branch name: {0}")]
    Branch(String),
    #[error("no .gitignore template is called {0}")]
    Template(String),
    /// A credential, passphrase, host key or key was refused or could not be asked for.
    #[error("authentication failed")]
    Auth { stderr: String },
    #[error("could not write in the folder: {0}")]
    Io(#[from] io::Error),
}

impl From<GitError> for CloneError {
    fn from(error: GitError) -> Self {
        match SyncError::from_git(error) {
            SyncError::Auth { stderr } => CloneError::Auth { stderr },
            SyncError::Git(error) => CloneError::Git(error),
            other => CloneError::Git(GitError::Io(io::Error::other(other.to_string()))),
        }
    }
}

/// Whether Graft clones from `url`.
pub fn allowed_url(url: &str) -> bool {
    if url.is_empty() || url.starts_with('-') || url.chars().any(char::is_control) {
        return false;
    }
    if let Some((scheme, rest)) = url.split_once("://") {
        return !rest.is_empty() && matches!(scheme, "https" | "ssh" | "git" | "file");
    }
    // `name::address` asks git to run `git-remote-name`.
    let first = url.split(['/', '\\']).next().unwrap_or(url);
    if first.contains("::") {
        return false;
    }
    // `[user@]host:path`, or a path on this machine.
    first.contains(':') || Path::new(url).is_absolute()
}

/// What a clone is allowed to remove when it does not finish.
struct Claim {
    folder: PathBuf,
    /// The folders this clone made, deepest first; empty when `folder` was already there.
    made: Vec<PathBuf>,
}

impl Claim {
    fn new(folder: &Path) -> Result<Claim, CloneError> {
        if !folder.is_absolute() {
            return Err(CloneError::Relative);
        }
        let taken = || CloneError::NotEmpty(folder.to_path_buf());
        match fs::read_dir(folder) {
            Ok(mut entries) => {
                if entries.next().is_some() {
                    return Err(taken());
                }
                Ok(Claim {
                    folder: folder.to_path_buf(),
                    made: Vec::new(),
                })
            }
            Err(_) if folder.exists() => Err(taken()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let made: Vec<PathBuf> = folder
                    .ancestors()
                    .take_while(|p| !p.exists())
                    .map(Path::to_path_buf)
                    .collect();
                if let Some(parent) = folder.parent() {
                    fs::create_dir_all(parent)?;
                }
                // Making the folder itself is what claims it: a second clone of the same one fails here.
                fs::create_dir(folder)?;
                Ok(Claim {
                    folder: folder.to_path_buf(),
                    made,
                })
            }
            Err(e) => Err(e.into()),
        }
    }

    fn undo(&self) {
        // A killed process can hold a file open for a moment on Windows.
        for _ in 0..20 {
            if empty(&self.folder).is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        // Only empty folders go: something else may have been put beside the clone meanwhile.
        for folder in &self.made {
            if fs::remove_dir(folder).is_err() {
                break;
            }
        }
    }
}

/// Removes what is in `folder`. A link is removed, not followed.
fn empty(folder: &Path) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            fs::remove_dir_all(entry.path())?;
        } else {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// Clones `url` into `folder`, which does not exist or is empty.
pub fn clone(
    runner: &GitRunner,
    url: &str,
    folder: &Path,
    options: &CloneOptions,
    on_progress: Option<Arc<dyn Fn(Progress) + Send + Sync>>,
    cancel: &CancelToken,
) -> Result<(), CloneError> {
    if !allowed_url(url) {
        return Err(CloneError::Url);
    }
    let mut args: Vec<String> = ["-c", "protocol.ext.allow=never", "clone", "--progress"]
        .map(String::from)
        .into();
    if let Some(depth) = options.depth {
        args.push(format!("--depth={}", depth.max(1)));
        // `--depth` alone means one branch.
        args.push(if options.single_branch {
            "--single-branch".to_owned()
        } else {
            "--no-single-branch".to_owned()
        });
    } else if options.single_branch {
        args.push("--single-branch".to_owned());
    }
    if options.blobless {
        args.push("--filter=blob:none".to_owned());
    }
    if options.submodules {
        args.push("--recurse-submodules".to_owned());
    }
    args.extend(["--".to_owned(), url.to_owned(), ".".to_owned()]);

    let claim = Claim::new(folder)?;
    let command = GitCommand::write(&args);
    let result = match on_progress {
        Some(callback) => {
            let parser = Mutex::new(ProgressParser::default());
            runner.run_with_stderr(&command, folder, cancel, move |chunk| {
                let reports = parser.lock().unwrap().feed(chunk);
                for report in reports {
                    callback(report);
                }
            })
        }
        None => runner.run(&command, folder, cancel),
    };
    let result = result
        .map_err(CloneError::from)
        .and_then(|_| forget_secret(runner, url, folder, options.submodules, cancel));
    if result.is_err() {
        claim.undo();
    }
    result
}

/// `url` without a password, or without a token written as the user name; `None` when it holds neither.
pub fn without_secret(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let authority = &rest[..rest.find('/').unwrap_or(rest.len())];
    let (user, host) = authority.rsplit_once('@')?;
    let name = user.split(':').next().unwrap_or(user);
    let token = crate::oplog::redact(name) != name;
    if !token && !user.contains(':') {
        return None;
    }
    let kept = if token {
        String::new()
    } else {
        format!("{name}@")
    };
    Some(format!(
        "{scheme}://{kept}{host}{}",
        &rest[authority.len()..]
    ))
}

/// git writes the address into the repository's config as it was given. A password must not stay there
/// (ADR-7); git has already handed it to the credential helper.
fn forget_secret(
    runner: &GitRunner,
    url: &str,
    folder: &Path,
    submodules: bool,
    cancel: &CancelToken,
) -> Result<(), CloneError> {
    let Some(plain) = without_secret(url) else {
        return Ok(());
    };
    let set = GitCommand::write(["remote", "set-url", "origin", &plain]);
    runner.run(&set, folder, cancel)?;
    if submodules {
        // Relative submodule addresses were made from the one with the password.
        let sync = GitCommand::write(["submodule", "--quiet", "sync", "--recursive"]);
        runner.run(&sync, folder, cancel)?;
    }
    Ok(())
}

/// Makes a repository in `folder`, creating it when needed.
pub fn init(
    runner: &GitRunner,
    folder: &Path,
    options: &InitOptions,
    cancel: &CancelToken,
) -> Result<(), CloneError> {
    if !folder.is_absolute() {
        return Err(CloneError::Relative);
    }
    let ignore = options
        .gitignore
        .as_deref()
        .map(|name| {
            crate::ignore::template(name).ok_or_else(|| CloneError::Template(name.to_owned()))
        })
        .transpose()?;
    let existed = folder.exists();
    if existed && !folder.is_dir() {
        return Err(CloneError::NotEmpty(folder.to_path_buf()));
    }
    if folder.join(".git").exists() {
        return Err(CloneError::Repository(folder.to_path_buf()));
    }
    let mut args = vec!["init".to_owned(), "--quiet".to_owned()];
    if let Some(branch) = &options.branch {
        let here = folder.ancestors().find(|p| p.is_dir()).unwrap_or(folder);
        let check = GitCommand::read(["check-ref-format", "--branch", branch]);
        if branch.starts_with('-') || runner.run(&check, here, cancel).is_err() {
            return Err(CloneError::Branch(branch.clone()));
        }
        args.push(format!("--initial-branch={branch}"));
    }
    fs::create_dir_all(folder)?;
    let mut written: Vec<&str> = Vec::new();
    let made = (|| -> Result<(), CloneError> {
        runner.run(&GitCommand::write(&args), folder, cancel)?;
        let name = folder.file_name().map(|n| n.to_string_lossy().into_owned());
        let readme = options
            .readme
            .then(|| format!("# {}\n", name.as_deref().unwrap_or("Repository")));
        for (file, content) in [
            (".gitignore", ignore.map(str::to_owned)),
            ("README.md", readme),
        ] {
            let Some(content) = content else { continue };
            match fs::File::create_new(folder.join(file)) {
                Ok(mut out) => {
                    written.push(file);
                    io::Write::write_all(&mut out, content.as_bytes())?;
                }
                // The folder already has one: it stays as it is.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        if options.first_commit {
            if !written.is_empty() {
                // `--force`: a global ignore rule must not stop the two files Graft was asked to write.
                let mut add = vec!["add", "--force", "--"];
                add.extend(&written);
                runner.run(&GitCommand::write(add), folder, cancel)?;
            }
            let commit = ["commit", "--quiet", "--allow-empty", "-m", "Initial commit"];
            runner.run(&GitCommand::write(commit), folder, cancel)?;
        }
        Ok(())
    })();
    if made.is_err() {
        for file in written {
            let _ = fs::remove_file(folder.join(file));
        }
        let _ = fs::remove_dir_all(folder.join(".git"));
        if !existed {
            let _ = fs::remove_dir(folder);
        }
    }
    made
}

#[cfg(test)]
mod tests {
    use super::{allowed_url, without_secret};

    #[test]
    fn a_password_or_token_is_taken_out_of_an_address() {
        let plain = |url| without_secret(url);
        assert_eq!(
            plain("https://me:pw@host.invalid/a@b.git").as_deref(),
            Some("https://me@host.invalid/a@b.git")
        );
        let token = format!("https://ghp_{}@host.invalid/a", "x".repeat(30));
        assert_eq!(plain(&token).as_deref(), Some("https://host.invalid/a"));
        assert_eq!(plain("ssh://git@host.invalid/a"), None);
        assert_eq!(plain("git@host.invalid:a/b"), None);
    }

    #[test]
    fn only_plain_transports_are_cloned_from() {
        for url in [
            "https://example.invalid/a.git",
            "ssh://git@example.invalid/a",
            "git://example.invalid/a",
            "file:///tmp/a",
            "git@example.invalid:a/b.git",
        ] {
            assert!(allowed_url(url), "{url}");
        }
        for url in [
            "",
            "-oProxyCommand=x",
            "--upload-pack=x",
            "ext::sh -c x",
            "fd::17",
            "hg::https://example.invalid/a",
            "http://example.invalid/a",
            "ftp://example.invalid/a",
            "https://",
            "relative/folder",
            "https://example.invalid/a\nb",
        ] {
            assert!(!allowed_url(url), "{url:?}");
        }
    }
}
