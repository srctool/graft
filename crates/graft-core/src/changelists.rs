// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Changelists (ADR-15): uncommitted changes in named groups, in place of staged and unstaged.
//!
//! Which list a file is in lives in `$GIT_DIR/graft/changelists.json`, one per working tree; which of the two
//! views a repository uses lives in `$GIT_COMMON_DIR/graft/state.json`. Git's own index is left as it is: a
//! list is committed through a temporary one.
//!
//! Every function here that writes expects the caller to hold the repository's write queue (ADR-3).

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::git::{CancelToken, GitCommand, GitError, GitRunner};
use crate::history::TempIndex;
use crate::session::RepoPaths;
use crate::status::ChangeEntry;
use crate::text::GitPath;

const VERSION: u32 = 1;
/// The list that is always there.
pub const DEFAULT_ID: u32 = 0;
const DEFAULT_NAME: &str = "Default";

#[derive(Debug, thiserror::Error)]
pub enum ChangelistError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error("could not read or write the changelists: {0}")]
    Io(#[from] std::io::Error),
    /// Written by a later Graft: shown to nobody and never rewritten.
    #[error("the changelists were written by a newer Graft")]
    NewerFormat,
    #[error("there is no such changelist")]
    Unknown,
    #[error("a changelist needs a name of its own")]
    NameTaken,
    #[error("the Default changelist can't be deleted")]
    DefaultStays,
    #[error("a changelist can't be committed during a merge or with a conflicted file in it")]
    Conflicted,
}

/// A path as stored: text, or the bytes of one that is not UTF-8.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(untagged)]
enum Stored {
    Text(String),
    Bytes(Vec<u8>),
}

impl From<&GitPath> for Stored {
    fn from(path: &GitPath) -> Self {
        match std::str::from_utf8(path.as_bytes()) {
            Ok(text) => Self::Text(text.to_owned()),
            Err(_) => Self::Bytes(path.as_bytes().to_vec()),
        }
    }
}

impl Stored {
    fn path(&self) -> GitPath {
        match self {
            Self::Text(text) => GitPath::from(text.as_str()),
            Self::Bytes(bytes) => GitPath::from_bytes(bytes.clone()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct List {
    pub id: u32,
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// The commit message being written for it.
    #[serde(default)]
    pub draft: String,
    #[serde(default)]
    files: BTreeSet<Stored>,
}

impl List {
    fn new(id: u32, name: &str) -> Self {
        Self {
            id,
            name: name.to_owned(),
            description: String::new(),
            draft: String::new(),
            files: BTreeSet::new(),
        }
    }

    pub fn files(&self) -> Vec<GitPath> {
        self.files.iter().map(Stored::path).collect()
    }

    /// The same list with only those of its files that are in `wanted`: what a commit of some of them takes.
    #[must_use]
    pub fn only(&self, wanted: &[GitPath]) -> List {
        let wanted: BTreeSet<Stored> = wanted.iter().map(Stored::from).collect();
        List {
            files: self.files.intersection(&wanted).cloned().collect(),
            ..self.clone()
        }
    }
}

/// One working tree's changelists.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Changelists {
    version: u32,
    /// New changes land here.
    pub active: u32,
    pub lists: Vec<List>,
}

impl Default for Changelists {
    fn default() -> Self {
        Self {
            version: VERSION,
            active: DEFAULT_ID,
            lists: vec![List::new(DEFAULT_ID, DEFAULT_NAME)],
        }
    }
}

fn file(paths: &RepoPaths) -> PathBuf {
    paths.git_dir.join("graft").join("changelists.json")
}

/// The stored lists. A file that can't be read is set aside, never overwritten, and the defaults are used.
pub fn load(paths: &RepoPaths) -> Result<Changelists, ChangelistError> {
    let Some(value) = read_json(&file(paths))? else {
        return Ok(Changelists::default());
    };
    match serde_json::from_value::<Changelists>(value) {
        Ok(mut lists) => {
            if !lists.lists.iter().any(|l| l.id == DEFAULT_ID) {
                lists.lists.insert(0, List::new(DEFAULT_ID, DEFAULT_NAME));
            }
            Ok(lists)
        }
        Err(_) => {
            set_aside(&file(paths))?;
            Ok(Changelists::default())
        }
    }
}

pub fn save(paths: &RepoPaths, lists: &Changelists) -> Result<(), ChangelistError> {
    let text = serde_json::to_vec_pretty(lists).map_err(std::io::Error::from)?;
    write_atomic(&file(paths), &text)
}

/// The file's JSON, `None` when there is none or it was corrupt. A newer version is refused.
fn read_json(path: &Path) -> Result<Option<Value>, ChangelistError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let value: Option<Value> = serde_json::from_slice(&bytes).ok();
    let version = value.as_ref().and_then(|v| v["version"].as_u64());
    match (value, version) {
        (_, Some(v)) if v > u64::from(VERSION) => Err(ChangelistError::NewerFormat),
        (Some(value), Some(_)) => Ok(Some(value)),
        _ => {
            set_aside(path)?;
            Ok(None)
        }
    }
}

fn set_aside(path: &Path) -> std::io::Result<()> {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".corrupt-{}", crate::history::now()));
    fs::rename(path, name)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), ChangelistError> {
    let folder = path.parent().unwrap_or(path);
    fs::create_dir_all(folder)?;
    let temp = path.with_extension(format!("tmp.{}", std::process::id()));
    let mut out = fs::File::create(&temp)?;
    out.write_all(bytes)?;
    out.sync_all()?;
    fs::rename(&temp, path)?;
    Ok(())
}

