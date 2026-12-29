// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The one way Graft runs `git` (ADR-2, Git Engine note).
//!
//! * argv only: the `git` executable is spawned directly, never through a shell;
//! * every process gets `LC_ALL=C`, `GIT_TERMINAL_PROMPT=0`, `-c core.quotepath=false`
//!   and `-c color.ui=never`, so output is stable and never waits on a terminal;
//! * stdout and stderr are drained on their own threads, so a chatty process can't
//!   deadlock on a full pipe;
//! * cancelling kills the whole process tree (hooks, `ssh`, credential helpers).
//!
//! Callers ask for machine-readable output themselves (`-z`, `--porcelain=v2`,
//! `--format` with `%x00`); the runner returns the raw bytes and never decodes them,
//! because paths and messages need not be UTF-8.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

/// How often a running process is checked for exit and for cancellation.
const POLL: Duration = Duration::from_millis(10);

/// A shareable flag that stops a running git process when set.
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    /// Asks every run holding this token to stop and kill its process tree.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Whether a command only reads the repository or changes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Gets `GIT_OPTIONAL_LOCKS=0`, so a background `status` doesn't fight the
    /// user's terminal for `index.lock`.
    Read,
    /// Must go through the repository's write queue (ADR-3), which the caller owns.
    Write,
}

/// One git invocation: its arguments (without the leading `git`), its access and optional stdin.
#[derive(Clone, Debug)]
pub struct GitCommand {
    args: Vec<OsString>,
    access: Access,
    input: Option<Vec<u8>>,
    /// An exit code besides 0 that is an answer, not a failure.
    answer_code: Option<i32>,
}

impl GitCommand {
    /// A command that reads the repository.
    pub fn read<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        Self::new(Access::Read, args)
    }

    /// A command that changes the repository.
    pub fn write<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        Self::new(Access::Write, args)
    }

    fn new<I, S>(access: Access, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        Self {
            args: args.into_iter().map(|a| a.as_ref().to_owned()).collect(),
            access,
            input: None,
            answer_code: None,
        }
    }

    /// Takes `code` as success too: `merge-tree` exits 1 to say there are conflicts, and lists them on stdout.
    pub fn allowing_exit(mut self, code: i32) -> Self {
        self.answer_code = Some(code);
        self
    }

    /// Bytes written to the process's stdin, which is then closed.
    pub fn with_input(mut self, input: impl Into<Vec<u8>>) -> Self {
        self.input = Some(input.into());
        self
    }

    pub fn args(&self) -> &[OsString] {
        &self.args
    }

    pub fn access(&self) -> Access {
        self.access
    }
}

/// What a finished git process produced. The bytes are raw: git paths and messages need not be UTF-8.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    /// `git` could not be started (missing, not executable, bad working directory).
    #[error("could not start git: {0}")]
    Spawn(#[source] io::Error),
    /// git ran and exited non-zero. Keeps the argv, the exit code and stderr (no
    /// environment, so no secrets).
    #[error("git {} exited with {}: {}", display_args(.args), display_code(*.code), String::from_utf8_lossy(.stderr).trim())]
    Failed {
        args: Vec<OsString>,
        /// `None` when a signal ended the process.
        code: Option<i32>,
        stderr: Vec<u8>,
    },
    /// The [`CancelToken`] was set; the process tree was killed.
    #[error("git was cancelled")]
    Cancelled,
    /// Reading its output or writing its input failed.
    #[error("i/o error while talking to git: {0}")]
    Io(#[source] io::Error),
}

impl GitError {
    /// git's refusal to read a folder another user owns: `Some`, with the command git printed to allow it when
    /// that command is safe to paste into a shell. git runs with `LC_ALL=C`, so the wording is English.
    #[must_use]
    pub fn untrusted(&self) -> Option<Untrusted> {
        let Self::Failed { stderr, .. } = self else {
            return None;
        };
        let text = String::from_utf8_lossy(stderr);
        // "unsafe repository" is how git said it before 2.36.
        if !text.contains("detected dubious ownership") && !text.contains("unsafe repository (") {
            return None;
        }
        const COMMAND: &str = "git config --global --add safe.directory ";
        let command = text
            .lines()
            .map(str::trim)
            .find(|line| line.strip_prefix(COMMAND).is_some_and(one_word))
            .map(str::to_owned);
        Some(Untrusted { command })
    }
}

/// See [`GitError::untrusted`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Untrusted {
    pub command: Option<String>,
}

/// Whether a shell reads `text` as one plain argument. A folder's name is someone else's text, and the user is
/// about to paste it.
fn one_word(text: &str) -> bool {
    if text.is_empty() || text.chars().any(char::is_control) {
        return false;
    }
    match text.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')) {
        // git writes a quote inside quotes as '\''  and a bang as '\!'
        Some(inside) => !inside
            .replace("'\\''", "")
            .replace("'\\!'", "")
            .contains('\''),
        None => text
            .chars()
            .all(|c| c.is_alphanumeric() || "/._-+=:,@%~".contains(c)),
    }
}

