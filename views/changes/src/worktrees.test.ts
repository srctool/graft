// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import { describeTree, leaf } from "./worktrees.ts";

test("a working tree is said in words", () => {
  const tree = {
    path: "/r/x",
    head: "abcdef0123",
    branch: null,
    current: false,
    main: false,
    bare: false,
    detached: true,
    locked: "",
    prunable: null,
    changes: 2,
    ahead: 0,
    behind: 1,
  };
  assert.equal(describeTree(tree), "detached at abcdef0, 2 changed, 1 behind, locked");
  assert.equal(leaf("C:\\a\\b\\"), "b");
});
