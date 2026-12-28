// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! What Graft adds to Croft's own UI: the status bar item (the branch with its ahead and behind counts) and the
//! dock badge (how many files changed). The texts are made here, in pure functions, so they are tested without a
//! host; `server.rs` sends them as `ui.statusItem` and `ui.badge` requests.

use graft_core::session::{Operation, Snapshot};
use graft_core::status::StatusTree;

/// The status bar item's text and tooltip for a repository's snapshot.
pub fn branch_item(snapshot: &Snapshot) -> (String, String) {
    let mut text = match (&snapshot.branch, &snapshot.head) {
        (Some(branch), _) => branch.clone(),
        (None, Some(head)) => format!("detached at {}", &head[..head.len().min(8)]),
        (None, None) => "no commits yet".to_owned(),
    };
    let mut tip = match (&snapshot.branch, &snapshot.upstream) {
        (Some(branch), Some(upstream)) => format!("On branch {branch}, tracking {upstream}"),
        (Some(branch), None) => format!("On branch {branch}, no upstream"),
        (None, _) => text.clone(),
    };
    if snapshot.ahead > 0 {
        text.push_str(&format!(" ↑{}", snapshot.ahead));
        tip.push_str(&format!("; {} to push", snapshot.ahead));
    }
    if snapshot.behind > 0 {
        text.push_str(&format!(" ↓{}", snapshot.behind));
        tip.push_str(&format!("; {} to pull", snapshot.behind));
    }
    if snapshot.upstream_gone {
        tip.push_str("; the upstream branch is gone");
    }
    if let Some(operation) = snapshot.operation {
        let word = match operation {
            Operation::Merge => "merging",
            Operation::Rebase => "rebasing",
            Operation::Am => "applying patches",
            Operation::CherryPick => "cherry-picking",
            Operation::Revert => "reverting",
            Operation::Bisect => "bisecting",
        };
        text.push_str(&format!(" ({word})"));
        tip.push_str(&format!("; {word} in progress"));
    }
    (text, tip)
}

/// Changed files in a status tree, submodules included, ignored files not: the dock badge's count.
pub fn change_count(tree: &StatusTree) -> usize {
    tree.copies
        .iter()
        .map(|copy| copy.status.entries.iter().filter(|e| !e.ignored).count())
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot() -> Snapshot {
        Snapshot {
            head: Some("0123456789abcdef".to_owned()),
            branch: Some("main".to_owned()),
            upstream: Some("origin/main".to_owned()),
            ..Snapshot::default()
        }
    }

    #[test]
    fn a_branch_level_with_its_upstream_is_just_its_name() {
        let (text, tip) = branch_item(&snapshot());
        assert_eq!(text, "main");
        assert_eq!(tip, "On branch main, tracking origin/main");
    }

    #[test]
    fn ahead_and_behind_follow_the_name_and_the_tooltip_says_what_to_do() {
        let mut s = snapshot();
        s.ahead = 2;
        s.behind = 1;
        let (text, tip) = branch_item(&s);
        assert_eq!(text, "main ↑2 ↓1");
        assert_eq!(
            tip,
            "On branch main, tracking origin/main; 2 to push; 1 to pull"
        );
    }

    #[test]
    fn detached_unborn_untracked_gone_and_in_progress_are_each_said() {
        let mut s = snapshot();
        s.branch = None;
        assert_eq!(branch_item(&s).0, "detached at 01234567");
        s.head = None;
        assert_eq!(branch_item(&s).0, "no commits yet");
        let mut s = snapshot();
        s.upstream = None;
        assert_eq!(
            branch_item(&s).1,
            "On branch main, no upstream",
            "no counts without an upstream"
        );
        let mut s = snapshot();
        s.upstream_gone = true;
        s.operation = Some(Operation::Rebase);
        let (text, tip) = branch_item(&s);
        assert_eq!(text, "main (rebasing)");
        assert!(
            tip.contains("the upstream branch is gone") && tip.ends_with("rebasing in progress")
        );
    }
}