/// git's output did not have the shape a parser expects. Carries what was wrong, not the output (it may hold
/// file names and messages).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("could not read git output: {0}")]
pub struct ParseError(pub String);

fn display_args(args: &[OsString]) -> String {
    args.iter()
        .map(|a| a.to_string_lossy())
        .collect::<Vec<_>>()
        .join(" ")
}

fn display_code(code: Option<i32>) -> String {
    code.map_or_else(|| "a signal".to_owned(), |c| format!("code {c}"))
}

/// Runs `git`. Cheap to clone; holds no process state.
#[derive(Clone, Debug)]
pub struct GitRunner {
    program: PathBuf,
    env: BTreeMap<OsString, OsString>,
    env_remove: Vec<OsString>,
    /// Told every mutating command that ran, for the operation log.
    record: Option<crate::oplog::Recorder>,
}

impl Default for GitRunner {
    fn default() -> Self {
        Self::new("git")
    }
}

impl GitRunner {
    /// `program` is the `git` executable: a bare name is looked up on `PATH`.
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            env: BTreeMap::new(),
            env_remove: Vec::new(),
            record: None,
        }
    }

    /// A runner that also notes each mutating command in `record`.
    pub fn recording(&self, record: crate::oplog::Recorder) -> Self {
        let mut runner = self.clone();
        runner.record = Some(record);
        runner
    }

    /// Adds an environment variable for every process (helpers, test sandboxes).
    /// The runner's own settings (`LC_ALL`, `GIT_TERMINAL_PROMPT`) can't be overridden.
    pub fn with_env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.insert(key.into(), value.into());
        self
    }

    /// Removes a variable inherited from Graft's own environment.
    pub fn without_env(mut self, key: impl Into<OsString>) -> Self {
        self.env_remove.push(key.into());
        self
    }

    /// The value git sees for `key`: the runner's own, else the one inherited from Graft's environment.
    pub fn variable(&self, key: &str) -> Option<OsString> {
        if let Some(value) = self.env.get(OsStr::new(key)) {
            return Some(value.clone());
        }
        if self.env_remove.iter().any(|removed| removed == key) {
            return None;
        }
        std::env::var_os(key)
    }

    /// Runs `cmd` in `cwd` and waits for it. A non-zero exit is [`GitError::Failed`].
    pub fn run(
        &self,
        cmd: &GitCommand,
        cwd: &Path,
        cancel: &CancelToken,
    ) -> Result<GitOutput, GitError> {
        self.run_inner(cmd, cwd, cancel, None)
    }

    /// Like [`run`](Self::run), and hands `on_stderr` each chunk of stderr as it arrives, from the reader
    /// thread, for progress output (`fetch --progress`). The full stderr is still returned at the end. A chunk
    /// may end in the middle of a line.
    pub fn run_with_stderr(
        &self,
        cmd: &GitCommand,
        cwd: &Path,
        cancel: &CancelToken,
        on_stderr: impl Fn(&[u8]) + Send + Sync + 'static,
    ) -> Result<GitOutput, GitError> {
        self.run_inner(cmd, cwd, cancel, Some(Arc::new(on_stderr)))
    }

    fn run_inner(
        &self,
        cmd: &GitCommand,
        cwd: &Path,
        cancel: &CancelToken,
        on_stderr: Option<StderrSink>,
    ) -> Result<GitOutput, GitError> {
        let mut command = Command::new(&self.program);
        command
            .args(["-c", "core.quotepath=false", "-c", "color.ui=never"])
            .args(&cmd.args)
            .current_dir(cwd)
            .stdin(if cmd.input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for key in &self.env_remove {
            command.env_remove(key);
        }
        command.envs(&self.env);
        command.env("LC_ALL", "C").env("GIT_TERMINAL_PROMPT", "0");
        if cmd.access == Access::Read {
            command.env("GIT_OPTIONAL_LOCKS", "0");
        }
        isolate_process_tree(&mut command);

        if cancel.is_cancelled() {
            return Err(GitError::Cancelled);
        }
        let mut child = command.spawn().map_err(GitError::Spawn)?;

        let stdout = drain(child.stdout.take(), None);
        let stderr = drain(child.stderr.take(), on_stderr);
        let writer = cmd
            .input
            .clone()
            .zip(child.stdin.take())
            .map(|(data, mut stdin)| {
                // A process that exits without reading its input closes the pipe: that
                // isn't an error here, its exit status says what happened.
                thread::spawn(move || match stdin.write_all(&data) {
                    Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(e),
                    _ => Ok(()),
                })
            });

        let status = loop {
            if cancel.is_cancelled() {
                kill_tree(&mut child);
                let _ = child.wait();
                // The pipes close once the whole tree is dead.
                let _ = join_read(stdout);
                let _ = join_read(stderr);
                return Err(GitError::Cancelled);
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => thread::sleep(POLL),
                Err(e) => {
                    kill_tree(&mut child);
                    let _ = child.wait();
                    return Err(GitError::Io(e));
                }
            }
        };

        let stdout = join_read(stdout).map_err(GitError::Io)?;
        let stderr = join_read(stderr).map_err(GitError::Io)?;
        if let Some(writer) = writer {
            writer
                .join()
                .expect("stdin writer thread panicked")
                .map_err(GitError::Io)?;
        }
        if let (Access::Write, Some(record)) = (cmd.access, &self.record) {
            record
                .lock()
                .unwrap()
                .push(crate::oplog::command(&cmd.args, status.code(), &stderr));
        }
        if status.success() || (cmd.answer_code.is_some() && status.code() == cmd.answer_code) {
            Ok(GitOutput { stdout, stderr })
        } else {
            Err(GitError::Failed {
                args: cmd.args.clone(),
                code: status.code(),
                stderr,
            })
        }
    }
}

