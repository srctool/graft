// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import { revealOf } from "./link.ts";

test("a reveal names a root, a ref and a commit, or is not one", () => {
  const reveal = { root: "croft://local/p/", ref: "refs/heads/main", hash: "abc" };
  assert.deepEqual(revealOf({ ...reveal, extra: 1 }), reveal);
  assert.equal(revealOf({ ...reveal, hash: 1 }), null);
  assert.equal(revealOf({ root: reveal.root }), null);
  assert.equal(revealOf(null), null);
});
