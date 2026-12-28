// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The command the user pastes into a terminal to start an agent in a worktree. Graft does not run it: a path and a
 * prompt are quoted so a shell reads them as words and nothing else.
 */

export type Launcher = "claude" | "cursor";
export type Shell = "posix" | "powershell";

export const LAUNCHERS: ReadonlyArray<[Launcher, string]> = [
  ["claude", "Claude Code"],
  ["cursor", "Cursor"],
];

export function quote(text: string, shell: Shell): string {
  return `'${text.replaceAll("'", shell === "posix" ? "'\\''" : "''")}'`;
}

export function launchCommand(launcher: Launcher, path: string, prompt: string, shell: Shell): string {
  const at = quote(path, shell);
  if (launcher === "cursor") return `cursor ${at}`;
  const enter = shell === "posix" ? `cd ${at} &&` : `Set-Location -LiteralPath ${at};`;
  const task = prompt.trim();
  return task ? `${enter} claude ${quote(task, shell)}` : `${enter} claude`;
}

/** `agent/<a few words of the task>`, or nothing while there is no word in it. */
export function branchFor(task: string): string {
  const slug = task
    .toLowerCase()
    .split(/[^a-z0-9]+/)
    .filter(Boolean)
    .slice(0, 5)
    .join("-")
    .slice(0, 40)
    .replace(/-+$/, "");
  return slug ? `agent/${slug}` : "";
}

/** `file://` for a folder of this computer, as `projects.open` takes it. */
export function folderUri(path: string): string {
  const parts = path.split(/[/\\]/).map(encodeURIComponent).join("/");
  return `file://${parts.startsWith("/") ? "" : "/"}${parts}`;
}
