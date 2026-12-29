// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Graft's Git engine. Git is only ever reached through [`git::GitRunner`] (ADR-2).

pub mod agents;
pub mod bisect;
pub mod blame;
pub mod branch;
pub mod changelists;
pub mod clone;
pub mod commit;
pub mod compare;
pub mod config;
pub mod conflict;
pub mod diff;
pub mod file;
pub mod fixup;
pub mod git;
pub mod graph;
pub mod guard;
pub mod history;
pub mod ignore;
pub mod integrate;
pub mod log;
pub mod many;
pub mod oplog;
pub mod patch;
pub mod profile;
pub mod queue;
pub mod reflog;
pub mod refs;
pub mod review;
pub mod rewrite;
pub mod session;
pub mod shelf;
pub mod ssh;
pub mod stack;
pub mod stage;
pub mod stash;
pub mod status;
pub mod submodule;
pub mod sync;
pub mod text;
pub mod worktree;

/// Sandboxed git environment and repository builder for tests (Testing Strategy, Threat Model).
#[cfg(feature = "testing")]
pub mod testing;
