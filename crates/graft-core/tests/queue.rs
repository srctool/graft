// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The write queue (ADR-3): one mutation at a time, in order; reads in parallel, four at most.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use graft_core::git::CancelToken;
use graft_core::queue::{QueueError, RepoQueue, MAX_READS};

#[test]
fn jobs_run_one_at_a_time_in_the_order_they_were_submitted() {
    let queue = RepoQueue::new();
    let log = Arc::new(Mutex::new(Vec::new()));
    let running = Arc::new(AtomicUsize::new(0));
    let cancel = CancelToken::new();
    let mut pending = Vec::new();
    for i in 0..8 {
        let (log, running) = (Arc::clone(&log), Arc::clone(&running));
        pending.push(queue.submit(&cancel, move || {
            assert_eq!(
                running.fetch_add(1, Ordering::SeqCst),
                0,
                "two writes at once"
            );
            log.lock().unwrap().push(format!("start {i}"));
            thread::sleep(Duration::from_millis(15));
            log.lock().unwrap().push(format!("end {i}"));
            running.fetch_sub(1, Ordering::SeqCst);
            i
        }));
    }
    let results: Vec<_> = pending.into_iter().map(|p| p.wait().unwrap()).collect();
    assert_eq!(results, (0..8).collect::<Vec<_>>());
    let want: Vec<String> = (0..8)
        .flat_map(|i| [format!("start {i}"), format!("end {i}")])
        .collect();
    assert_eq!(*log.lock().unwrap(), want);
}

#[test]
fn jobs_from_many_threads_never_overlap() {
    let queue = Arc::new(RepoQueue::new());
    let running = Arc::new(AtomicUsize::new(0));
    let done = Arc::new(AtomicUsize::new(0));
    let threads: Vec<_> = (0..6)
        .map(|_| {
            let (queue, running, done) =
                (Arc::clone(&queue), Arc::clone(&running), Arc::clone(&done));
            thread::spawn(move || {
                for _ in 0..5 {
                    let (running, done) = (Arc::clone(&running), Arc::clone(&done));
                    queue
                        .submit(&CancelToken::new(), move || {
                            assert_eq!(running.fetch_add(1, Ordering::SeqCst), 0);
                            thread::sleep(Duration::from_millis(2));
                            running.fetch_sub(1, Ordering::SeqCst);
                            done.fetch_add(1, Ordering::SeqCst);
                        })
                        .wait()
                        .unwrap();
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!(done.load(Ordering::SeqCst), 30);
}

#[test]
fn reads_run_in_parallel_up_to_four_and_not_more() {
    let queue = Arc::new(RepoQueue::new());
    let now = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let threads: Vec<_> = (0..12)
        .map(|_| {
            let (queue, now, peak) = (Arc::clone(&queue), Arc::clone(&now), Arc::clone(&peak));
            thread::spawn(move || {
                queue.read(|| {
                    let n = now.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(n, Ordering::SeqCst);
                    thread::sleep(Duration::from_millis(40));
                    now.fetch_sub(1, Ordering::SeqCst);
                });
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!(peak.load(Ordering::SeqCst), MAX_READS);
}

#[test]
fn a_read_is_not_held_up_by_a_write_in_progress() {
    let queue = Arc::new(RepoQueue::new());
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let write = queue.submit(&CancelToken::new(), move || {
        started_tx.send(()).unwrap();
        release_rx.recv().unwrap();
    });
    started_rx.recv().unwrap();
    // The write is running and waits for us; the read completes meanwhile.
    assert_eq!(queue.read(|| 42), 42);
    release_tx.send(()).unwrap();
    write.wait().unwrap();
}

#[test]
fn a_job_cancelled_before_it_starts_is_skipped_and_the_ones_after_it_still_run() {
    let queue = RepoQueue::new();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let (started_tx, started_rx) = mpsc::channel();
    let first = queue.submit(&CancelToken::new(), move || {
        started_tx.send(()).unwrap();
        release_rx.recv().unwrap();
        1
    });
    started_rx.recv().unwrap();
    let cancel = CancelToken::new();
    let ran = Arc::new(AtomicUsize::new(0));
    let flag = Arc::clone(&ran);
    let skipped = queue.submit(&cancel, move || {
        flag.fetch_add(1, Ordering::SeqCst);
    });
    let after = queue.submit(&CancelToken::new(), || 3);
    cancel.cancel();
    release_tx.send(()).unwrap();
    assert_eq!(first.wait().unwrap(), 1);
    assert_eq!(skipped.wait(), Err(QueueError::Cancelled));
    assert_eq!(after.wait().unwrap(), 3);
    assert_eq!(ran.load(Ordering::SeqCst), 0);
}

#[test]
fn a_panicking_job_is_reported_and_the_queue_keeps_working() {
    let queue = RepoQueue::new();
    let bad = queue.submit(&CancelToken::new(), || -> u8 { panic!("a job fails") });
    assert_eq!(bad.wait(), Err(QueueError::Panicked));
    assert_eq!(queue.submit(&CancelToken::new(), || 7).wait().unwrap(), 7);
}

#[test]
fn a_closed_queue_runs_what_was_queued_and_refuses_the_rest() {
    let queue = RepoQueue::new();
    let queued = queue.submit(&CancelToken::new(), || {
        thread::sleep(Duration::from_millis(30));
        5
    });
    queue.close();
    assert_eq!(queued.wait().unwrap(), 5);
    assert_eq!(
        queue.submit(&CancelToken::new(), || 6).wait(),
        Err(QueueError::Closed)
    );
}
