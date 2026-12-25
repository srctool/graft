// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The commit log for the graph and the commit details panel (Commit Graph, Git Engine).
//!
//! **Log:** `git log --topo-order -z --format=…` with every field NUL-terminated, read by field count (a
//! root commit has no parents and a subject may be empty, so empty fields are never skipped). Names and
//! emails go into [`People`], interned. Rows keep only the id, parents, author index, times and subject; the
//! whole message is read on demand ([`read_details`]). [`lay_out`] feeds the rows to the lane layout.
//!
//! **Details:** `git log -1 --date=raw` with NUL-separated fields, the trailers, `%G?` and the whole message,
//! then the changed files against the first parent.
//!
//! Text is UTF-8, or Windows-1252 when it is not (the Kotlin app's rule, [`crate::text`]).

use std::collections::HashMap;
use std::path::Path;

use crate::diff::{
    changed_files_command, parse_changed_files, ChangedFile, DiffOptions, DiffTarget,
};
use crate::git::{CancelToken, GitCommand, GitError, GitRunner, ParseError};
use crate::graph::LaneLayout;
use crate::text::decode;

// ---------------------------------------------------------------- people

/// A name and email as git printed them. A committer has no email in the log format.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Person {
    pub name: String,
    pub email: String,
}

/// People seen so far, each stored once; rows hold an index. Fills up while rows are parsed.
#[derive(Clone, Debug, Default)]
pub struct People {
    list: Vec<Person>,
    index: HashMap<Person, u32>,
}

impl People {
    pub fn intern(&mut self, person: Person) -> u32 {
        if let Some(i) = self.index.get(&person) {
            return *i;
        }
        let i = u32::try_from(self.list.len()).expect("fewer than 4 billion people");
        self.list.push(person.clone());
        self.index.insert(person, i);
        i
    }

    pub fn get(&self, index: u32) -> &Person {
        &self.list[index as usize]
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

/// Who wrote a commit, for the author-type filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthorType {
    Person,
    /// An AI assistant is the author or a `Co-authored-by` trailer names one.
    AiAssisted,
    /// `dependabot[bot]`, `github-actions[bot]`, …
    Bot,
}

const ASSISTANT_NAMES: [&str; 3] = ["claude", "cursor", "copilot"];
const ASSISTANT_EMAILS: [&str; 4] = [
    "noreply@anthropic.com",
    "cursoragent@cursor.com",
    "copilot@github.com",
    "+copilot@users.noreply.github.com",
];

/// "Claude", "Claude Opus 5.5", "Cursor Agent", "Copilot": the first word names the assistant.
fn is_assistant(name: &str, email: &str) -> bool {
    let first = name.split(' ').next().unwrap_or("").to_lowercase();
    let address = email.to_lowercase();
    ASSISTANT_NAMES.contains(&first.as_str())
        || ASSISTANT_EMAILS.iter().any(|a| {
            if let Some(suffix) = a.strip_prefix('+') {
                address.ends_with(&format!("+{suffix}"))
            } else {
                address == *a
            }
        })
}

fn author_type(name: &str, email: &str, co_authors: &str) -> AuthorType {
    let (lname, lemail) = (name.to_lowercase(), email.to_lowercase());
    if lname.ends_with("[bot]") || lemail.contains("[bot]@") {
        return AuthorType::Bot;
    }
    if is_assistant(name, email) {
        return AuthorType::AiAssisted;
    }
    let assisted = co_authors
        .split('\u{1f}')
        .filter(|v| !v.is_empty())
        .any(|value| {
            let co_name = value.split('<').next().unwrap_or("").trim();
            let co_email = value
                .split_once('<')
                .map_or("", |(_, rest)| rest.split('>').next().unwrap_or(""));
            is_assistant(co_name, co_email)
        });
    if assisted {
        AuthorType::AiAssisted
    } else {
        AuthorType::Person
    }
}

// -------------------------------------------------------------------- log

/// One row of the graph: what is kept for every commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitRow {
    pub id: String,
    /// First parent first; empty for a root commit.
    pub parents: Vec<String>,
    pub author: u32,
    pub author_time: i64,
    pub committer: u32,
    pub committer_time: i64,
    pub subject: String,
    pub author_type: AuthorType,
}

impl CommitRow {
    pub fn is_root(&self) -> bool {
        self.parents.is_empty()
    }
}

/// Hash, parents, author name, email and time, committer name and time, subject, and the `Co-authored-by`
/// values separated by 0x1F; every field NUL-terminated.
const LOG_FORMAT: &str = "%H%x00%P%x00%an%x00%ae%x00%at%x00%cn%x00%ct%x00%s%x00%(trailers:key=Co-authored-by,valueonly=true,separator=%x1f)%x00";
const LOG_FIELDS: usize = 9;

