// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The write queue of one repository (ADR-3): git serializes on `index.lock`, so parallel writes fail at
//! random. Mutating work runs **one job at a time, in the order it was submitted**, on a worker thread; reads
//! run in parallel on the caller's thread, at most [`MAX_READS`] at once.
//!
//! A job that has not started yet is skipped when its [`CancelToken`] is set; one that panics leaves the queue
//! working and reports [`QueueError::Panicked`].

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle, ThreadId};

use crate::git::CancelToken;

/// Reads that may run at the same time on one repository.
pub const MAX_READS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum QueueError {
    /// The job's token was set before it started.
    #[error("the operation was cancelled before it started")]
    Cancelled,
    /// The job panicked.
    #[error("the operation panicked")]
    Panicked,
    /// The queue was closed before the job ran.
    #[error("the repository session was closed")]
    Closed,
}

type Job = Box<dyn FnOnce() + Send>;

/// A job's result, once it has run.
pub struct Pending<T> {
    result: Receiver<Result<T, QueueError>>,
}

impl<T> Pending<T> {
    /// Waits for the job.
    pub fn wait(self) -> Result<T, QueueError> {
        self.result.recv().unwrap_or(Err(QueueError::Closed))
    }
}

struct Semaphore {
    free: Mutex<usize>,
    changed: Condvar,
}

struct Permit(Arc<Semaphore>);

impl Drop for Permit {
    fn drop(&mut self) {
        *self.0.free.lock().unwrap() += 1;
        self.0.changed.notify_one();
    }
}

fn acquire(semaphore: &Arc<Semaphore>) -> Permit {
    let mut free = semaphore.free.lock().unwrap();
    while *free == 0 {
        free = semaphore.changed.wait(free).unwrap();
    }
    *free -= 1;
    Permit(Arc::clone(semaphore))
}

/// One repository's queue: a writer thread and a limit on parallel reads.
pub struct RepoQueue {
    jobs: Mutex<Option<Sender<Job>>>,
    worker: Mutex<Option<(JoinHandle<()>, ThreadId)>>,
    reads: Arc<Semaphore>,
}

impl RepoQueue {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel::<Job>();
        let worker = thread::Builder::new()
            .name("graft-write-queue".to_owned())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    job();
                }
            })
            .expect("a thread for the write queue");
        let id = worker.thread().id();
        Self {
            jobs: Mutex::new(Some(tx)),
            worker: Mutex::new(Some((worker, id))),
            reads: Arc::new(Semaphore {
                free: Mutex::new(MAX_READS),
                changed: Condvar::new(),
            }),
        }
    }

    /// Queues a mutating job. It runs after every job submitted before it has finished.
    pub fn submit<T: Send + 'static>(
        &self,
        cancel: &CancelToken,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> Pending<T> {
        let (tx, rx) = mpsc::channel();
        let cancel = cancel.clone();
        let wrapped: Job = Box::new(move || {
            let result = if cancel.is_cancelled() {
                Err(QueueError::Cancelled)
            } else {
                catch_unwind(AssertUnwindSafe(job)).map_err(|_| QueueError::Panicked)
            };
            let _ = tx.send(result);
        });
        let sent = self
            .jobs
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|jobs| jobs.send(wrapped).is_ok());
        if !sent {
            // The sender is gone: `rx` reports it as closed.
            return Pending {
                result: mpsc::channel().1,
            };
        }
        Pending { result: rx }
    }

    /// Runs a read on this thread once one of the [`MAX_READS`] places is free.
    pub fn read<T>(&self, job: impl FnOnce() -> T) -> T {
        let _permit = acquire(&self.reads);
        job()
    }

    /// Stops accepting jobs, lets the queued ones finish and joins the worker.
    pub fn close(&self) {
        self.jobs.lock().unwrap().take();
        if let Some((handle, id)) = self.worker.lock().unwrap().take() {
            // A job that drops the last reference to its own queue must not wait for itself.
            if thread::current().id() != id {
                let _ = handle.join();
            }
        }
    }
}

impl Default for RepoQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for RepoQueue {
    fn drop(&mut self) {
        self.close();
    }
}
