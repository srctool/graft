// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Sessions against real git: the snapshot, the write queue with real commits, reads beside a write, and the
//! refresh the host's `fs.changed` events cause (what refreshes at once, what waits 300 ms, what is ignored).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use graft_core::git::{CancelToken, GitCommand};
use graft_core::session::{
    classify_change, detect_operation, parse_git_version, Change, Event, Operation, RepoPaths,
    SessionConfig, SessionError, Sessions,
};
use graft_core::testing::{Repo, Sandbox};

/// Events collected from a session, with a way to wait for one.
#[derive(Clone, Default)]
struct Events(Arc<(Mutex<Vec<Event>>, Condvar)>);

impl Events {
    fn sink(&self) -> Arc<dyn Fn(Event) + Send + Sync> {
        let inner = Arc::clone(&self.0);
        Arc::new(move |event| {
            inner.0.lock().unwrap().push(event);
            inner.1.notify_all();
        })
    }

    fn all(&self) -> Vec<Event> {
        self.0 .0.lock().unwrap().clone()
    }

    fn clear(&self) {
        self.0 .0.lock().unwrap().clear();
    }

    /// Waits until some collected event satisfies `wanted`; panics with what arrived instead.
    fn wait_for(&self, within: Duration, wanted: impl Fn(&Event) -> bool) -> Event {
        let deadline = Instant::now() + within;
        let mut events = self.0 .0.lock().unwrap();
        loop {
            if let Some(found) = events.iter().find(|e| wanted(e)) {
                return found.clone();
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                panic!("no such event within {within:?}; got {events:#?}");
            }
            events = self.0 .1.wait_timeout(events, left).unwrap().0;
        }
    }
}

fn quick() -> SessionConfig {
    SessionConfig {
        status_debounce: Duration::from_millis(80),
        status_max_wait: Duration::from_millis(400),
    }
}

fn open(
    sandbox: &Sandbox,
    repo: &Repo,
    config: SessionConfig,
) -> (Sessions, Events, Arc<graft_core::session::Session>) {
    let events = Events::default();
    let sessions = Sessions::new(sandbox.runner().clone(), events.sink(), config);
    let session = sessions
        .open(repo.path())
        .unwrap()
        .session
        .expect("a repository");
    (sessions, events, session)
}

fn is_status(e: &Event) -> bool {
    matches!(e, Event::StatusChanged { .. })
}

fn is_snapshot(e: &Event) -> bool {
    matches!(e, Event::SnapshotChanged { .. })
}

fn git_dir(repo: &Repo) -> PathBuf {
    repo.path().join(".git")
}

// ----------------------------------------------------------- pure pieces

fn paths() -> RepoPaths {
    RepoPaths {
        top_level: PathBuf::from("/w/repo"),
        git_dir: PathBuf::from("/w/repo/.git/worktrees/wt"),
        common_dir: PathBuf::from("/w/repo/.git"),
    }
}

#[test]
fn changed_paths_are_sorted_the_way_the_architecture_note_says() {
    let plain = RepoPaths {
        top_level: PathBuf::from("/w/repo"),
        git_dir: PathBuf::from("/w/repo/.git"),
        common_dir: PathBuf::from("/w/repo/.git"),
    };
    let class = |p: &str| classify_change(Path::new(p), &plain);
    for refs in [
        "/w/repo/.git/HEAD",
        "/w/repo/.git/refs/heads/main",
        "/w/repo/.git/refs/remotes/origin/x",
        "/w/repo/.git/packed-refs",
    ] {
        assert_eq!(class(refs), Change::Refs, "{refs}");
    }
    for op in [
        "/w/repo/.git/MERGE_HEAD",
        "/w/repo/.git/CHERRY_PICK_HEAD",
        "/w/repo/.git/REVERT_HEAD",
        "/w/repo/.git/rebase-merge/git-rebase-todo",
        "/w/repo/.git/rebase-apply",
        "/w/repo/.git/BISECT_LOG",
    ] {
        assert_eq!(class(op), Change::Operation, "{op}");
    }
    for status in [
        "/w/repo/.git/index",
        "/w/repo/src/main.rs",
        "src/main.rs",
        "/w/repo/new.txt",
    ] {
        assert_eq!(class(status), Change::Status, "{status}");
    }
    for ignored in [
        "/w/repo/.git/objects/ab/cdef",
        "/w/repo/.git/index.lock",
        "/w/repo/.git/logs/HEAD",
        "/w/repo/.git/FETCH_HEAD",
        "/w/repo/.git/ORIG_HEAD",
        "/w/repo/.git/modules/sub/HEAD",
        "/w/repo/.git/gc.log",
        "/w/repo/sub/.git/index",
        "/w/repo/sub/.git",
        "/elsewhere/file.txt",
        "/w/repo",
    ] {
        assert_eq!(class(ignored), Change::Ignore, "{ignored}");
    }
}

