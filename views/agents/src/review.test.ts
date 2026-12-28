// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import { feedbackOf } from "./review.ts";

test("feedback is the branch's open comments, one line each", () => {
  const comment = (id: number, branch: string, resolved: boolean) => ({
    id,
    branch,
    path: "a.rs",
    line: id,
    text: `c${id}`,
    resolved,
  });
  const all = [comment(1, "agent/a", false), comment(2, "agent/b", false), comment(3, "agent/a", true)];
  assert.equal(feedbackOf(all, "agent/a"), "a.rs:1: c1");
  assert.equal(feedbackOf([], "agent/a"), "");
});