type Reader = Option<thread::JoinHandle<io::Result<Vec<u8>>>>;
type StderrSink = Arc<dyn Fn(&[u8]) + Send + Sync>;

/// Reads a pipe to the end on its own thread, so stdout and stderr never block each other. A `sink` sees
/// every chunk as it is read.
fn drain<R: Read + Send + 'static>(pipe: Option<R>, sink: Option<StderrSink>) -> Reader {
    pipe.map(|mut pipe| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 8192];
            loop {
                let n = match pipe.read(&mut chunk) {
                    Ok(0) => return Ok(buf),
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                };
                buf.extend_from_slice(&chunk[..n]);
                if let Some(sink) = &sink {
                    sink(&chunk[..n]);
                }
            }
        })
    })
}

fn join_read(reader: Reader) -> io::Result<Vec<u8>> {
    match reader {
        Some(handle) => handle.join().expect("pipe reader thread panicked"),
        None => Ok(Vec::new()),
    }
}

/// Puts the child in its own process group, so one signal reaches everything it started.
#[cfg(unix)]
fn isolate_process_tree(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
}

/// On Windows the tree is reached by pid with `taskkill /T`, so no setup is needed.
#[cfg(not(unix))]
fn isolate_process_tree(_command: &mut Command) {}

#[cfg(unix)]
fn kill_tree(child: &mut Child) {
    // The group id equals the child's pid, because of `process_group(0)`.
    let pgid = child.id() as libc::pid_t;
    // SAFETY: plain syscall with an integer argument; a negative pid signals the group.
    unsafe {
        libc::kill(-pgid, libc::SIGKILL);
    }
}

#[cfg(not(unix))]
fn kill_tree(child: &mut Child) {
    // `/T` ends the tree, `/F` forces it. Falls back to killing just the child.
    let killed = Command::new("taskkill")
        .args(["/PID", &child.id().to_string(), "/T", "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !killed {
        let _ = child.kill();
    }
}

#[cfg(test)]
mod untrusted_tests {
    use super::*;

    fn refusal(stderr: &str) -> Option<Untrusted> {
        GitError::Failed {
            args: Vec::new(),
            code: Some(128),
            stderr: stderr.as_bytes().to_vec(),
        }
        .untrusted()
    }

    fn command(path: &str) -> String {
        format!("git config --global --add safe.directory {path}")
    }

    #[test]
    fn the_refusal_is_read_on_each_system() {
        for (before, path) in [
            ("fatal: detected dubious ownership in repository at '/home/a/r'\nTo add an exception for this directory, call:\n\n\t", "/home/a/r"),
            ("fatal: detected dubious ownership in repository at '/Volumes/My Disk/r'\nTo add an exception for this directory, call:\n\n\t", "'/Volumes/My Disk/r'"),
            ("fatal: detected dubious ownership in repository at 'C:/work/r'\n'C:/work/r' is owned by:\n\t'S-1-5-32-544'\nbut the current user is:\n\t'S-1-5-21-1'\nTo add an exception for this directory, call:\n\n\t", "C:/work/r"),
            ("fatal: detected dubious ownership in repository at '//server/share/r'\nTo add an exception for this directory, call:\n\n\t", "'%(prefix)///server/share/r'"),
            ("fatal: unsafe repository ('/srv/r' is owned by someone else)\nTo add an exception for this directory, call:\n\n\t", "/srv/r"),
        ] {
            let found = refusal(&format!("{before}{}\n", command(path))).unwrap();
            assert_eq!(found.command, Some(command(path)));
        }
    }

    #[test]
    fn a_name_that_a_shell_would_run_is_not_offered() {
        for path in ["/tmp/x;rm", "/tmp/$(id)", "'/tmp/a' ; id ; 'b'", "/tmp/a b"] {
            let found = refusal(&format!(
                "fatal: detected dubious ownership in repository at 'x'\n\t{}\n",
                command(path)
            ))
            .unwrap();
            assert_eq!(found.command, None, "{path}");
        }
        assert_eq!(refusal("fatal: not a git repository"), None);
    }
}