#[test]
fn a_linked_worktree_reads_its_head_and_index_from_its_own_git_dir_and_refs_from_the_common_one() {
    let class = |p: &str| classify_change(Path::new(p), &paths());
    assert_eq!(class("/w/repo/.git/worktrees/wt/HEAD"), Change::Refs);
    assert_eq!(class("/w/repo/.git/worktrees/wt/index"), Change::Status);
    assert_eq!(
        class("/w/repo/.git/worktrees/wt/MERGE_HEAD"),
        Change::Operation
    );
    assert_eq!(class("/w/repo/.git/refs/heads/main"), Change::Refs);
    assert_eq!(class("/w/repo/.git/packed-refs"), Change::Refs);
    assert_eq!(class("/w/repo/.git/objects/xx"), Change::Ignore);
}

#[test]
fn git_versions_are_read_and_old_ones_are_refused() {
    assert_eq!(
        parse_git_version("git version 2.54.0 (Apple Git-160)\n"),
        Some((2, 54))
    );
    assert_eq!(parse_git_version("git version 2.38.0"), Some((2, 38)));
    assert_eq!(
        parse_git_version("git version 2.43.0.windows.1"),
        Some((2, 43))
    );
    assert_eq!(parse_git_version("hello"), None);
}

// A fake `git` that prints an old version is refused before anything else runs.
#[cfg(unix)]
#[test]
fn an_old_git_is_refused_before_anything_else_runs() {
    {
        let sandbox = Sandbox::new();
        let dir = sandbox.work_dir();
        use std::os::unix::fs::PermissionsExt;
        let fake = dir.join("fake-git");
        std::fs::write(&fake, "#!/bin/sh\necho 'git version 2.30.1'\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let sessions = Sessions::new(
            graft_core::git::GitRunner::new(&fake),
            Events::default().sink(),
            SessionConfig::default(),
        );
        let result = sessions.open(&dir);
        assert!(
            matches!(result, Err(SessionError::GitTooOld { .. })),
            "{:?}",
            result.map(|_| ())
        );
    }
}

// ----------------------------------------------------------------- open

#[test]
fn a_folder_that_is_not_a_repository_has_no_session() {
    let sandbox = Sandbox::new();
    let dir = sandbox.work_dir().join("plain");
    std::fs::create_dir_all(&dir).unwrap();
    let sessions = Sessions::new(sandbox.runner().clone(), Events::default().sink(), quick());
    let opened = sessions.open(&dir).unwrap();
    assert!(opened.session.is_none());
    assert!(opened.git_version.starts_with("git version"));
}

#[test]
fn opening_gives_the_snapshot_and_opening_again_gives_the_same_session() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("open");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    std::fs::write(repo.path().join("dirty.txt"), "x\n").unwrap();
    let (sessions, events, session) = open(&sandbox, &repo, quick());
    let snapshot = session.snapshot();
    assert_eq!(
        snapshot.head.as_deref(),
        Some(repo.git(&["rev-parse", "HEAD"]).trim())
    );
    assert_eq!(snapshot.branch.as_deref(), Some("main"));
    assert_eq!(
        (snapshot.upstream.clone(), snapshot.ahead, snapshot.behind),
        (None, 0, 0)
    );
    assert_eq!(snapshot.operation, None);
    assert_eq!((snapshot.refs_version, snapshot.status_version), (1, 1));
    assert!(
        events.all().is_empty(),
        "opening reports nothing, the caller has the snapshot"
    );

    let again = sessions.open(repo.path()).unwrap().session.unwrap();
    assert!(Arc::ptr_eq(&session, &again));
    sessions.close(repo.path());
    assert!(sessions.get(repo.path()).is_none());
}

#[test]
fn an_empty_repository_opens_with_no_head() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("unborn");
    let (_s, _e, session) = open(&sandbox, &repo, quick());
    let snapshot = session.snapshot();
    assert_eq!(
        (snapshot.head, snapshot.branch.as_deref()),
        (None, Some("main"))
    );
}

