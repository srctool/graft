// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

use std::time::Duration;

use graft_core::git::GitRunner;
use graft_core::session::SessionConfig;
use graft_sidecar::{serve, Server};
use tokio::io::BufReader;

#[tokio::main]
async fn main() {
    let server = Server::new(GitRunner::new("git"), SessionConfig::default());
    server.keep_profiles_at_home();
    server.set_history_interval(Duration::from_secs(5 * 60));
    let input = BufReader::new(tokio::io::stdin());
    if let Err(error) = serve(server, input, tokio::io::stdout()).await {
        // stderr goes to the host's log for this sprout; nothing in the message is user data.
        eprintln!("graft-sidecar: {error}");
        std::process::exit(1);
    }
}
