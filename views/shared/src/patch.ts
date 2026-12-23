// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The patch text GitHub gives for one file of a pull request, as the hunks the diff rows are built from. */

import type { DiffLine, Hunk } from "@srctool/graft-protocol";

const HEADER = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@ ?(.*)$/;

/** Read only: the lines carry no id, so nothing in them can be staged. */
export function parsePatch(patch: string): Hunk[] {
  const hunks: Hunk[] = [];
  let hunk: Hunk | null = null;
  let oldNo = 0;
  let newNo = 0;
  const lines = patch.split("\n");
  if (lines.at(-1) === "") lines.pop();
  for (const raw of lines) {
    const header = HEADER.exec(raw);
    if (header) {
      oldNo = Number(header[1]);
      newNo = Number(header[3]);
      hunk = {
        id: `h${hunks.length}`,
        header: raw,
        oldStart: oldNo,
        oldCount: Number(header[2] ?? 1),
        newStart: newNo,
        newCount: Number(header[4] ?? 1),
        section: header[5] ?? "",
        lines: [],
      };
      hunks.push(hunk);
      continue;
    }
    if (!hunk) continue;
    if (raw.startsWith("\\")) {
      const last = hunk.lines.at(-1);
      if (last) last.noNewline = true;
      continue;
    }
    const kind: DiffLine["kind"] = raw.startsWith("+") ? "added" : raw.startsWith("-") ? "removed" : "context";
    hunk.lines.push({
      id: null,
      kind,
      oldNo: kind === "added" ? null : oldNo++,
      newNo: kind === "removed" ? null : newNo++,
      text: raw.slice(1),
      noNewline: false,
    });
  }
  return hunks;
}

/** The changed lines the hunks hold: fewer than GitHub's counts means the patch was cut short. */
export function changedCounts(hunks: Hunk[]): { added: number; removed: number } {
  let added = 0;
  let removed = 0;
  for (const hunk of hunks) {
    for (const line of hunk.lines) {
      if (line.kind === "added") added++;
      else if (line.kind === "removed") removed++;
    }
  }
  return { added, removed };
}
