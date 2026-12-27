// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Review comments on an agent's work, kept in the repository (`$GIT_COMMON_DIR/graft/review.json`) so that every
//! worktree, and an agent in one of them, reads the same list.

use std::fs;
use std::io::Write;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub id: u32,
    /// The agent's branch.
    pub branch: String,
    pub path: String,
    /// The line in the worktree's version of the file.
    pub line: u32,
    pub text: String,
    #[serde(default)]
    pub resolved: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Stored {
    version: u32,
    comments: Vec<Comment>,
}

#[derive(Debug, thiserror::Error)]
pub enum ReviewError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("the review comments file cannot be read; move it away to start again")]
    Unreadable,
    #[error("a comment needs a branch, a file and some text")]
    Empty,
    #[error("there is no such comment")]
    Unknown,
}

/// The comments of one repository. A change is a read and a write, so the caller holds the write queue (ADR-3).
pub struct Comments {
    file: PathBuf,
}

impl Comments {
    pub fn new(common_dir: &std::path::Path) -> Self {
        Self {
            file: common_dir.join("graft").join("review.json"),
        }
    }

    pub fn list(&self) -> Result<Vec<Comment>, ReviewError> {
        let bytes = match fs::read(&self.file) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        // A newer or broken file is left as it is rather than written over.
        let stored: Stored = serde_json::from_slice(&bytes).map_err(|_| ReviewError::Unreadable)?;
        if stored.version != VERSION {
            return Err(ReviewError::Unreadable);
        }
        Ok(stored.comments)
    }

    fn save(&self, comments: Vec<Comment>) -> Result<(), ReviewError> {
        let stored = Stored {
            version: VERSION,
            comments,
        };
        let text = serde_json::to_vec_pretty(&stored).map_err(std::io::Error::from)?;
        if let Some(folder) = self.file.parent() {
            fs::create_dir_all(folder)?;
        }
        let temp = self
            .file
            .with_extension(format!("tmp.{}", std::process::id()));
        let mut out = fs::File::create(&temp)?;
        out.write_all(&text)?;
        out.sync_all()?;
        fs::rename(&temp, &self.file)?;
        Ok(())
    }

    pub fn add(&self, branch: &str, path: &str, line: u32, text: &str) -> Result<(), ReviewError> {
        let text = text.trim();
        if branch.is_empty() || path.is_empty() || text.is_empty() {
            return Err(ReviewError::Empty);
        }
        let mut comments = self.list()?;
        let id = comments.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        comments.push(Comment {
            id,
            branch: branch.to_owned(),
            path: path.to_owned(),
            line,
            text: text.to_owned(),
            resolved: false,
        });
        self.save(comments)
    }

    /// Marks a comment handled. It stays in the file.
    pub fn resolve(&self, id: u32) -> Result<(), ReviewError> {
        let mut comments = self.list()?;
        let comment = comments
            .iter_mut()
            .find(|c| c.id == id)
            .ok_or(ReviewError::Unknown)?;
        comment.resolved = true;
        self.save(comments)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_are_kept_resolved_and_a_broken_file_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let comments = Comments::new(dir.path());
        assert!(comments.list().unwrap().is_empty());
        comments
            .add("agent/a", "src/x.rs", 3, " rename this ")
            .unwrap();
        comments.add("agent/a", "src/x.rs", 9, "and this").unwrap();
        comments.resolve(1).unwrap();
        let list = comments.list().unwrap();
        assert_eq!(
            (list[0].resolved, list[0].text.as_str()),
            (true, "rename this")
        );
        assert_eq!(list[1].id, 2);
        assert!(comments.add("agent/a", "src/x.rs", 1, "  ").is_err());
        assert!(comments.resolve(7).is_err());
        let file = dir.path().join("graft").join("review.json");
        std::fs::write(&file, "not json").unwrap();
        assert!(comments.add("agent/a", "f", 1, "t").is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "not json");
    }
}
