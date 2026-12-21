// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Graft's sidecar: JSON-RPC 2.0 over stdio with `Content-Length` framing, between Croft and `graft-core`.
//! The methods and events are defined by `protocol/methods.ts` and `protocol/schema/s1.json`.

mod contrib;
pub mod error;
pub mod frame;
mod methods;
pub mod server;
pub mod wire;

pub use server::{serve, Server};

/// Every method this sidecar answers, in the order of the Sidecar Protocol note. The protocol files list the
/// same names; a test compares them.
pub const METHODS: &[&str] = &[
    "graft.open",
    "graft.close",
    "graft.snapshot",
    "graft.status",
    "graft.diff",
    "graft.stage",
    "graft.unstage",
    "graft.commit",
    "graft.guardCheck",
    "graft.fetch",
    "graft.pull",
    "graft.push",
    "graft.branches",
    "graft.checkout",
    "graft.graph",
    "graft.commit.details",
];

/// The events it sends (notifications).
pub const EVENTS: &[&str] = &[
    "srctool.graft.snapshotChanged",
    "srctool.graft.statusChanged",
];
