// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Graft's sidecar: JSON-RPC 2.0 over stdio with `Content-Length` framing, between Croft and `graft-core`.
//! The methods and events are defined by `protocol/methods.ts` and `protocol/schema/s1.json`.

mod agents;
mod bisect;
mod blame;
mod changelists;
mod clone;
mod compare;
mod config;
mod conflict;
mod contrib;
pub mod error;
mod fixups;
pub mod frame;
mod hosting;
mod ignore;
mod integrate;
mod issues;
mod mcp;
mod mcp_tools;
mod methods;
mod oplog;
mod patch;
mod pipelines;
mod profile;
mod pulls;
mod reflog;
mod refs;
mod repos;
mod rewrite;
pub mod server;
mod shelf;
mod snapshots;
mod ssh;
mod stacks;
mod stash;
mod submodules;
pub mod wire;
mod work;
mod worktrees;

pub use server::{serve, Server};

/// Every method this sidecar answers, in the order of the Sidecar Protocol note. The protocol files list the
/// same names; a test compares them.
pub const METHODS: &[&str] = &[
    "graft.open",
    "graft.close",
    "graft.activate",
    "graft.snapshot",
    "graft.status",
    "graft.diff",
    "graft.file",
    "graft.file.image",
    "graft.blame",
    "graft.fileHistory",
    "graft.stage",
    "graft.unstage",
    "graft.commit",
    "graft.guardCheck",
    "graft.fetch",
    "graft.pull",
    "graft.push",
    "graft.branches",
    "graft.clone",
    "graft.clone.cancel",
    "graft.clone.defaults",
    "graft.init",
    "graft.profile.list",
    "graft.profile.save",
    "graft.profile.delete",
    "graft.profile.apply",
    "graft.profile.pin",
    "graft.profile.dropLocal",
    "graft.ssh.keys",
    "graft.ssh.generate",
    "graft.ssh.add",
    "graft.ssh.test",
    "graft.ssh.scan",
    "graft.ssh.trust",
    "graft.worktree.details",
    "graft.worktree.add",
    "graft.worktree.move",
    "graft.worktree.lock",
    "graft.worktree.remove",
    "graft.worktree.prune",
    "graft.worktree.repair",
    "graft.agents.list",
    "graft.agents.new",
    "graft.hunk.revert",
    "graft.review.list",
    "graft.review.add",
    "graft.review.resolve",
    "graft.submodule.list",
    "graft.submodule.update",
    "graft.submodule.sync",
    "graft.submodule.add",
    "graft.submodule.remove",
    "graft.submodule.set",
    "graft.submodule.stage",
    "graft.pulls.review",
    "graft.pulls.merge",
    "graft.pulls.create",
    "graft.pulls.checkout",
    "graft.issues.create",
    "graft.issues.comment",
    "graft.issues.update",
    "graft.issues.startWork",
    "graft.work.list",
    "graft.work.notifications",
    "graft.work.markRead",
    "graft.checkout",
    "graft.shelf.list",
    "graft.shelf.files",
    "graft.shelf.shelve",
    "graft.shelf.restore",
    "graft.shelf.toBranch",
    "graft.shelf.rename",
    "graft.shelf.merge",
    "graft.shelf.delete",
    "graft.shelf.undelete",
    "graft.shelf.export",
    "graft.shelf.import",
    "graft.stash.list",
    "graft.stash.files",
    "graft.stash.push",
    "graft.stash.pushSelection",
    "graft.stash.apply",
    "graft.stash.drop",
    "graft.stash.clear",
    "graft.stash.restore",
    "graft.stash.branch",
    "graft.stash.rename",
    "graft.conflict.read",
    "graft.conflict.take",
    "graft.conflict.resolve",
    "graft.conflict.mergetool",
    "graft.rebase.plan",
    "graft.rebase.interactive",
    "graft.merge",
    "graft.rebase",
    "graft.cherryPick",
    "graft.revert",
    "graft.reset",
    "graft.reset.preview",
    "graft.operation.status",
    "graft.operation.resume",
    "graft.tags",
    "graft.branch.create",
    "graft.branch.rename",
    "graft.branch.delete",
    "graft.branch.upstream",
    "graft.branch.deleteRemote",
    "graft.tag.create",
    "graft.tag.delete",
    "graft.tag.checkout",
    "graft.tag.push",
    "graft.tag.deleteRemote",
    "graft.worktree.list",
    "graft.graph",
    "graft.graph.find",
    "graft.commit.details",
    "graft.oplog.list",
    "graft.undo",
    "graft.redo",
    "graft.ignore.preview",
    "graft.ignore.add",
    "graft.ignore.untrack",
    "graft.ignore.why",
    "graft.ignore.read",
    "graft.ignore.save",
    "graft.ignore.templates",
    "graft.ignore.template",
    "graft.clean.list",
    "graft.clean.run",
    "graft.compare",
    "graft.compare.patch",
    "graft.reflog.list",
    "graft.reflog.lost",
    "graft.reflog.rewrites",
    "graft.reflog.dismiss",
    "graft.reflog.branch",
    "graft.reflog.checkout",
    "graft.reflog.restore",
    "graft.changelists.get",
    "graft.changelists.setMode",
    "graft.changelists.create",
    "graft.changelists.edit",
    "graft.changelists.delete",
    "graft.changelists.activate",
    "graft.changelists.move",
    "graft.changelists.commit",
    "graft.history.list",
    "graft.history.files",
    "graft.history.snapshot",
    "graft.history.restore",
    "graft.discard",
    "graft.hosting.account",
    "graft.hosting.signIn",
    "graft.hosting.signOut",
    "graft.hosting.repo",
    "graft.hosting.repos",
    "graft.pulls.list",
    "graft.pulls.get",
    "graft.pulls.commits",
    "graft.pulls.files",
    "graft.pulls.checks",
    "graft.issues.list",
    "graft.issues.get",
    "graft.hosting.file",
    "graft.fixup.commits",
    "graft.fixup.commit",
    "graft.fixup.squash",
    "graft.absorb.plan",
    "graft.absorb.run",
    "graft.bisect.state",
    "graft.bisect.start",
    "graft.bisect.mark",
    "graft.bisect.reset",
    "graft.bisect.replay",
    "graft.config.list",
    "graft.config.set",
    "graft.config.unset",
    "graft.config.attributes",
    "graft.config.hooks",
    "graft.rewrite.state",
    "graft.rewrite.preview",
    "graft.rewrite.run",
    "graft.rewrite.restore",
    "graft.rewrite.forget",
    "graft.rewrite.extract",
    "graft.projects.list",
    "graft.repos.fetch",
    "graft.repos.overview",
    "graft.repos.pull",
    "graft.projects.board",
    "graft.patch.create",
    "graft.patch.preview",
    "graft.patch.apply",
    "graft.patch.fetch",
    "graft.stack.list",
    "graft.stack.new",
    "graft.stack.parent",
    "graft.stack.restack",
    "graft.stack.sync",
    "graft.stack.push",
    "graft.stack.remove",
    "graft.stack.pulls",
    "graft.stack.submit",
    "graft.pipelines.list",
    "graft.pipelines.get",
    "graft.pipelines.act",
    "graft.pipelines.inputs",
    "graft.pipelines.dispatch",
    "graft.pipelines.states",
];

/// The events it sends (notifications).
pub const EVENTS: &[&str] = &[
    "srctool.graft.snapshotChanged",
    "srctool.graft.statusChanged",
    "srctool.graft.hostingChanged",
];

/// The tools Graft adds to Croft's MCP server, as `sprout.toml` declares them (an agent sees `graft_` before each).
/// A test compares this list with the manifest and the input schemas in `protocol/mcp/`.
pub const MCP_TOOLS: &[&str] = &[
    "status",
    "diff",
    "stage",
    "commit",
    "whoami",
    "doctor",
    "guard",
    "shelf_list",
    "shelf_show",
    "shelve",
    "unshelve",
    "changelist_list",
    "changelist_new",
    "changelist_move",
    "changelist_active",
    "changelist_commit",
    "snapshot",
    "history_list",
    "history_deleted",
    "history_restore",
    "review_feedback",
    "review_resolve",
    "stack_show",
    "stack_branch",
    "stack_restack",
    "compare",
    "my_work",
];
