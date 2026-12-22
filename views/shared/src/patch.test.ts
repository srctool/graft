// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import { changedCounts, parsePatch } from "./patch.ts";

test("hunks, line numbers and the section after the second @@", () => {
  const [first, second] = parsePatch("@@ -1,3 +1,3 @@ fn main() {\n a\n-b\n+B\n c\n@@ -10 +10,2 @@\n x\n+y");
  assert.equal(first?.header, "@@ -1,3 +1,3 @@ fn main() {");
  assert.equal(first?.section, "fn main() {");
  assert.deepEqual(
    first?.lines.map((l) => [l.kind, l.oldNo, l.newNo, l.text]),
    [
      ["context", 1, 1, "a"],
      ["removed", 2, null, "b"],
      ["added", null, 2, "B"],
      ["context", 3, 3, "c"],
    ],
  );
  assert.deepEqual([second?.oldStart, second?.oldCount, second?.newStart, second?.newCount], [10, 1, 10, 2]);
  assert.deepEqual(second?.lines.at(-1), {
    id: null,
    kind: "added",
    oldNo: null,
    newNo: 11,
    text: "y",
    noNewline: false,
  });
});

test("a missing newline belongs to the line before it; a removed line that starts with -- stays a line", () => {
  const [hunk] = parsePatch("@@ -1 +1 @@\n--- old\n\\ No newline at end of file\n+++ new");
  assert.deepEqual(
    hunk?.lines.map((l) => [l.kind, l.text, l.noNewline]),
    [
      ["removed", "-- old", true],
      ["added", "++ new", false],
    ],
  );
});

test("text before the first hunk and a trailing newline add nothing", () => {
  const hunks = parsePatch("diff --git a/x b/x\n@@ -0,0 +1 @@\n+one\n");
  assert.equal(hunks.length, 1);
  assert.equal(hunks[0]?.lines.length, 1);
  assert.deepEqual(changedCounts(hunks), { added: 1, removed: 0 });
});