/// Which commits the graph shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LogScope {
    /// Every ref except the stash and Graft's own refs, minus the `hidden` ones (full ref names or patterns).
    All { hidden: Vec<String> },
    /// Only what these refs reach (solo).
    Only { refs: Vec<String> },
}

impl Default for LogScope {
    fn default() -> Self {
        LogScope::All { hidden: Vec::new() }
    }
}

/// `git log --topo-order -z …` for `scope`, at most `limit` commits.
pub fn log_command(scope: &LogScope, limit: Option<usize>) -> GitCommand {
    command(scope, limit, LOG_FORMAT, &[], None)
}

/// What a search over the history looks in (Commit Graph, Search).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchKind {
    /// The whole message, ignoring case.
    Message,
    /// The author's name or email, ignoring case.
    Author,
    /// Commits that touched a path containing the text.
    Path,
    /// Commits that changed how often the text occurs (`git log -S`).
    Content,
}

/// The ids of the commits of `scope` that match, newest first. The text is never read as a pattern or an option.
pub fn search_log(
    runner: &GitRunner,
    cwd: &Path,
    scope: &LogScope,
    first_parent: bool,
    kind: SearchKind,
    query: &str,
    cancel: &CancelToken,
) -> Result<Vec<String>, LogError> {
    let mut extra = Vec::new();
    if first_parent {
        extra.push("--first-parent".to_owned());
    }
    let mut path = None;
    match kind {
        SearchKind::Message | SearchKind::Author => {
            extra.extend(["--fixed-strings", "--regexp-ignore-case"].map(String::from));
            let option = if kind == SearchKind::Message {
                "--grep"
            } else {
                "--author"
            };
            extra.push(format!("{option}={query}"));
        }
        SearchKind::Content => extra.push(format!("-S{query}")),
        SearchKind::Path => path = Some(format!(":(icase)*{query}*")),
    }
    let out = runner.run(
        &command(scope, None, "%H", &extra, path.as_deref()),
        cwd,
        cancel,
    )?;
    out.stdout
        .split(|b| *b == 0)
        .filter(|t| !t.is_empty())
        .map(|t| object_id(t).map_err(LogError::from))
        .collect()
}

/// [`read_log`] along first parents only: each row keeps just the parent the walk followed, so no lane waits for a
/// commit that is not listed.
pub fn read_first_parent_log(
    runner: &GitRunner,
    cwd: &Path,
    scope: &LogScope,
    people: &mut People,
    cancel: &CancelToken,
) -> Result<Vec<CommitRow>, LogError> {
    let extra = ["--first-parent".to_owned()];
    let out = runner.run(&command(scope, None, LOG_FORMAT, &extra, None), cwd, cancel)?;
    let mut rows = parse_log(&out.stdout, people)?;
    for row in &mut rows {
        row.parents.truncate(1);
    }
    Ok(rows)
}

fn command(
    scope: &LogScope,
    limit: Option<usize>,
    format: &str,
    extra: &[String],
    path: Option<&str>,
) -> GitCommand {
    let mut args: Vec<String> = ["log", "--topo-order", "--no-show-signature", "-z"]
        .map(String::from)
        .to_vec();
    args.push(format!("--format={format}"));
    args.extend(extra.iter().cloned());
    if let Some(limit) = limit {
        args.push(format!("--max-count={limit}"));
    }
    match scope {
        LogScope::All { hidden } => {
            let mut hidden = hidden.clone();
            hidden.sort();
            // An exclude applies to the next `--all` only, so they all come right before it. The stash and
            // Graft's snapshots are drawn as nodes of their own and would flood the history here.
            args.extend(hidden.into_iter().map(|h| format!("--exclude={h}")));
            args.extend(
                ["--exclude=refs/stash", "--exclude=refs/graft/*", "--all"].map(String::from),
            );
        }
        LogScope::Only { refs } => {
            args.push("--end-of-options".to_owned());
            let mut refs = refs.clone();
            refs.sort();
            args.extend(refs);
        }
    }
    if let Some(path) = path {
        args.extend(["--".to_owned(), path.to_owned()]);
    }
    GitCommand::read(args)
}

fn err(what: impl Into<String>) -> ParseError {
    ParseError(what.into())
}

