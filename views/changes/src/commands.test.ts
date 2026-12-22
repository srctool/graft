// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { COMMANDS, commandUri } from "./commands.ts";

test("each command in the manifest is answered, and no other", () => {
  const manifest = readFileSync(new URL("../../../sprout.toml", import.meta.url), "utf8");
  const declared = [...manifest.matchAll(/\[\[contributes\.commands\]\]\nid = "([^"]+)"/g)].map((m) => m[1]);
  assert.deepEqual(declared, COMMANDS);
  assert.equal(commandUri("srctool.graft.issues", "croft://local/p/"), "croft://local/p/?issues=open");
  assert.equal(commandUri("toString", "croft://local/p/"), null);
});
