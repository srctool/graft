// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import { bytes, choices, deadNegation, escapePattern, lineKind } from "./patterns.ts";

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

test("a negation under an ignored folder is called out, and one git can honour is not", () => {
  assert.deepEqual(["", "# x", "!a", "a"].map(lineKind), ["blank", "comment", "negation", "pattern"]);
  assert.match(deadNegation(["build/", "!build/keep.txt"], 1) ?? "", /`build\/`/);
  assert.match(deadNegation(["logs", "!a/logs/keep.log"], 1) ?? "", /`logs`/);
  assert.equal(deadNegation(["build/*", "!build/keep.txt"], 1), null);
  assert.equal(deadNegation(["*.log", "!keep.log"], 1), null);
  assert.equal(deadNegation(["build/", "!build/", "!build/keep.txt"], 2), null);
  assert.equal(deadNegation(["!build/keep.txt", "build/"], 0), null);
});
