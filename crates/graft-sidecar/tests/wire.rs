// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Paths and roots on the wire, without git: the carriage of bytes that are not UTF-8, the checks on paths a
//! request names, and the reading of `file://` roots.

use graft_core::text::GitPath;
use graft_sidecar::wire::{path_fields, root_to_path, PathRef};

#[test]
fn a_utf8_path_travels_as_text_and_other_bytes_as_base64_with_a_stand_in() {
    assert_eq!(
        path_fields(&GitPath::from("src/café.rs")),
        ("src/café.rs".to_owned(), None)
    );
    let (text, b64) = path_fields(&GitPath::from_bytes(b"caf\xe9.txt".to_vec()));
    assert_eq!(text, "café.txt");
    assert_eq!(b64.as_deref(), Some("Y2Fm6S50eHQ="));
}

#[test]
fn a_request_may_name_a_path_by_text_or_by_bytes_and_bytes_win() {
    let by_text = PathRef {
        path: Some("a/b.txt".into()),
        path_b64: None,
    };
    assert_eq!(by_text.resolve().unwrap().as_bytes(), b"a/b.txt");
    let by_bytes = PathRef {
        path: Some("café.txt".into()),
        path_b64: Some("Y2Fm6S50eHQ=".into()),
    };
    assert_eq!(by_bytes.resolve().unwrap().as_bytes(), b"caf\xe9.txt");
    assert!(PathRef {
        path: None,
        path_b64: Some("not base64!".into())
    }
    .resolve()
    .is_err());
}

#[test]
fn paths_outside_the_root_or_without_a_name_are_refused() {
    for bad in ["", "/etc/passwd", "../x", "a/../../x", "a/..", "has\0nul"] {
        let r = PathRef {
            path: Some(bad.into()),
            path_b64: None,
        };
        assert!(r.resolve().is_err(), "{bad:?}");
    }
    assert!(PathRef::default().resolve().is_err());
    // Names that merely contain dots are fine.
    for good in ["..a", "a..b", ".gitignore", "a/.hidden/b"] {
        let r = PathRef {
            path: Some(good.into()),
            path_b64: None,
        };
        assert!(r.resolve().is_ok(), "{good:?}");
    }
}

#[test]
fn a_root_is_a_path_or_a_file_uri_that_may_be_percent_encoded() {
    assert_eq!(
        root_to_path("/work/repo").unwrap(),
        std::path::PathBuf::from("/work/repo")
    );
    assert!(root_to_path("").is_err());
    #[cfg(unix)]
    {
        assert_eq!(
            root_to_path("file:///work/my%20repo").unwrap(),
            std::path::PathBuf::from("/work/my repo")
        );
        assert_eq!(
            root_to_path("file://localhost/work/r").unwrap(),
            std::path::PathBuf::from("/work/r")
        );
        assert_eq!(
            root_to_path("file:///work/100%25").unwrap(),
            std::path::PathBuf::from("/work/100%")
        );
        // A stray percent sign stays as it is.
        assert_eq!(
            root_to_path("file:///work/50%").unwrap(),
            std::path::PathBuf::from("/work/50%")
        );
    }
    assert!(root_to_path("file://otherhost/work").is_err());
}
