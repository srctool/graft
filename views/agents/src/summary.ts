// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The words for an agent's work, shared by the page and the left panel. */

import type { AgentWorktree } from "@srctool/graft-protocol";

/** Seconds since a changed file was written under which the agent counts as at work. */
export const ACTIVE_SECONDS = 60;

export const agentName = (agent: AgentWorktree): string =>
  agent.branch ?? agent.path.split(/[/\\]/).filter(Boolean).pop() ?? agent.path;

export const isActive = (agent: AgentWorktree, now: number): boolean =>
  agent.changedAt !== null && now / 1000 - agent.changedAt < ACTIVE_SECONDS;

export const overlapping = (agent: AgentWorktree): number => agent.files.filter((f) => f.overlaps).length;

export function workOf(agent: AgentWorktree): string {
  const added = agent.files.reduce((n, f) => n + (f.additions ?? 0), 0);
  const removed = agent.files.reduce((n, f) => n + (f.deletions ?? 0), 0);
  const files = `${agent.files.length} ${agent.files.length === 1 ? "file" : "files"}`;
  const commits = `${agent.commits} ${agent.commits === 1 ? "commit" : "commits"}`;
  return `${commits} · ${files} · +${added} −${removed}`;
}
