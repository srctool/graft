// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import { diffUri, parseDiffUri } from "./target.ts";

const ROOT = "croft://local/p/";

test("a diff URI round-trips path, side and bytes", () => {
  const uri = diffUri(ROOT, { path: "src/my file.rs" }, "index");
  assert.equal(uri, "croft://local/p/src/my%20file.rs?side=index");
  assert.deepEqual(parseDiffUri(uri), { root: ROOT, path: "src/my file.rs", side: "index" });
  const bytes = diffUri(ROOT, { path: "café", pathB64: "Y2Fm6Q==" }, "worktree");
  assert.deepEqual(parseDiffUri(bytes), { root: ROOT, path: "café", pathB64: "Y2Fm6Q==", side: "worktree" });
});

test("no side means the working tree; a commit hash is a commit side", () => {
  assert.equal(parseDiffUri("croft://local/p/a.txt")?.side, "worktree");
  assert.deepEqual(parseDiffUri("croft://local/p/a.txt?side=0a1b2c3d")?.side, { commit: "0a1b2c3d" });
});

test("anything else is not a diff target", () => {
  assert.equal(parseDiffUri("file:///tmp/a.txt"), null);
  assert.equal(parseDiffUri("croft://local/p/"), null);
  assert.equal(parseDiffUri("croft://local/p/a.txt?side=nonsense"), null);
  assert.equal(parseDiffUri("not a uri"), null);
});

test("a file in a submodule names the submodule's folder, and the target's root includes it", () => {
  const uri = diffUri(ROOT, { path: "src/in.rs" }, "worktree", "libs/my x");
  assert.equal(uri, "croft://local/p/src/in.rs?side=worktree&folder=libs%2Fmy+x");
  assert.deepEqual(parseDiffUri(uri), { root: "croft://local/p/libs/my%20x", path: "src/in.rs", side: "worktree" });
});

test("an untracked file is marked in the URI", () => {
  const uri = diffUri(ROOT, { path: "new.txt" }, "worktree", "", true);
  assert.equal(uri, "croft://local/p/new.txt?side=worktree&untracked=1");
  assert.equal(parseDiffUri(uri)?.untracked, true);
  assert.equal(parseDiffUri("croft://local/p/new.txt?side=worktree")?.untracked, undefined);
});
