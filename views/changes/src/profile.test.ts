// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import { changedLines, parseRules } from "./profile.ts";

test("a folder is told from a remote", () => {
  assert.deepEqual(parseRules("~/work/**\n\n github.com/acme/* \n/srv/x"), [
    { kind: "path", pattern: "~/work/**" },
    { kind: "remote", pattern: "github.com/acme/*" },
    { kind: "path", pattern: "/srv/x" },
  ]);
});

test("a change shows only the lines it touches", () => {
  assert.equal(changedLines("a\nb\n", "a\nb\nc\nd\n"), "+ c\n+ d");
  assert.equal(changedLines("a\nold\nz\n", "a\nz\n"), "- old");
});
