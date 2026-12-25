// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Fetch, pull and push against a local bare remote in a sandbox: the three pull modes, the push refusal
//! paths (non-fast-forward, stale lease, `--force-if-includes`, a server hook), and git's progress output.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use graft_core::git::CancelToken;
use graft_core::sync::{
    configured_pull_mode, fetch, fetch_command, parse_progress_line, parse_rejections, pull,
    pull_command, push, push_command, FetchRequest, Progress, ProgressParser, PullMode,
    PullRequest, PushRequest, PushTarget, RejectionKind, SyncError,
};
use graft_core::testing::Sandbox;

// ------------------------------------------------------------ the world

/// A bare `origin` and two clones of it, `a` and `b`, each with the first commit.
struct World<'a> {
    sandbox: &'a Sandbox,
    origin: PathBuf,
    a: PathBuf,
    b: PathBuf,
}

impl<'a> World<'a> {
    fn new(sandbox: &'a Sandbox) -> Self {
        let work = sandbox.work_dir();
        sandbox.git(
            &work,
            &[
                "init",
                "--bare",
                "--quiet",
                "--initial-branch=main",
                "origin.git",
            ],
        );
        let origin = work.join("origin.git");
        let a = work.join("a");
        sandbox.git(&work, &["clone", "--quiet", origin.to_str().unwrap(), "a"]);
        let world = Self {
            sandbox,
            origin,
            a: a.clone(),
            b: work.join("b"),
        };
        world.commit(&a, "one.txt", "one\n", "first");
        world.git(&a, &["push", "--quiet", "-u", "origin", "main"]);
        world.git(
            &work,
            &["clone", "--quiet", world.origin.to_str().unwrap(), "b"],
        );
        world
    }

    fn git(&self, cwd: &Path, args: &[&str]) -> String {
        self.sandbox.git(cwd, args)
    }

    fn commit(&self, repo: &Path, file: &str, content: &str, message: &str) {
        std::fs::write(repo.join(file), content).unwrap();
        self.git(repo, &["add", "--", file]);
        self.git(repo, &["commit", "--quiet", "-m", message]);
    }

    fn head(&self, repo: &Path) -> String {
        self.git(repo, &["rev-parse", "HEAD"]).trim().to_owned()
    }

    fn remote_head(&self, branch: &str) -> String {
        self.git(&self.origin, &["rev-parse", branch])
            .trim()
            .to_owned()
    }

