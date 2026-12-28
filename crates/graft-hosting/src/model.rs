// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The neutral vocabulary (Provider Model): what the lists and views are built from, whatever hosts the code.
//! Times are the ISO-8601 text the host sent; the views show them as "3 hours ago".

use serde::Serialize;

/// A repository on a host: `github.com`, `owner`, `name`. Hosts other than github.com are named here so a
/// later provider needs no change to the type.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostedRepo {
    pub host: String,
    pub owner: String,
    pub name: String,
}

impl HostedRepo {
    pub fn new(host: &str, owner: &str, name: &str) -> Self {
        Self {
            host: host.to_ascii_lowercase(),
            owner: owner.to_owned(),
            name: name.to_owned(),
        }
    }

    /// `owner/name`, as people write it.
    pub fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }
}

/// A person on the host. `login` is the handle; an account that was deleted is `ghost` with no avatar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub login: String,
    pub avatar_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Label {
    pub name: String,
    /// Six hex digits, no `#`.
    pub color: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeState {
    Open,
    Closed,
    Merged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum IssueState {
    Open,
    Closed,
}

/// Where the reviews stand, as the host decides it from the rules of the branch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewState {
    Approved,
    ChangesRequested,
    ReviewRequired,
    /// The host has no verdict: nobody was asked, or the branch has no rule.
    None,
}

/// What one check, or all of them together, came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckState {
    Queued,
    Running,
    Success,
    Failure,
    /// Finished without an opinion (`neutral`), or did not run (`skipped`).
    Neutral,
    Skipped,
    Cancelled,
    /// Finished, but waits for someone to act (`action_required`).
    ActionRequired,
}

impl CheckState {
    /// Finished and failed in a way that blocks: what makes the dot red.
    pub fn is_failure(self) -> bool {
        matches!(self, Self::Failure)
    }

    /// Not finished: what makes the dot yellow.
    pub fn is_pending(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }
}

/// One check run or commit status on a change request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub name: String,
    pub state: CheckState,
    /// A one-line description, when the host gave one.
    pub summary: Option<String>,
    /// The page of the run on the host; the view opens it only after asking.
    pub url: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    /// The branch rules require it to pass.
    pub required: bool,
}

/// The checks of a change request: all together, as the host rolls them up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChecksSummary {
    pub state: CheckState,
}

/// A pull request, merge request or the like, as one row of a list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequest {
    pub number: u64,
    pub title: String,
    pub state: ChangeState,
    pub draft: bool,
    pub author: Option<Person>,
    /// The branch the changes are on, and the branch they go to.
    pub head_ref: String,
    pub base_ref: String,
    /// The commit at the head. A view that opens the change reads files at it.
    pub head_sha: Option<String>,
    /// The repository of the head branch when it is another one (a fork); `None` for a branch in the same
    /// repository, and also when the fork was deleted.
    pub head_repo: Option<HostedRepo>,
    pub labels: Vec<Label>,
    pub comments: u32,
    pub review: ReviewState,
    pub checks: Option<ChecksSummary>,
    pub created_at: String,
    pub updated_at: String,
    pub url: String,
}

/// The pull request of one branch, as a stack needs it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BranchPull {
    pub number: u64,
    /// `open`, `merged` or `closed`.
    pub state: String,
    pub base: String,
    pub url: String,
    #[serde(skip)]
    pub body: String,
}

/// An issue, as one row of a list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    pub number: u64,
    pub title: String,
    pub state: IssueState,
    pub author: Option<Person>,
    pub labels: Vec<Label>,
    pub assignees: Vec<Person>,
    pub comments: u32,
    pub created_at: String,
    pub updated_at: String,
    pub url: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FileStatus {
    Added,
    Removed,
    Modified,
    Renamed,
    Copied,
}

/// One file of a change request, with the host's patch (the unified diff of that file). `patch` is `None` for
/// a binary file or one the host found too large to diff.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedFile {
    pub path: String,
    /// Where a renamed or copied file came from.
    pub previous_path: Option<String>,
    pub status: FileStatus,
    pub additions: u32,
    pub deletions: u32,
    pub patch: Option<String>,
}

/// One page of a list, and where the next one starts (`None` at the end). `total` is the host's count when it
/// gives one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Page<T> {
    pub items: Vec<T>,
    pub next: Option<String>,
    pub total: Option<u32>,
}

/// What the host allows and how much is left, from the headers of its last answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimit {
    pub limit: u32,
    pub remaining: u32,
    /// Seconds since 1970 when the allowance renews.
    pub resets_at: u64,
}

impl RateLimit {
    /// Less than a tenth is left: the status bar says so (Provider Model).
    pub fn is_low(&self) -> bool {
        self.limit > 0 && self.remaining * 10 < self.limit
    }
}

/// A commit of a change request, as one row of its Commits tab.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub sha: String,
    /// The first line of the message.
    pub headline: String,
    pub author: Option<Person>,
    pub authored_at: Option<String>,
}

/// What a review came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewVerdict {
    Approved,
    ChangesRequested,
    Commented,
    Dismissed,
    Pending,
}

/// What happened to a change request or issue, apart from comments and reviews.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum EventKind {
    Closed,
    Merged,
    Reopened,
    ReadyForReview,
    ConvertedToDraft,
    Labeled,
    Unlabeled,
}

/// One entry of a conversation, in the order it happened.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum TimelineItem {
    Comment {
        author: Option<Person>,
        body: String,
        created_at: String,
    },
    Review {
        author: Option<Person>,
        verdict: ReviewVerdict,
        body: String,
        created_at: String,
    },
    Event {
        actor: Option<Person>,
        event: EventKind,
        /// A label's name, for `labeled` and `unlabeled`.
        detail: Option<String>,
        created_at: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Mergeability {
    Mergeable,
    Conflicting,
    /// The host has not worked it out yet, or it does not apply (closed, merged).
    Unknown,
}

/// An issue a change request closes when it merges.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueRef {
    pub number: u64,
    pub title: String,
    pub url: String,
}

/// A change request opened: the row, its description, who is asked to review, and the conversation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeDetail {
    pub request: ChangeRequest,
    /// Markdown, as written.
    pub body: String,
    pub mergeable: Mergeability,
    pub reviewers: Vec<Person>,
    pub assignees: Vec<Person>,
    pub milestone: Option<String>,
    pub additions: u32,
    pub deletions: u32,
    pub changed_files: u32,
    pub commits: u32,
    pub closing_issues: Vec<IssueRef>,
    pub timeline: Vec<TimelineItem>,
    /// There is more conversation than the first hundred entries.
    pub timeline_truncated: bool,
}

/// An issue opened.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueDetail {
    pub issue: Issue,
    pub body: String,
    pub milestone: Option<String>,
    pub timeline: Vec<TimelineItem>,
    pub timeline_truncated: bool,
}
