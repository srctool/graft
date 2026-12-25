// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import { bytes, choices, escapePattern } from "./patterns.ts";

test("a file offers itself, its extension and its folder, with glob characters taken literally", () => {
  assert.deepEqual(
    choices("logs/run[1].log").map((c) => c.pattern),
    ["/logs/run\\[1\\].log", "*.log", "/logs/"],
  );
  assert.deepEqual(
    choices(".env").map((c) => c.pattern),
    ["/.env"],
  );
  assert.deepEqual(
    choices("build/").map((c) => c.pattern),
    ["/build/"],
  );
  assert.equal(escapePattern("a  "), "a\\ \\ ");
});

test("sizes read in the unit that fits", () => {
  assert.deepEqual([bytes(5), bytes(1536), bytes(2_000_000)], ["5 B", "1.5 kB", "2.0 MB"]);
});