impl Changelists {
    fn index_of(&self, id: u32) -> Result<usize, ChangelistError> {
        self.lists
            .iter()
            .position(|l| l.id == id)
            .ok_or(ChangelistError::Unknown)
    }

    pub fn get(&self, id: u32) -> Result<&List, ChangelistError> {
        Ok(&self.lists[self.index_of(id)?])
    }

    fn free_name(&self, name: &str, but: Option<u32>) -> Result<String, ChangelistError> {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        let taken = self
            .lists
            .iter()
            .any(|l| Some(l.id) != but && l.name.to_lowercase() == name.to_lowercase());
        if name.is_empty() || taken {
            return Err(ChangelistError::NameTaken);
        }
        Ok(name)
    }

    pub fn create(&mut self, name: &str, description: &str) -> Result<u32, ChangelistError> {
        let name = self.free_name(name, None)?;
        let id = self.lists.iter().map(|l| l.id).max().unwrap_or(DEFAULT_ID) + 1;
        let mut list = List::new(id, &name);
        list.description = description.to_owned();
        self.lists.push(list);
        Ok(id)
    }

    /// Changes what is given of a list's name, description and commit message draft.
    pub fn edit(
        &mut self,
        id: u32,
        name: Option<&str>,
        description: Option<&str>,
        draft: Option<&str>,
    ) -> Result<(), ChangelistError> {
        let at = self.index_of(id)?;
        let name = name.map(|n| self.free_name(n, Some(id))).transpose()?;
        let list = &mut self.lists[at];
        if let Some(name) = name {
            list.name = name;
        }
        if let Some(description) = description {
            list.description = description.to_owned();
        }
        if let Some(draft) = draft {
            list.draft = draft.to_owned();
        }
        Ok(())
    }

    /// Its files go to Default, which also becomes active if this one was.
    pub fn delete(&mut self, id: u32) -> Result<(), ChangelistError> {
        if id == DEFAULT_ID {
            return Err(ChangelistError::DefaultStays);
        }
        let gone = self.lists.remove(self.index_of(id)?);
        let at = self.index_of(DEFAULT_ID)?;
        self.lists[at].files.extend(gone.files);
        if self.active == id {
            self.active = DEFAULT_ID;
        }
        Ok(())
    }

    pub fn set_active(&mut self, id: u32) -> Result<(), ChangelistError> {
        self.index_of(id)?;
        self.active = id;
        Ok(())
    }

    pub fn move_files(&mut self, files: &[GitPath], to: u32) -> Result<(), ChangelistError> {
        let to = self.index_of(to)?;
        for path in files {
            let stored = Stored::from(path);
            for list in &mut self.lists {
                list.files.remove(&stored);
            }
            self.lists[to].files.insert(stored);
        }
        Ok(())
    }

    /// Brings the lists up to what is changed now: a renamed file stays in its list, a change that is gone is
    /// dropped, and a new one lands in the active list. Says whether anything moved.
    pub fn reconcile(&mut self, changes: &[ChangeEntry]) -> bool {
        let mut was: BTreeMap<Stored, u32> = BTreeMap::new();
        for list in &self.lists {
            for stored in &list.files {
                was.insert(stored.clone(), list.id);
            }
        }
        let active = self
            .index_of(self.active)
            .map_or(DEFAULT_ID, |_| self.active);
        let mut now: BTreeMap<u32, BTreeSet<Stored>> = BTreeMap::new();
        for change in changes.iter().filter(|c| !c.ignored) {
            let stored = Stored::from(&change.path);
            let id = was
                .get(&stored)
                .or_else(|| {
                    let from = change.original_path.as_ref()?;
                    was.get(&Stored::from(from))
                })
                .copied()
                .unwrap_or(active);
            now.entry(id).or_default().insert(stored);
        }
        let mut moved = false;
        for list in &mut self.lists {
            let files = now.remove(&list.id).unwrap_or_default();
            moved |= files != list.files;
            list.files = files;
        }
        moved
    }
}

