// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import { describe } from "./operation.ts";

test("the banner says the operation, the step and what is left to do", () => {
  assert.equal(
    describe({ operation: "rebase", step: 3, steps: 7, conflicts: 2 }),
    "Rebase 3/7 in progress, 2 files in conflict: fix and stage them.",
  );
  assert.equal(
    describe({ operation: "cherryPick", step: null, steps: null, conflicts: 0 }),
    "Cherry-pick in progress, ready to continue.",
  );
});
