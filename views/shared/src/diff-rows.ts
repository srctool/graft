// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The rows of a diff, for the unified and the side-by-side layout: pure functions, no DOM. */

import type { DiffLine, DiffResult, Hunk } from "@srctool/graft-protocol";

export type Mode = "unified" | "split";

export type DiffRow =
  | { kind: "hunk"; hunk: Hunk; hunkIndex: number }
  | {
      kind: "line";
      hunk: Hunk;
      hunkIndex: number;
      /** Unified: the one line. Split: the removed line (or the context line) on the left. */
      left: DiffLine | null;
      /** Split only: the added line (or the same context line) on the right. */
      right: DiffLine | null;
    };

/** Pairs a run of removed lines with the run of added lines after it, row by row; the shorter side is left empty. */
function splitRows(hunk: Hunk, hunkIndex: number): DiffRow[] {
  const rows: DiffRow[] = [];
  let removed: DiffLine[] = [];
  let added: DiffLine[] = [];
  const flush = () => {
    const n = Math.max(removed.length, added.length);
    for (let i = 0; i < n; i++) {
      rows.push({ kind: "line", hunk, hunkIndex, left: removed[i] ?? null, right: added[i] ?? null });
    }
    removed = [];
    added = [];
  };
  for (const line of hunk.lines) {
    if (line.kind === "removed") {
      // A removed line after added ones starts a new pair block.
      if (added.length > 0) flush();
      removed.push(line);
    } else if (line.kind === "added") {
      added.push(line);
    } else {
      flush();
      rows.push({ kind: "line", hunk, hunkIndex, left: line, right: line });
    }
  }
  flush();
  return rows;
}

export function buildRows(result: DiffResult, mode: Mode): DiffRow[] {
  return result.hunks.flatMap((hunk, hunkIndex): DiffRow[] => [
    { kind: "hunk", hunk, hunkIndex },
    ...(mode === "split"
      ? splitRows(hunk, hunkIndex)
      : hunk.lines.map((line): DiffRow => ({ kind: "line", hunk, hunkIndex, left: line, right: null }))),
  ]);
}

/** The ids of the changed lines a row stands for: its own, or for a hunk header all of the hunk's. */
export function rowIds(row: DiffRow): string[] {
  if (row.kind === "hunk") return row.hunk.lines.flatMap((l) => (l.id ? [l.id] : []));
  const ids: string[] = [];
  if (row.left?.id) ids.push(row.left.id);
  if (row.right?.id && row.right !== row.left) ids.push(row.right.id);
  return ids;
}

export function hunkIds(hunk: Hunk): string[] {
  return hunk.lines.flatMap((l) => (l.id ? [l.id] : []));
}

/** What a screen reader says for a row. */
export function describe(row: DiffRow): string {
  if (row.kind === "hunk") return `Hunk ${row.hunkIndex + 1}, ${row.hunk.header}`;
  const part = (line: DiffLine | null, label: string) =>
    line ? `${label} ${line.kind === "removed" ? line.oldNo : line.newNo}: ${line.text}` : "";
  if (row.right === null) {
    const line = row.left;
    if (!line) return "";
    const label = line.kind === "added" ? "Added line" : line.kind === "removed" ? "Removed line" : "Line";
    return part(line, label);
  }
  if (row.left === row.right) return part(row.left, "Line");
  return [part(row.left, "Removed line"), part(row.right, "Added line")].filter(Boolean).join("; ");
}