fn object_id(bytes: &[u8]) -> Result<String, ParseError> {
    let ok = matches!(bytes.len(), 40 | 64) && bytes.iter().all(u8::is_ascii_hexdigit);
    if !ok {
        return Err(err(
            "git log printed something else where an object name belongs",
        ));
    }
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

fn timestamp(bytes: &[u8]) -> Result<i64, ParseError> {
    std::str::from_utf8(bytes)
        .ok()
        .and_then(|t| t.parse().ok())
        .ok_or_else(|| err("git log printed something else where a timestamp belongs"))
}

/// Reads [`log_command`]'s output: nine NUL-terminated fields per commit, then the NUL `-z` puts between
/// commits.
pub fn parse_log(bytes: &[u8], people: &mut People) -> Result<Vec<CommitRow>, ParseError> {
    let mut tokens: Vec<&[u8]> = bytes.split(|b| *b == 0).collect();
    // What follows the last NUL is not a field.
    if tokens.last().is_some_and(|t| t.is_empty()) {
        tokens.pop();
    }
    let mut rows = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let fields = &tokens[i..];
        if fields.len() < LOG_FIELDS {
            return Err(err(format!(
                "a git log record ends after {} of {LOG_FIELDS} fields",
                fields.len()
            )));
        }
        let f = &fields[..LOG_FIELDS];
        i += LOG_FIELDS;
        if let Some(terminator) = tokens.get(i) {
            if !terminator.is_empty() {
                return Err(err(format!(
                    "a git log record has more than {LOG_FIELDS} fields"
                )));
            }
            i += 1;
        }
        let parents = if f[1].is_empty() {
            Vec::new()
        } else {
            f[1].split(|b| *b == b' ')
                .map(object_id)
                .collect::<Result<_, _>>()?
        };
        let author_name = decode(f[2]).into_owned();
        let author_email = decode(f[3]).into_owned();
        let co_authors = decode(f[8]).into_owned();
        let author_type = author_type(&author_name, &author_email, &co_authors);
        let author = people.intern(Person {
            name: author_name,
            email: author_email,
        });
        // `%cn` comes without an email: committers are shown by name.
        let committer = people.intern(Person {
            name: decode(f[5]).into_owned(),
            email: String::new(),
        });
        rows.push(CommitRow {
            id: object_id(f[0])?,
            parents,
            author,
            author_time: timestamp(f[4])?,
            committer,
            committer_time: timestamp(f[6])?,
            subject: decode(f[7]).into_owned(),
            author_type,
        });
    }
    Ok(rows)
}

/// Runs the log for `scope` and parses it.
pub fn read_log(
    runner: &GitRunner,
    cwd: &Path,
    scope: &LogScope,
    limit: Option<usize>,
    people: &mut People,
    cancel: &CancelToken,
) -> Result<Vec<CommitRow>, LogError> {
    let out = runner.run(&log_command(scope, limit), cwd, cancel)?;
    Ok(parse_log(&out.stdout, people)?)
}

#[derive(Debug, thiserror::Error)]
pub enum LogError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Parse(#[from] ParseError),
}

/// Lays out `rows` (children before parents) with the lane layout. A parent that is not among the rows (the
/// log was cut at a limit) still gets a lane, so its line runs off the bottom.
pub fn lay_out(rows: &[CommitRow]) -> LaneLayout<u32> {
    let mut ids: HashMap<&str, u32> = HashMap::with_capacity(rows.len() * 2);
    let mut layout = LaneLayout::new();
    let mut parents: Vec<u32> = Vec::new();
    for row in rows {
        let id = number(&mut ids, &row.id);
        parents.clear();
        parents.extend(row.parents.iter().map(|p| number(&mut ids, p)));
        layout.next(id, &parents);
    }
    layout
}

fn number<'a>(ids: &mut HashMap<&'a str, u32>, id: &'a str) -> u32 {
    let next = u32::try_from(ids.len()).expect("fewer than 4 billion commits");
    *ids.entry(id).or_insert(next)
}

// ---------------------------------------------------------------- details

/// Who and when: `time` in seconds since the epoch, `offset_minutes` the zone git recorded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    pub name: String,
    pub email: String,
    pub time: i64,
    pub offset_minutes: i32,
}

/// A `Key: value` trailer at the end of a message, such as `Co-authored-by` or `Signed-off-by`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trailer {
    pub key: String,
    pub value: String,
}

/// Git's `%G?`: whether the commit is signed, and what checking it found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignatureStatus {
    None,
    Good,
    /// Good, but the key's validity is unknown.
    GoodUnknownValidity,
    ExpiredSignature,
    ExpiredKey,
    RevokedKey,
    Bad,
    /// Signed, but it could not be checked (no public key, no gpg).
    CannotCheck,
}

/// A commit's metadata, without its files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitMeta {
    pub id: String,
    /// First parent first; empty for a root commit.
    pub parents: Vec<String>,
    pub author: Signature,
    pub committer: Signature,
    pub signature: SignatureStatus,
    pub trailers: Vec<Trailer>,
    /// The whole message: subject, blank line, body, trailers.
    pub message: String,
}