// --------------------------------------------------------- write queue

#[test]
fn many_commits_from_many_threads_all_succeed_because_they_run_one_at_a_time() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("writes");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    let (_s, events, session) = open(&sandbox, &repo, quick());
    let before = session.snapshot().refs_version;

    let threads: Vec<_> = (0..4)
        .map(|t| {
            let session = Arc::clone(&session);
            std::thread::spawn(move || {
                for i in 0..5 {
                    let message = format!("commit {t}-{i}");
                    session
                        .write(move |w| {
                            w.run(&GitCommand::write([
                                "commit",
                                "--quiet",
                                "--allow-empty",
                                "-m",
                                &message,
                            ]))
                        })
                        .wait()
                        .unwrap()
                        .unwrap();
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!(repo.git(&["rev-list", "--count", "HEAD"]).trim(), "21");
    // The snapshot follows the writes: the head is the newest commit.
    let snapshot = session.snapshot();
    assert_eq!(
        snapshot.head.as_deref(),
        Some(repo.git(&["rev-parse", "HEAD"]).trim())
    );
    assert!(snapshot.refs_version > before);
    assert!(events.all().iter().any(is_snapshot));
}

#[test]
fn two_writes_from_one_thread_run_in_order_and_each_refreshes_before_it_reports() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("order");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    let (_s, _e, session) = open(&sandbox, &repo, quick());
    let commit = |m: &'static str| {
        session.write(move |w| {
            w.run(&GitCommand::write([
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                m,
            ]))
        })
    };
    let (first, second) = (commit("first"), commit("second"));
    first.wait().unwrap().unwrap();
    second.wait().unwrap().unwrap();
    assert_eq!(repo.git(&["log", "-2", "--format=%s"]), "second\nfirst\n");
    assert_eq!(
        session.snapshot().head.as_deref(),
        Some(repo.git(&["rev-parse", "HEAD"]).trim())
    );
}

#[test]
fn reads_run_beside_a_write_and_a_write_command_is_not_a_read() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("reads");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    let (_s, _e, session) = open(&sandbox, &repo, quick());
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let write = session.write(move |_| {
        started_tx.send(()).unwrap();
        release_rx.recv().unwrap();
    });
    started_rx.recv().unwrap();
    let out = session
        .read(&GitCommand::read(["log", "-1", "--format=%s"]))
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "init\n");
    assert!(matches!(
        session.read(&GitCommand::write(["commit", "--allow-empty", "-m", "x"])),
        Err(SessionError::NotARead)
    ));
    release_tx.send(()).unwrap();
    write.wait().unwrap();
}

// -------------------------------------------------------------- refresh

#[test]
fn a_working_tree_change_is_read_after_a_quiet_moment_and_once() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("status");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    let (_s, events, session) = open(&sandbox, &repo, quick());
    let before = session.snapshot().status_version;

    // Ten quick reports of one change make one status read.
    std::fs::write(repo.path().join("new.txt"), "n\n").unwrap();
    for _ in 0..10 {
        session.on_fs_changed(&[repo.path().join("new.txt")]);
    }
    let event = events.wait_for(Duration::from_secs(5), is_status);
    assert!(
        matches!(event, Event::StatusChanged { status_version, .. } if status_version == before + 1)
    );
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(events.all().iter().filter(|e| is_status(e)).count(), 1);
    assert_eq!(session.snapshot().status_version, before + 1);

    // A change that leaves the list as it was reports nothing: the file is ignored by git.
    events.clear();
    std::fs::write(repo.path().join(".gitignore"), "ignored.log\n").unwrap();
    session.on_fs_changed(&[repo.path().join(".gitignore")]);
    events.wait_for(Duration::from_secs(5), is_status);
    events.clear();
    std::fs::write(repo.path().join("ignored.log"), "x\n").unwrap();
    session.on_fs_changed(&[repo.path().join("ignored.log")]);
    std::thread::sleep(Duration::from_millis(400));
    assert!(events.all().is_empty(), "{:?}", events.all());
}

