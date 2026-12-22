// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { DiffLine, DiffResult, Hunk } from "@srctool/graft-protocol";
import { buildRows, describe, hunkIds, rowIds } from "./diff-rows.ts";

let n = 0;
function line(kind: DiffLine["kind"], text: string, oldNo: number | null, newNo: number | null): DiffLine {
  return { id: kind === "context" ? null : `id${n++}`, kind, oldNo, newNo, text, noNewline: false };
}
function hunk(id: string, lines: DiffLine[]): Hunk {
  return { id, header: `@@ ${id} @@`, oldStart: 1, oldCount: 1, newStart: 1, newCount: 1, section: "", lines };
}
const result = (...hunks: Hunk[]): DiffResult => ({ hunks, binary: false, tooLarge: false });

test("unified: a header row per hunk, then one row per line in order", () => {
  const h = hunk("a", [line("context", "x", 1, 1), line("removed", "old", 2, null), line("added", "new", null, 2)]);
  const rows = buildRows(result(h), "unified");
  assert.deepEqual(
    rows.map((r) => r.kind),
    ["hunk", "line", "line", "line"],
  );
});

test("split: a removed run and the added run after it share rows, the shorter side stays empty", () => {
  const h = hunk("a", [
    line("context", "c", 1, 1),
    line("removed", "r1", 2, null),
    line("removed", "r2", 3, null),
    line("removed", "r3", 4, null),
    line("added", "a1", null, 2),
    line("added", "a2", null, 3),
    line("context", "d", 5, 4),
  ]);
  const rows = buildRows(result(h), "split").slice(1);
  assert.equal(rows.length, 5);
  const pair = (i: number) => {
    const row = rows[i];
    return row?.kind === "line" ? [row.left?.text ?? null, row.right?.text ?? null] : null;
  };
  assert.deepEqual(pair(0), ["c", "c"]);
  assert.deepEqual(pair(1), ["r1", "a1"]);
  assert.deepEqual(pair(2), ["r2", "a2"]);
  assert.deepEqual(pair(3), ["r3", null]);
  assert.deepEqual(pair(4), ["d", "d"]);
});

test("split: added lines alone sit on the right, removed alone on the left", () => {
  const h = hunk("a", [line("added", "a", null, 1), line("context", "c", 1, 2), line("removed", "r", 2, null)]);
  const rows = buildRows(result(h), "split").slice(1);
  assert.deepEqual(
    rows.map((r) => (r.kind === "line" ? [r.left?.text ?? null, r.right?.text ?? null] : null)),
    [
      [null, "a"],
      ["c", "c"],
      ["r", null],
    ],
  );
});

test("a paired row stands for both of its line ids, a context row for none, a hunk for all", () => {
  const h = hunk("a", [line("context", "c", 1, 1), line("removed", "r", 2, null), line("added", "a", null, 2)]);
  const rows = buildRows(result(h), "split");
  assert.equal(rowIds(rows[0] as never).length, 2);
  assert.equal(rowIds(rows[1] as never).length, 0);
  assert.equal(rowIds(rows[2] as never).length, 2);
  assert.deepEqual(hunkIds(h), rowIds(rows[0] as never));
});

test("every changed line is in exactly one row, in both layouts", () => {
  const h = hunk("a", [
    line("removed", "r1", 1, null),
    line("added", "a1", null, 1),
    line("context", "c", 2, 2),
    line("removed", "r2", 3, null),
  ]);
  for (const mode of ["unified", "split"] as const) {
    const ids = buildRows(result(h), mode)
      .filter((r) => r.kind === "line")
      .flatMap(rowIds)
      .sort();
    assert.deepEqual(ids, hunkIds(h).sort(), mode);
  }
});

test("rows are described for a screen reader", () => {
  const h = hunk("a", [line("removed", "old", 7, null), line("added", "new", null, 7)]);
  assert.match(describe(buildRows(result(h), "unified")[0] as never), /^Hunk 1/);
  assert.equal(describe(buildRows(result(h), "unified")[1] as never), "Removed line 7: old");
  assert.equal(describe(buildRows(result(h), "split")[1] as never), "Removed line 7: old; Added line 7: new");
});
