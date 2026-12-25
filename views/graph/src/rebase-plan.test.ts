// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import { choose, move, problemOf, rowsOf, stepsOf } from "./rebase-plan.ts";

const rows = rowsOf(["a", "b", "c"].map((id) => ({ id, subject: id, message: `message ${id}` })));

test("a squash starts from both messages and only written messages are sent", () => {
  const squashed = choose(rows, 1, "squash");
  assert.equal(squashed[1]?.text, "message a\n\nmessage b");
  assert.deepEqual(stepsOf(choose(squashed, 2, "fixup")).slice(1), [
    { id: "b", action: "squash", message: "message a\n\nmessage b" },
    { id: "c", action: "fixup" },
  ]);
});

test("rows move, and nothing can join above the first commit kept", () => {
  assert.deepEqual(
    move(rows, 2, 0).map((r) => r.id),
    ["c", "a", "b"],
  );
  assert.equal(move(rows, 0, -1), rows);
  assert.equal(problemOf(rows), null);
  assert.match(problemOf(choose(rows, 0, "fixup")) ?? "", /nothing above/);
  assert.match(problemOf(choose(choose(rows, 0, "drop"), 1, "squash")) ?? "", /nothing above/);
});