impl CommitMeta {
    /// The message's first line.
    pub fn subject(&self) -> &str {
        self.message.split('\n').next().unwrap_or("")
    }
}

/// Everything the details panel shows: the metadata and what the commit changed against its first parent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitDetails {
    pub meta: CommitMeta,
    pub files: Vec<ChangedFile>,
}

const DETAILS_FORMAT: &str = "%H%x00%P%x00%an%x00%ae%x00%ad%x00%cn%x00%ce%x00%cd%x00%G?%x00%(trailers:only=true,unfold=true,separator=%x1e,key_value_separator=%x1f)%x00%B";

/// `git log -1` for one commit. `id` is a full or abbreviated object name or a ref.
pub fn details_command(id: &str) -> Result<GitCommand, ParseError> {
    if id.is_empty() || id.starts_with('-') || id.contains(['\0', '\n']) {
        return Err(err("not a commit name"));
    }
    Ok(GitCommand::read([
        "log".to_owned(),
        "-1".to_owned(),
        "--no-show-signature".to_owned(),
        "--date=raw".to_owned(),
        format!("--format={DETAILS_FORMAT}"),
        id.to_owned(),
        "--".to_owned(),
    ]))
}

fn signature(name: &[u8], email: &[u8], raw: &[u8]) -> Result<Signature, ParseError> {
    let raw = String::from_utf8_lossy(raw);
    let (seconds, zone) = raw.split_once(' ').unwrap_or((&raw, "+0000"));
    let time = seconds
        .parse()
        .map_err(|_| err("a date in the commit details is not a timestamp"))?;
    let sign = if zone.starts_with('-') { -1 } else { 1 };
    let digits = format!("{:0>4}", zone.get(1..).unwrap_or(""));
    let hours: i32 = digits[..2].parse().unwrap_or(0);
    let minutes: i32 = digits[digits.len() - 2..].parse().unwrap_or(0);
    Ok(Signature {
        name: decode(name).into_owned(),
        email: decode(email).into_owned(),
        time,
        offset_minutes: sign * (hours * 60 + minutes),
    })
}

fn signature_status(code: &[u8]) -> SignatureStatus {
    match code {
        b"G" => SignatureStatus::Good,
        b"U" => SignatureStatus::GoodUnknownValidity,
        b"X" => SignatureStatus::ExpiredSignature,
        b"Y" => SignatureStatus::ExpiredKey,
        b"R" => SignatureStatus::RevokedKey,
        b"B" => SignatureStatus::Bad,
        b"E" => SignatureStatus::CannotCheck,
        _ => SignatureStatus::None,
    }
}

/// Reads [`details_command`]'s output: ten NUL-terminated fields, then the message, which is everything left.
pub fn parse_details(bytes: &[u8]) -> Result<CommitMeta, ParseError> {
    let mut fields: Vec<&[u8]> = Vec::with_capacity(10);
    let mut start = 0;
    for (i, b) in bytes.iter().enumerate() {
        if *b == 0 {
            fields.push(&bytes[start..i]);
            start = i + 1;
            if fields.len() == 10 {
                break;
            }
        }
    }
    if fields.len() < 10 {
        return Err(err(format!(
            "commit details have {} fields, expected 11",
            fields.len() + 1
        )));
    }
    let message = decode(&bytes[start..]).trim_end_matches('\n').to_owned();
    let trailers = decode(fields[9])
        .split('\u{1e}')
        .filter(|t| !t.is_empty())
        .map(|t| {
            let (key, value) = t.split_once('\u{1f}').unwrap_or((t, ""));
            Trailer {
                key: key.to_owned(),
                value: value.to_owned(),
            }
        })
        .collect();
    Ok(CommitMeta {
        id: object_id(fields[0])?,
        parents: fields[1]
            .split(|b| *b == b' ')
            .filter(|p| !p.is_empty())
            .map(object_id)
            .collect::<Result<_, _>>()?,
        author: signature(fields[2], fields[3], fields[4])?,
        committer: signature(fields[5], fields[6], fields[7])?,
        signature: signature_status(fields[8]),
        trailers,
        message,
    })
}

/// Reads a commit's metadata and its changed files (against the first parent, or nothing for a root).
pub fn read_details(
    runner: &GitRunner,
    cwd: &Path,
    id: &str,
    cancel: &CancelToken,
) -> Result<CommitDetails, LogError> {
    let out = runner.run(&details_command(id)?, cwd, cancel)?;
    let meta = parse_details(&out.stdout)?;
    let listed = runner.run(
        &changed_files_command(
            &DiffTarget::Commit(meta.id.clone()),
            DiffOptions::default(),
            &[],
        ),
        cwd,
        cancel,
    )?;
    Ok(CommitDetails {
        files: parse_changed_files(&listed.stdout)?,
        meta,
    })
}
