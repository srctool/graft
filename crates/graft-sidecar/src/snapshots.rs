// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The snapshots nobody asks for (Local History): one soon after a repository is opened, then one each
//! interval, which costs nothing when no file changed.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use graft_core::history::now;

use crate::methods::history;
use crate::server::Server;

impl Server {
    /// Turns the periodic snapshots on. Call before serving.
    pub fn set_history_interval(&self, interval: Duration) {
        *self.history_interval.lock().unwrap() = Some(interval);
    }

    pub(crate) fn history_interval(&self) -> Option<Duration> {
        *self.history_interval.lock().unwrap()
    }

    /// Runs until it is aborted. It looks more often than it snapshots, so that a repository opened between
    /// two snapshots does not wait a whole interval for its first.
    pub(crate) async fn keep_history(self: Arc<Self>, interval: Duration) {
        let mut taken: HashMap<PathBuf, Instant> = HashMap::new();
        let mut tick = tokio::time::interval(interval / 30);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            for session in self.sessions.all() {
                let root = session.root().to_path_buf();
                if taken.get(&root).is_some_and(|at| at.elapsed() < interval) {
                    continue;
                }
                taken.insert(root, Instant::now());
                let paths = session.paths().clone();
                // Behind the repository's other writes, and nobody waits for it.
                drop(session.write(move |w| {
                    let history = history(w, &paths);
                    let done = history
                        .take("changes", None)
                        .and_then(|_| history.thin(now()));
                    if let Err(error) = done {
                        eprintln!("graft-sidecar: local history: {error}");
                    }
                }));
            }
        }
    }
}