/// Whether the repository shows changelists in place of staged and unstaged.
pub fn mode(paths: &RepoPaths) -> Result<bool, ChangelistError> {
    let state = read_json(&state_file(paths))?;
    Ok(state.is_some_and(|s| s["changesView"] == "changelists"))
}

pub fn set_mode(paths: &RepoPaths, changelists: bool) -> Result<(), ChangelistError> {
    let path = state_file(paths);
    let mut state = read_json(&path)?.unwrap_or_else(|| json!({ "version": VERSION }));
    state["changesView"] = json!(if changelists {
        "changelists"
    } else {
        "staging"
    });
    let text = serde_json::to_vec_pretty(&state).map_err(std::io::Error::from)?;
    write_atomic(&path, &text)
}

fn state_file(paths: &RepoPaths) -> PathBuf {
    paths.common_dir.join("graft").join("state.json")
}

/// Turning changelists on: what was staged becomes a list of its own, the rest goes to the active one.
pub fn adopt_staged(
    lists: &mut Changelists,
    changes: &[ChangeEntry],
) -> Result<(), ChangelistError> {
    lists.reconcile(changes);
    let staged: Vec<GitPath> = changes
        .iter()
        .filter(|c| c.index.is_some() && c.conflict.is_none())
        .map(|c| c.path.clone())
        .collect();
    if staged.is_empty() {
        return Ok(());
    }
    let id = match lists.lists.iter().find(|l| l.name == "Staged") {
        Some(list) => list.id,
        None => lists.create("Staged", "")?,
    };
    lists.move_files(&staged, id)
}

/// An index holding `HEAD` plus one list's files, to check and commit the list with. The user's own index is
/// not read or written until [`ListIndex::settle`].
pub struct ListIndex {
    runner: GitRunner,
    specs: Vec<OsString>,
    _file: TempIndex,
}

impl ListIndex {
    /// `changes` is the working tree's status, which names the old path of a rename and any conflict.
    pub fn build(
        runner: &GitRunner,
        paths: &RepoPaths,
        list: &List,
        changes: &[ChangeEntry],
        cancel: &CancelToken,
    ) -> Result<Self, ChangelistError> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let top = &paths.top_level;
        if paths.git_dir.join("MERGE_HEAD").exists() {
            return Err(ChangelistError::Conflicted);
        }
        let mut specs = Vec::new();
        for path in list.files() {
            let change = changes.iter().find(|c| c.path == path);
            if change.is_some_and(|c| c.conflict.is_some()) {
                return Err(ChangelistError::Conflicted);
            }
            if let Some(from) = change.and_then(|c| c.original_path.as_ref()) {
                specs.push(literal(from));
            }
            specs.push(literal(&path));
        }
        let folder = paths.git_dir.join("graft");
        fs::create_dir_all(&folder)?;
        let file = TempIndex(folder.join(format!(
            "commit-index.{}.{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )));
        let runner = runner.clone().with_env("GIT_INDEX_FILE", &file.0);
        let born = GitCommand::read(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]);
        let tree = match runner.run(&born, top, cancel) {
            Ok(_) => ["read-tree", "HEAD"],
            Err(GitError::Failed { code: Some(1), .. }) => ["read-tree", "--empty"],
            Err(e) => return Err(e.into()),
        };
        runner.run(&GitCommand::write(tree), top, cancel)?;
        if !specs.is_empty() {
            let mut args: Vec<OsString> =
                ["add", "--force", "-A", "--"].map(OsString::from).to_vec();
            args.extend(specs.iter().cloned());
            runner.run(&GitCommand::write(args), top, cancel)?;
        }
        Ok(Self {
            runner,
            specs,
            _file: file,
        })
    }

    /// Git with the list's index.
    pub fn runner(&self) -> &GitRunner {
        &self.runner
    }

    /// After the commit: the user's index takes the committed version of the list's files, and keeps the rest.
    pub fn settle(
        &self,
        runner: &GitRunner,
        top: &Path,
        cancel: &CancelToken,
    ) -> Result<(), ChangelistError> {
        if self.specs.is_empty() {
            return Ok(());
        }
        let mut args: Vec<OsString> = ["reset", "--quiet", "HEAD", "--"]
            .map(OsString::from)
            .to_vec();
        args.extend(self.specs.iter().cloned());
        runner.run(&GitCommand::write(args), top, cancel)?;
        Ok(())
    }
}

/// The pathspec for exactly this file.
fn literal(path: &GitPath) -> OsString {
    let mut spec = OsString::from(":(literal)");
    spec.push(path.to_os_string());
    spec
}
