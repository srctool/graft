// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import { outcomeText, resetText } from "./actions.ts";

test("a stop on conflicts and a reset that loses work are said plainly", () => {
  assert.match(outcomeText("conflicts", "Reverted."), /conflicts/);
  assert.equal(outcomeText("done", "Reverted."), "Reverted.");
  assert.equal(
    resetText({ commits: [], total: 2, pushed: true, changed: 1 }),
    "2 commits leave the current branch. Some are pushed already: you will need a force push. A hard reset overwrites 1 changed files (a copy goes to Local history).",
  );
});