#[test]
fn a_ref_change_is_read_at_once_not_after_the_quiet_moment() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("refs");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    // A quiet moment of ten seconds: an event within two seconds was not debounced.
    let slow = SessionConfig {
        status_debounce: Duration::from_secs(10),
        status_max_wait: Duration::from_secs(20),
    };
    let (_s, events, session) = open(&sandbox, &repo, slow);
    let before = session.snapshot().refs_version;
    repo.git(&["branch", "topic"]);
    let at = Instant::now();
    session.on_fs_changed(&[git_dir(&repo).join("refs/heads/topic")]);
    let event = events.wait_for(Duration::from_secs(5), is_snapshot);
    assert!(at.elapsed() < Duration::from_secs(2), "{:?}", at.elapsed());
    let Event::SnapshotChanged { snapshot, .. } = event else {
        unreachable!()
    };
    assert_eq!(snapshot.refs_version, before + 1);
    assert_eq!(snapshot.branch.as_deref(), Some("main"));

    // Switching branches changes HEAD.
    events.clear();
    repo.git(&["switch", "--quiet", "topic"]);
    session.on_fs_changed(&[git_dir(&repo).join("HEAD")]);
    let event = events.wait_for(Duration::from_secs(5), is_snapshot);
    let Event::SnapshotChanged { snapshot, .. } = event else {
        unreachable!()
    };
    assert_eq!(snapshot.branch.as_deref(), Some("topic"));
}

#[test]
fn ahead_and_behind_follow_a_new_commit() {
    let sandbox = Sandbox::new();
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
    let repo = sandbox.repo("tracking");
    repo.git(&[
        "remote",
        "add",
        "origin",
        work.join("origin.git").to_str().unwrap(),
    ]);
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    repo.git(&["push", "--quiet", "-u", "origin", "main"]);
    let (_s, events, session) = open(&sandbox, &repo, quick());
    assert_eq!(session.snapshot().upstream.as_deref(), Some("origin/main"));
    repo.commit("local", |t| t.file("b.txt", "b\n"));
    session.on_fs_changed(&[git_dir(&repo).join("refs/heads/main")]);
    let event = events.wait_for(Duration::from_secs(5), is_snapshot);
    let Event::SnapshotChanged { snapshot, .. } = event else {
        unreachable!()
    };
    assert_eq!((snapshot.ahead, snapshot.behind), (1, 0));
}

#[test]
fn an_operation_that_stops_shows_up_and_goes_away() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("operation");
    repo.commit("init", |t| t.file("a.txt", "base\n"));
    repo.git(&["checkout", "--quiet", "-b", "other"]);
    repo.commit("other", |t| t.file("a.txt", "other\n"));
    repo.git(&["checkout", "--quiet", "main"]);
    repo.commit("main", |t| t.file("a.txt", "main\n"));
    let (_s, events, session) = open(&sandbox, &repo, quick());
    assert_eq!(session.snapshot().operation, None);

    // The merge conflicts and stops; git exits 1, which the sandbox helper reports as a panic, so run it raw.
    let _ = sandbox.runner().run(
        &GitCommand::write(["merge", "other"]),
        repo.path(),
        &CancelToken::new(),
    );
    assert_eq!(detect_operation(&git_dir(&repo)), Some(Operation::Merge));
    session.on_fs_changed(&[git_dir(&repo).join("MERGE_HEAD")]);
    let event = events.wait_for(
        Duration::from_secs(5),
        |e| matches!(e, Event::SnapshotChanged { snapshot: s, .. } if s.operation.is_some()),
    );
    let Event::SnapshotChanged { snapshot, .. } = event else {
        unreachable!()
    };
    assert_eq!(snapshot.operation, Some(Operation::Merge));

    events.clear();
    repo.git(&["merge", "--abort"]);
    session.on_fs_changed(&[git_dir(&repo).join("MERGE_HEAD")]);
    events.wait_for(
        Duration::from_secs(5),
        |e| matches!(e, Event::SnapshotChanged { snapshot: s, .. } if s.operation.is_none()),
    );
}

#[test]
fn noise_inside_git_is_ignored_and_showing_the_view_again_reads_everything() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("noise");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    let (_s, events, session) = open(&sandbox, &repo, quick());
    session.on_fs_changed(&[
        git_dir(&repo).join("objects/ab/cdef"),
        git_dir(&repo).join("index.lock"),
        git_dir(&repo).join("logs/HEAD"),
        git_dir(&repo).join("FETCH_HEAD"),
    ]);
    std::thread::sleep(Duration::from_millis(300));
    assert!(events.all().is_empty());

    // Something changed while nobody was listening; showing the view finds it.
    std::fs::write(repo.path().join("late.txt"), "l\n").unwrap();
    repo.git(&["branch", "late"]);
    session.on_shown();
    events.wait_for(Duration::from_secs(5), is_status);
    events.wait_for(Duration::from_secs(5), is_snapshot);
}

