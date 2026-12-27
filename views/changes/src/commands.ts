// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * Graft's commands (`sprout.toml`, `contributes.commands`). Croft tells a sprout's open views which one was chosen
 * (`commands.execute`); the changes view, which Graft's layout always has, answers for all of them.
 */

import type { ListName } from "@srctool/graft-shared";

/** What each command opens. Signing in is the pull requests view, which offers it while signed out. */
const LISTS: Record<string, ListName> = {
  "srctool.graft.pulls": "pulls",
  "srctool.graft.issues": "issues",
  "srctool.graft.work": "work",
  "srctool.graft.signIn": "pulls",
  "srctool.graft.localHistory": "history",
  "srctool.graft.reflog": "reflog",
  "srctool.graft.compare": "compare",
};

export const COMMANDS = Object.keys(LISTS);

/** The URI to open for a command on a project's root; `null` for a command that isn't Graft's. */
export function commandUri(id: string, root: string): string | null {
  const list = Object.hasOwn(LISTS, id) ? LISTS[id] : undefined;
  return list ? `${root}?${list}=open` : null;
}
