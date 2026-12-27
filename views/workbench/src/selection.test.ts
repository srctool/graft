// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import test from "node:test";
import { rightPanel } from "./selection.ts";

test("the right panel follows the selection, a diff leaves it, a page hides it", () => {
  assert.equal(rightPanel("graph", null), "changes");
  assert.equal(rightPanel("graph", 0), "commit");
  assert.equal(rightPanel("diff", null), "changes");
  assert.equal(rightPanel("diff", 3), "commit");
  for (const page of ["pull", "issue", "pulls", "issues", "history", "reflog", "compare", "work"] as const) {
    assert.equal(rightPanel(page, null), null);
  }
});

test("a pull request's summary takes the right panel over any page", () => {
  assert.equal(rightPanel("graph", 0, true), "summary");
  assert.equal(rightPanel("pull", null, true), "summary");
});
