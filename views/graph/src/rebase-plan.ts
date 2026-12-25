// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The list of an interactive rebase: its order, what happens to each commit and the messages written for it. */

import type { RebaseAction, RebaseCommit, RebaseStep } from "@srctool/graft-protocol";

export const ACTIONS: [RebaseAction, string][] = [
  ["pick", "Pick: keep it"],
  ["reword", "Reword: new message"],
  ["edit", "Edit: stop here"],
  ["squash", "Squash: join the one above"],
  ["fixup", "Fixup: join, drop its message"],
  ["drop", "Drop: leave it out"],
];

export interface Row extends RebaseCommit {
  action: RebaseAction;
  /** The message a `reword` or `squash` writes. */
  text: string;
}

export function rowsOf(commits: RebaseCommit[]): Row[] {
  return commits.map((c) => ({ ...c, action: "pick", text: "" }));
}

export function move(rows: Row[], from: number, to: number): Row[] {
  const next = [...rows];
  const [row] = next.splice(from, 1);
  if (!row || to < 0 || to > next.length) return rows;
  next.splice(to, 0, row);
  return next;
}

/** The message of the commit that the rows above `at` make so far. */
function above(rows: Row[], at: number): string {
  for (let i = at - 1; i >= 0; i--) {
    const row = rows[i] as Row;
    if (row.action === "drop" || row.action === "fixup") continue;
    if (row.action === "squash" || row.action === "reword") return row.text;
    return row.message;
  }
  return "";
}

/** `rows` with the action of row `at` changed; a message to write starts from what there is. */
export function choose(rows: Row[], at: number, action: RebaseAction): Row[] {
  return rows.map((row, i) => {
    if (i !== at) return row;
    const text =
      action === "reword" ? row.message : action === "squash" ? `${above(rows, at)}\n\n${row.message}`.trim() : "";
    return { ...row, action, text };
  });
}

/** Why the list cannot run, or null. */
export function problemOf(rows: Row[]): string | null {
  const first = rows.find((r) => r.action !== "drop");
  if (first && (first.action === "squash" || first.action === "fixup"))
    return "The first commit kept has nothing above it to join.";
  return null;
}

export function stepsOf(rows: Row[]): RebaseStep[] {
  return rows.map(({ id, action, text }) =>
    action === "reword" || action === "squash" ? { id, action, message: text } : { id, action },
  );
}
