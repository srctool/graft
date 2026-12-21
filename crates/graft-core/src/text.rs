// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Text git prints. Git stores names and messages as bytes: modern commits are UTF-8, but old ones (and ones
//! written without an `encoding` header) may be Latin-1 or Windows-1252. So paths stay bytes ([`GitPath`]) and
//! are only decoded to show them: invalid UTF-8 is read as Windows-1252, which maps every byte, so `Jos\xE9`
//! shows as "José" rather than a replacement character (the Kotlin app's rule).

use std::borrow::Cow;
use std::fmt;
use std::path::PathBuf;

/// Windows-1252 for bytes 0x80..=0x9F; every other byte is the same code point as in Latin-1.
const CP1252_HIGH: [char; 32] = [
    '\u{20AC}', '\u{0081}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008D}', '\u{017D}', '\u{008F}',
    '\u{0090}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}', '\u{009D}', '\u{017E}', '\u{0178}',
];

/// Decodes git text: UTF-8 when it is valid, Windows-1252 when it is not.
pub fn decode(bytes: &[u8]) -> Cow<'_, str> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Cow::Borrowed(text),
        Err(_) => Cow::Owned(
            bytes
                .iter()
                .map(|&b| match b {
                    0x80..=0x9F => CP1252_HIGH[usize::from(b - 0x80)],
                    _ => char::from(b),
                })
                .collect(),
        ),
    }
}

/// A path as git printed it: raw bytes, relative to a repository root, `/`-separated. Kept as bytes so a later
/// `git add -- <path>` names exactly the file git named, whatever its encoding.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GitPath(Vec<u8>);

impl GitPath {
    pub fn from_bytes(bytes: impl Into<Vec<u8>>) -> Self {
        Self(bytes.into())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The path as an argument for `git`: the exact bytes on Unix, the displayed text elsewhere (Windows
    /// paths are valid Unicode; a name git printed in another encoding cannot be created there).
    pub fn to_os_string(&self) -> std::ffi::OsString {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            std::ffi::OsString::from_vec(self.0.clone())
        }
        #[cfg(not(unix))]
        {
            self.display().into_owned().into()
        }
    }

    /// The text to show.
    pub fn display(&self) -> Cow<'_, str> {
        decode(&self.0)
    }

    /// `self/other`, or `other` when `self` is the repository root (empty).
    pub fn join(&self, other: &GitPath) -> GitPath {
        if self.0.is_empty() {
            return other.clone();
        }
        let mut bytes = self.0.clone();
        bytes.push(b'/');
        bytes.extend_from_slice(&other.0);
        GitPath(bytes)
    }

    /// The file-system path under `base`. On Unix the bytes are used as they are; elsewhere the decoded text,
    /// because those file systems name files in Unicode.
    pub fn under(&self, base: &std::path::Path) -> PathBuf {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            base.join(std::ffi::OsStr::from_bytes(&self.0))
        }
        #[cfg(not(unix))]
        {
            base.join(&*self.display())
        }
    }
}

impl fmt::Debug for GitPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.display())
    }
}

impl From<&str> for GitPath {
    fn from(text: &str) -> Self {
        Self(text.as_bytes().to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_is_kept_and_invalid_utf8_is_windows_1252() {
        assert_eq!(decode("café".as_bytes()), "café");
        assert_eq!(decode(b"caf\xE9.txt"), "café.txt");
        assert_eq!(decode(b"price \x80 5"), "price \u{20AC} 5");
        assert_eq!(decode(b"quote\x93x\x94"), "quote\u{201C}x\u{201D}");
    }

    #[test]
    fn join_skips_an_empty_root() {
        let root = GitPath::from("");
        assert_eq!(root.join(&GitPath::from("sub")), GitPath::from("sub"));
        assert_eq!(
            GitPath::from("a").join(&GitPath::from("b")),
            GitPath::from("a/b")
        );
    }
}
