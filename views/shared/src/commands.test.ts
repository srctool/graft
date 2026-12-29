// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { COMMANDS, commandUri, fileCommandUri } from "./commands.ts";
import type { ViewHost } from "./host.ts";

test("each command in the manifest is answered, and no other", () => {
  const manifest = readFileSync(new URL("../../../sprout.toml", import.meta.url), "utf8");
  const declared = [...manifest.matchAll(/\[\[contributes\.commands\]\]\nid = "([^"]+)"/g)].map((m) => m[1]);
  assert.deepEqual([...declared].sort(), [...COMMANDS].sort());
  assert.equal(commandUri("srctool.graft.issues", "croft://local/p/"), "croft://local/p/?issues=open");
  assert.equal(commandUri("toString", "croft://local/p/"), null);
});

test("a file command takes the selected file of the project, and says so when there is none", async () => {
  const asked: string[] = [];
  let uris: string[] = [];
  const host = {
    request: async (method: string) => {
      asked.push(method);
      return { selection: { uris } };
    },
  } as unknown as ViewHost;
  assert.equal(await fileCommandUri(host, "srctool.graft.pulls", "croft://local/p/"), undefined);
  assert.equal(await fileCommandUri(host, "srctool.graft.fileHistory", "croft://local/p/"), null);
  assert.deepEqual(asked, ["projects.selection", "ui.notify"]);
  uris = ["croft://local/p/a%20b/c.txt"];
  assert.equal(
    await fileCommandUri(host, "srctool.graft.blameFile", "croft://local/p/"),
    "croft://local/p/a%20b/c.txt?blame=worktree",
  );
});