    fn log(&self, repo: &Path) -> Vec<String> {
        self.git(repo, &["log", "--format=%s"])
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

fn cancel() -> CancelToken {
    CancelToken::new()
}

fn do_pull(w: &World, repo: &Path, request: &PullRequest) -> Result<(), SyncError> {
    pull(w.sandbox.runner(), repo, request, &cancel(), None).map(|_| ())
}

fn do_push(w: &World, repo: &Path, request: &PushRequest) -> Result<(), SyncError> {
    push(w.sandbox.runner(), repo, request, &cancel(), None).map(|_| ())
}

fn do_fetch(w: &World, repo: &Path, request: &FetchRequest) -> Vec<Progress> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    fetch(
        w.sandbox.runner(),
        repo,
        request,
        &cancel(),
        Some(Arc::new(move |p| sink.lock().unwrap().push(p))),
    )
    .unwrap();
    let out = seen.lock().unwrap().clone();
    out
}

// ---------------------------------------------------------- progress

#[test]
fn progress_lines_are_read_into_phase_percent_and_counts() {
    let p = parse_progress_line("Receiving objects:  45% (45/100), 1.20 MiB | 1.00 MiB/s").unwrap();
    assert_eq!(
        (
            p.phase.as_str(),
            p.percent,
            p.done,
            p.total,
            p.remote,
            p.finished
        ),
        (
            "Receiving objects",
            Some(45),
            Some(45),
            Some(100),
            false,
            false
        )
    );
    assert_eq!(p.detail, "1.20 MiB | 1.00 MiB/s");

    let p = parse_progress_line("Resolving deltas: 100% (3/3), done.").unwrap();
    assert_eq!(
        (p.percent, p.done, p.total, p.finished),
        (Some(100), Some(3), Some(3), true)
    );

    let p = parse_progress_line("remote: Counting objects: 100% (5/5), done.").unwrap();
    assert!(p.remote && p.finished);
    assert_eq!(p.phase, "Counting objects");

    let p = parse_progress_line("remote: Enumerating objects: 12, done.").unwrap();
    assert_eq!(
        (p.percent, p.done, p.total, p.finished),
        (None, Some(12), None, true)
    );

    for other in [
        "From /tmp/origin",
        " * [new branch]      feature    -> origin/feature",
        "To /tmp/origin.git",
        " ! [rejected]        main -> main (non-fast-forward)",
        "fatal: unable to access",
        "remote: Resolving deltas is slow",
        "",
    ] {
        assert_eq!(parse_progress_line(other), None, "{other:?}");
    }
}

#[test]
fn a_progress_line_cut_between_chunks_is_read_whole_and_carriage_returns_split_updates() {
    let mut parser = ProgressParser::default();
    assert!(parser.feed(b"Receiving obj").is_empty());
    let first = parser.feed(b"ects:  10% (1/10)\rReceiving objects:  50% (5/10)\r");
    let percents: Vec<_> = first.iter().map(|p| p.percent).collect();
    assert_eq!(percents, [Some(10), Some(50)]);
    let rest = parser.feed(b"Receiving objects: 100% (10/10), done.\nFrom x\n");
    assert_eq!(rest.len(), 1);
    assert!(rest[0].finished);
}

// ------------------------------------------------------------ commands

fn args(command: &graft_core::git::GitCommand) -> Vec<String> {
    command
        .args()
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect()
}

#[test]
fn no_push_can_carry_a_plain_force() {
    let targets = [
        PushTarget::Branch(None),
        PushTarget::Branch(Some("main".into())),
        PushTarget::Tag("v1".into()),
        PushTarget::DeleteBranch("old".into()),
    ];
    for target in targets {
        for set_upstream in [false, true] {
            for force_with_lease in [false, true] {
                for follow_tags in [false, true] {
                    let request = PushRequest {
                        remote: "origin".into(),
                        target: target.clone(),
                        set_upstream,
                        force_with_lease,
                        follow_tags,
                        expected: None,
                    };
                    let a = args(&push_command(&request).unwrap());
                    assert!(
                        !a.iter()
                            .any(|x| x == "--force" || x == "-f" || x.starts_with('+')),
                        "{a:?}"
                    );
                    let has = |flag: &str| a.iter().any(|x| x == flag);
                    assert_eq!(has("--force-with-lease"), force_with_lease, "{a:?}");
                    // The lease never goes without its check.
                    assert_eq!(has("--force-if-includes"), force_with_lease, "{a:?}");
                }
            }
        }
    }
}

#[test]
fn names_that_git_would_read_as_options_or_force_markers_are_refused() {
    for bad in ["--force", "-f", "+main", "", "a\nb"] {
        let mut request = PushRequest::branch("origin");
        request.target = PushTarget::Branch(Some(bad.to_owned()));
        assert!(
            matches!(push_command(&request), Err(SyncError::InvalidName(_))),
            "{bad:?}"
        );
        assert!(matches!(
            push_command(&PushRequest::branch(bad)),
            Err(SyncError::InvalidName(_))
        ));
        assert!(matches!(
            fetch_command(&FetchRequest {
                remote: Some(bad.into()),
                submodules: false
            }),
            Err(SyncError::InvalidName(_))
        ));
        let mut pull = PullRequest::new(PullMode::Merge);
        pull.remote = Some("origin".into());
        pull.branch = Some(bad.into());
        assert!(matches!(
            pull_command(&pull),
            Err(SyncError::InvalidName(_))
        ));
    }
}

#[test]
fn the_commands_have_the_arguments_of_the_note() {
    assert_eq!(
        args(&fetch_command(&FetchRequest::default()).unwrap()),
        ["fetch", "--prune", "--progress", "--all"]
    );
    assert_eq!(
        args(
            &fetch_command(&FetchRequest {
                remote: Some("up".into()),
                submodules: true
            })
            .unwrap()
        ),
        [
            "fetch",
            "--prune",
            "--progress",
            "--recurse-submodules=on-demand",
            "up"
        ]
    );
    let mut r = PullRequest::new(PullMode::Rebase);
    r.auto_stash = true;
    assert_eq!(
        args(&pull_command(&r).unwrap()),
        ["pull", "--progress", "--rebase", "--autostash"]
    );
    assert_eq!(
        args(&pull_command(&PullRequest::new(PullMode::FastForwardOnly)).unwrap())[2],
        "--ff-only"
    );
    assert_eq!(
        args(&pull_command(&PullRequest::new(PullMode::Merge)).unwrap())[2],
        "--no-rebase"
    );
    let mut p = PushRequest::branch("origin");
    p.target = PushTarget::Tag("v1".into());
    p.set_upstream = true;
    assert_eq!(
        args(&push_command(&p).unwrap()),
        ["push", "--progress", "-u", "origin", "refs/tags/v1"]
    );
    p.target = PushTarget::DeleteBranch("old".into());
    p.set_upstream = false;
    assert_eq!(
        args(&push_command(&p).unwrap()),
        ["push", "--progress", "--delete", "origin", "old"]
    );
}

#[test]
fn rejections_are_read_from_git_s_push_output() {
    let stderr = "\
remote: error: hook said no\n\
remote: protected branch\n\
To /tmp/origin.git\n\
 ! [rejected]        main -> main (non-fast-forward)\n\
 ! [rejected]        topic -> topic (fetch first)\n\
 ! [rejected]        a -> a (stale info)\n\
 ! [rejected]        b -> b (remote ref updated since checkout)\n\
 ! [rejected]        v1 -> v1 (already exists)\n\
 ! [remote rejected] c -> c (pre-receive hook declined)\n\
 ! [rejected]        d -> d (weird)\n\
error: failed to push some refs\n";
    let kinds: Vec<_> = parse_rejections(stderr)
        .into_iter()
        .map(|r| (r.local_ref, r.kind))
        .collect();
    assert_eq!(
        kinds,
        [
            ("main".to_owned(), RejectionKind::NonFastForward),
            ("topic".to_owned(), RejectionKind::NonFastForward),
            ("a".to_owned(), RejectionKind::StaleLease),
            ("b".to_owned(), RejectionKind::RemoteUpdated),
            ("v1".to_owned(), RejectionKind::TagExists),
            ("c".to_owned(), RejectionKind::RemoteRejected),
            ("d".to_owned(), RejectionKind::Other),
        ]
    );
}

#[test]
fn credential_failures_are_told_apart() {
    for text in [
        "git@host: Permission denied (publickey).\nfatal: Could not read from remote repository.",
        "fatal: Authentication failed for 'https://host/x.git/'",
        "fatal: could not read Username for 'https://host': terminal prompts disabled",
    ] {
        let error = graft_core::git::GitError::Failed {
            args: vec![],
            code: Some(128),
            stderr: text.as_bytes().to_vec(),
        };
        assert!(
            matches!(SyncError::from_git(error), SyncError::Auth { .. }),
            "{text}"
        );
    }
}

// --------------------------------------------------------------- fetch

#[test]
fn fetch_brings_new_commits_and_branches_and_prunes_deleted_ones() {
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    w.git(&w.b, &["checkout", "--quiet", "-b", "feature"]);
    w.commit(&w.b, "f.txt", "f\n", "on feature");
    w.git(&w.b, &["push", "--quiet", "origin", "feature"]);
    w.commit(&w.b, "g.txt", "g\n", "more");

    let progress = do_fetch(&w, &w.a, &FetchRequest::default());
    assert_eq!(
        w.git(&w.a, &["rev-parse", "origin/feature"]).trim(),
        w.remote_head("feature")
    );
    // Git reports its phases on stderr, and they are read as they arrive.
    assert!(
        progress
            .iter()
            .any(|p| p.phase == "Enumerating objects" && p.finished)
            && progress
                .iter()
                .any(|p| p.phase == "Counting objects" && p.percent == Some(100) && p.finished)
            && progress.windows(2).any(|w| w[0].percent < w[1].percent),
        "{progress:#?}"
    );

    w.git(&w.b, &["push", "--quiet", "origin", "--delete", "feature"]);
    do_fetch(
        &w,
        &w.a,
        &FetchRequest {
            remote: Some("origin".into()),
            submodules: false,
        },
    );
    let refs = w.git(&w.a, &["branch", "-r"]);
    assert!(!refs.contains("origin/feature"), "{refs}");
}

#[test]
fn fetch_all_reaches_every_remote() {
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    let work = sandbox.work_dir();
    w.git(
        &work,
        &[
            "clone",
            "--quiet",
            "--bare",
            w.origin.to_str().unwrap(),
            "second.git",
        ],
    );
    let second = work.join("second.git");
    w.git(&w.a, &["remote", "add", "second", second.to_str().unwrap()]);
    w.git(&w.b, &["checkout", "--quiet", "-b", "on-second"]);
    w.commit(&w.b, "s.txt", "s\n", "second only");
    w.git(
        &w.b,
        &["push", "--quiet", second.to_str().unwrap(), "on-second"],
    );
    do_fetch(&w, &w.a, &FetchRequest::default());
    assert!(w.git(&w.a, &["branch", "-r"]).contains("second/on-second"));
}

// ---------------------------------------------------------------- pull

/// `a` has a local commit and `b` pushed another: the branches have diverged.
fn diverged(w: &World) {
    w.commit(&w.b, "b.txt", "b\n", "from b");
    w.git(&w.b, &["push", "--quiet", "origin", "main"]);
    w.commit(&w.a, "a.txt", "a\n", "from a");
    // pull needs `a` to know about the remote; `pull` itself fetches.
}

#[test]
fn a_fast_forward_pull_works_in_every_mode() {
    for mode in [PullMode::FastForwardOnly, PullMode::Rebase, PullMode::Merge] {
        let sandbox = Sandbox::new();
        let w = World::new(&sandbox);
        w.commit(&w.b, "b.txt", "b\n", "from b");
        w.git(&w.b, &["push", "--quiet", "origin", "main"]);
        do_pull(&w, &w.a, &PullRequest::new(mode)).unwrap();
        assert_eq!(w.head(&w.a), w.remote_head("main"), "{mode:?}");
    }
}

#[test]
fn ff_only_refuses_diverged_branches_and_changes_nothing() {
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    diverged(&w);
    let before = w.head(&w.a);
    let result = do_pull(&w, &w.a, &PullRequest::new(PullMode::FastForwardOnly));
    assert!(
        matches!(result, Err(SyncError::NotFastForward)),
        "{result:?}"
    );
    assert_eq!(w.head(&w.a), before);
}

#[test]
fn rebase_puts_local_commits_on_top_and_merge_makes_a_merge_commit() {
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    diverged(&w);
    do_pull(&w, &w.a, &PullRequest::new(PullMode::Rebase)).unwrap();
    assert_eq!(w.log(&w.a), ["from a", "from b", "first"]);
    assert_eq!(
        w.git(&w.a, &["rev-list", "--merges", "--count", "HEAD"])
            .trim(),
        "0"
    );

    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    diverged(&w);
    do_pull(&w, &w.a, &PullRequest::new(PullMode::Merge)).unwrap();
    assert_eq!(
        w.git(&w.a, &["rev-list", "--merges", "--count", "HEAD"])
            .trim(),
        "1"
    );
    assert!(
        w.log(&w.a).contains(&"from a".to_owned()) && w.log(&w.a).contains(&"from b".to_owned())
    );
}

#[test]
fn a_dirty_tree_stops_a_rebase_pull_unless_it_is_autostashed() {
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    diverged(&w);
    std::fs::write(w.a.join("one.txt"), "dirty\n").unwrap();
    let result = do_pull(&w, &w.a, &PullRequest::new(PullMode::Rebase));
    assert!(
        matches!(result, Err(SyncError::DirtyWorktree)),
        "{result:?}"
    );

    let mut request = PullRequest::new(PullMode::Rebase);
    request.auto_stash = true;
    do_pull(&w, &w.a, &request).unwrap();
    assert_eq!(w.log(&w.a), ["from a", "from b", "first"]);
    assert_eq!(
        std::fs::read_to_string(w.a.join("one.txt")).unwrap(),
        "dirty\n"
    );
}

#[test]
fn the_pull_mode_follows_the_git_config() {
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    let read = || configured_pull_mode(sandbox.runner(), &w.a, &cancel()).unwrap();
    assert_eq!(read(), None);
    w.git(&w.a, &["config", "pull.ff", "only"]);
    assert_eq!(read(), Some(PullMode::FastForwardOnly));
    w.git(&w.a, &["config", "pull.rebase", "true"]);
    assert_eq!(
        read(),
        Some(PullMode::Rebase),
        "pull.rebase wins over pull.ff"
    );
    w.git(&w.a, &["config", "pull.rebase", "false"]);
    assert_eq!(read(), Some(PullMode::Merge));
    w.git(&w.a, &["config", "pull.rebase", "merges"]);
    assert_eq!(read(), Some(PullMode::Rebase));
}

// ---------------------------------------------------------------- push

#[test]
fn a_first_push_sets_the_upstream_and_a_later_one_needs_nothing() {
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    w.git(&w.a, &["checkout", "--quiet", "-b", "topic"]);
    w.commit(&w.a, "t.txt", "t\n", "topic work");
    let mut request = PushRequest::branch("origin");
    request.set_upstream = true;
    request.target = PushTarget::Branch(Some("topic".into()));
    do_push(&w, &w.a, &request).unwrap();
    assert_eq!(w.remote_head("topic"), w.head(&w.a));
    assert_eq!(
        w.git(&w.a, &["config", "branch.topic.remote"]).trim(),
        "origin"
    );

    w.commit(&w.a, "t2.txt", "t2\n", "more topic");
    do_push(&w, &w.a, &PushRequest::branch("origin")).unwrap();
    assert_eq!(w.remote_head("topic"), w.head(&w.a));
}

#[test]
fn a_non_fast_forward_push_is_refused_and_says_so() {
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    diverged(&w);
    let remote_before = w.remote_head("main");
    let error = do_push(&w, &w.a, &PushRequest::branch("origin")).unwrap_err();
    let SyncError::Rejected { refs, .. } = error else {
        panic!("{error:?}");
    };
    assert_eq!(refs.len(), 1);
    assert_eq!(
        (refs[0].remote_ref.as_str(), &refs[0].kind),
        ("main", &RejectionKind::NonFastForward)
    );
    assert_eq!(w.remote_head("main"), remote_before);
}

#[test]
fn a_lease_push_is_refused_when_the_remote_moved_since_the_last_fetch() {
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    diverged(&w); // `a` has not fetched b's commit
    let remote_before = w.remote_head("main");
    let mut request = PushRequest::branch("origin");
    request.force_with_lease = true;
    let error = do_push(&w, &w.a, &request).unwrap_err();
    let SyncError::Rejected { refs, .. } = error else {
        panic!("{error:?}");
    };
    assert_eq!(refs[0].kind, RejectionKind::StaleLease, "{refs:?}");
    assert_eq!(w.remote_head("main"), remote_before);
}

#[test]
fn force_if_includes_refuses_a_fetched_commit_that_the_branch_does_not_contain() {
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    diverged(&w);
    // Fetching makes the lease match, so `--force-with-lease` alone would overwrite b's commit unseen.
    do_fetch(&w, &w.a, &FetchRequest::default());
    let remote_before = w.remote_head("main");
    let mut request = PushRequest::branch("origin");
    request.force_with_lease = true;
    let error = do_push(&w, &w.a, &request).unwrap_err();
    let SyncError::Rejected { refs, .. } = error else {
        panic!("{error:?}");
    };
    assert_eq!(refs[0].kind, RejectionKind::RemoteUpdated, "{refs:?}");
    assert_eq!(w.remote_head("main"), remote_before);
}

#[test]
fn a_lease_push_overwrites_when_the_branch_includes_what_was_fetched() {
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    diverged(&w);
    do_pull(&w, &w.a, &PullRequest::new(PullMode::Rebase)).unwrap();
    // Rewrite the tip (amend), which a plain push would refuse.
    w.git(
        &w.a,
        &["commit", "--quiet", "--amend", "-m", "from a, amended"],
    );
    let mut request = PushRequest::branch("origin");
    request.force_with_lease = true;
    do_push(&w, &w.a, &request).unwrap();
    assert_eq!(w.remote_head("main"), w.head(&w.a));
}

#[test]
fn tags_follow_tags_and_deleting_a_remote_branch() {
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    w.git(&w.a, &["tag", "-a", "-m", "release", "v1"]);
    let mut request = PushRequest::branch("origin");
    request.target = PushTarget::Tag("v1".into());
    do_push(&w, &w.a, &request).unwrap();
    assert!(w.git(&w.origin, &["tag"]).contains("v1"));
    // The same tag again is refused only when it would change.
    w.commit(&w.a, "n.txt", "n\n", "next");
    w.git(&w.a, &["tag", "-a", "-m", "annotated", "v2"]);
    w.git(&w.a, &["tag", "light"]);
    let mut request = PushRequest::branch("origin");
    request.follow_tags = true;
    do_push(&w, &w.a, &request).unwrap();
    let tags = w.git(&w.origin, &["tag"]);
    assert!(tags.contains("v2") && !tags.contains("light"), "{tags}");

    w.git(&w.a, &["checkout", "--quiet", "-b", "gone"]);
    w.git(&w.a, &["push", "--quiet", "origin", "gone"]);
    let mut request = PushRequest::branch("origin");
    request.target = PushTarget::DeleteBranch("gone".into());
    do_push(&w, &w.a, &request).unwrap();
    assert!(!w.git(&w.origin, &["branch"]).contains("gone"));
}

#[cfg(unix)]
#[test]
fn a_server_hook_refusal_keeps_the_server_s_own_words() {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    let hook = w.origin.join("hooks/pre-receive");
    std::fs::write(
        &hook,
        "#!/bin/sh\necho 'Protected branch: main requires a pull request' >&2\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    w.commit(&w.a, "x.txt", "x\n", "blocked");
    let error = do_push(&w, &w.a, &PushRequest::branch("origin")).unwrap_err();
    let SyncError::Rejected {
        refs,
        server_messages,
    } = error
    else {
        panic!("{error:?}");
    };
    assert_eq!(refs[0].kind, RejectionKind::RemoteRejected);
    assert!(
        server_messages
            .iter()
            .any(|m| m == "Protected branch: main requires a pull request"),
        "{server_messages:?}"
    );
}

#[test]
fn a_cancelled_fetch_is_not_a_failure_of_git() {
    let sandbox = Sandbox::new();
    let w = World::new(&sandbox);
    let token = CancelToken::new();
    token.cancel();
    let result = fetch(
        sandbox.runner(),
        &w.a,
        &FetchRequest::default(),
        &token,
        None,
    );
    assert!(matches!(
        result,
        Err(SyncError::Git(graft_core::git::GitError::Cancelled))
    ));
}
