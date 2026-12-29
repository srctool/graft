// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * Graft's commands (`sprout.toml`, `contributes.commands`). Croft tells a sprout's open views which one was chosen
 * (`commands.execute`); the workbench answers for all of them, and so does the companion, for when it is the
 * only view of Graft's that is open.
 */

import type { ViewHost } from "./host.ts";
import { blameUri, fileHistoryUri, type ListName } from "./target.ts";

/** The URI to open for a command on a project's root; `null` for a command that isn't Graft's. */
export function commandUri(id: string, root: string): string | null {
  const list = Object.hasOwn(LISTS, id) ? LISTS[id] : undefined;
  return list ? `${root}?${list}=open` : null;
}

/** The commands about one file: the one selected in Croft's file tree. */
const FILE_COMMANDS = {
  "srctool.graft.blameFile": (root: string, path: string) => blameUri(root, { path }, "worktree"),
  "srctool.graft.fileHistory": (root: string, path: string) => fileHistoryUri(root, { path }),
};

/** What each command opens. Signing in is the pull requests view, which offers it while signed out. */
const LISTS: Record<string, ListName> = {
  "srctool.graft.pulls": "pulls",
  "srctool.graft.issues": "issues",
  "srctool.graft.projects": "projects",
  "srctool.graft.work": "work",
  "srctool.graft.signIn": "pulls",
  "srctool.graft.localHistory": "history",
  "srctool.graft.reflog": "reflog",
  "srctool.graft.compare": "compare",
  "srctool.graft.agents": "agents",
  "srctool.graft.ci": "pipelines",
  "srctool.graft.stacks": "stacks",
  "srctool.graft.bisect": "bisect",
  "srctool.graft.repositories": "repos",
};

export const COMMANDS = [
  ...Object.keys(LISTS),
  ...Object.keys(FILE_COMMANDS),
  "srctool.graft.clone",
  "srctool.graft.newRepository",
];

/**
 * The URI a file command opens, from the project's selection; `null` when no file of the project is selected (the
 * user is told), and `undefined` for a command that is not about a file.
 */
export async function fileCommandUri(host: ViewHost, id: string, root: string): Promise<string | null | undefined> {
  if (!Object.hasOwn(FILE_COMMANDS, id)) return undefined;
  const answer = (await host.request("projects.selection").catch(() => null)) as {
    selection?: { uris?: string[] };
  } | null;
  const base = root.endsWith("/") ? root : `${root}/`;
  const uri = answer?.selection?.uris?.find((u) => u.startsWith(base) && u.length > base.length && !u.endsWith("/"));
  if (!uri) {
    const message = "Select a file in the file tree, then choose the command again.";
    await host.request("ui.notify", { level: "info", message }).catch(() => {});
    return null;
  }
  const path = uri.slice(base.length).split("/").map(decodeURIComponent).join("/");
  return FILE_COMMANDS[id as keyof typeof FILE_COMMANDS](base, path);
}