#[test]
fn a_closed_session_stops_reporting() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("closed");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    let (sessions, events, session) = open(&sandbox, &repo, quick());
    sessions.close(repo.path());
    std::fs::write(repo.path().join("x.txt"), "x\n").unwrap();
    session.on_fs_changed(&[repo.path().join("x.txt")]);
    std::thread::sleep(Duration::from_millis(300));
    assert!(events.all().is_empty());
    // And its queue refuses new work.
    assert!(session.write(|_| 1).wait().is_err());
}

#[test]
fn a_linked_worktree_is_a_session_of_its_own() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("main-wt");
    repo.commit("init", |t| t.file("a.txt", "a\n"));
    let linked = sandbox.work_dir().join("linked-wt");
    repo.git(&[
        "worktree",
        "add",
        "--quiet",
        "-b",
        "wt-branch",
        linked.to_str().unwrap(),
    ]);
    let events = Events::default();
    let sessions = Sessions::new(sandbox.runner().clone(), events.sink(), quick());
    let main = sessions.open(repo.path()).unwrap().session.unwrap();
    let side = sessions.open(&linked).unwrap().session.unwrap();
    assert!(!Arc::ptr_eq(&main, &side));
    assert_eq!(main.snapshot().branch.as_deref(), Some("main"));
    assert_eq!(side.snapshot().branch.as_deref(), Some("wt-branch"));
    // A commit in the linked worktree moves its HEAD through the common refs; its session sees it.
    sandbox.git(
        &linked,
        &["commit", "--quiet", "--allow-empty", "-m", "in linked"],
    );
    side.on_fs_changed(&[side.paths().common_dir.join("refs/heads/wt-branch")]);
    events.wait_for(
        Duration::from_secs(5),
        |e| matches!(e, Event::SnapshotChanged { snapshot: s, .. } if s.branch.as_deref() == Some("wt-branch")),
    );
}

#[test]
fn a_branch_rewritten_or_deleted_outside_graft_is_reported_until_it_is_back() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("rewrite");
    repo.commit("one", |t| t.file("a.txt", "1\n"));
    repo.commit("two", |t| t.file("a.txt", "2\n"));
    let two = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
    repo.git(&["switch", "-q", "-c", "side"]);
    repo.commit("only on side", |t| t.file("b.txt", "1\n"));
    let side = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
    repo.git(&["switch", "-q", "main"]);
    repo.git(&["branch", "merged", &two]);
    let (_sessions, _events, session) = open(&sandbox, &repo, quick());
    assert_eq!(session.rewrites(), []);

    // A new commit is not a rewrite, and neither is deleting a branch whose commits another one holds.
    repo.commit("three", |t| t.file("a.txt", "3\n"));
    repo.git(&["branch", "-q", "-D", "merged"]);
    session.refresh().unwrap();
    assert_eq!(session.rewrites(), []);
    let three = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();

    repo.git(&["reset", "-q", "--hard", "HEAD~2"]);
    repo.git(&["branch", "-q", "-D", "side"]);
    session.refresh().unwrap();
    let found = session.rewrites();
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(
        (found[0].branch.as_str(), &found[0].was, found[0].dropped),
        ("main", &three, 2)
    );
    assert!(found[0].now.is_some());
    assert_eq!(
        (found[1].branch.as_str(), &found[1].was, &found[1].now),
        ("side", &side, &None)
    );
    // Its own commit, and the one `main` no longer holds either.
    assert_eq!(found[1].dropped, 2);

    session.dismiss_rewrite("side");
    repo.git(&["reset", "-q", "--hard", &three]);
    session.refresh().unwrap();
    assert_eq!(session.rewrites(), []);

    // What Graft's own job moves is not reported.
    let cwd = repo.path().to_path_buf();
    session
        .write(move |w| {
            assert_eq!(w.cwd().canonicalize().unwrap(), cwd.canonicalize().unwrap());
            w.run(&GitCommand::write(["reset", "-q", "--hard", "HEAD~1"]))
                .unwrap();
        })
        .wait()
        .unwrap();
    assert_eq!(session.rewrites(), []);
}
