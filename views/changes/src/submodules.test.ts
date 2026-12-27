// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import { describeSubmodule } from "./submodules.ts";

test("a submodule's state is said in words", () => {
  const s = {
    path: "lib",
    url: "u",
    branch: null,
    depth: 0,
    initialized: true,
    recorded: "a",
    head: "a",
    ahead: null,
    behind: null,
    dirty: false,
    conflict: false,
    urlDiffers: false,
  };
  assert.equal(describeSubmodule(s), "in sync");
  assert.equal(
    describeSubmodule({ ...s, head: "b", ahead: 3, behind: 0, dirty: true }),
    "moved: 3 ahead of recorded, has changes",
  );
  assert.equal(describeSubmodule({ ...s, initialized: false }), "not initialized");
});
