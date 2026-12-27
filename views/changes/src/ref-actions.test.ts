// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import { actionsFor, pickable, remoteOf } from "./ref-actions.ts";

const branch = (name: string, fullRef: string, more: object = {}) => ({
  name,
  fullRef,
  id: "abc",
  current: false,
  ahead: 0,
  behind: 0,
  upstreamGone: false,
  tipTime: 0,
  ...more,
});

const list = pickable(
  {
    recent: [],
    local: [
      branch("main", "refs/heads/main", { current: true, upstream: "origin/main", worktree: "/r" }),
      branch("topic", "refs/heads/topic", { upstream: "origin/main" }),
      branch("v1", "refs/heads/v1", { worktree: "/other" }),
    ] as never,
    remote: [branch("origin/main", "refs/remotes/origin/main")] as never,
  },
  { tags: [{ name: "v1", commit: "def" }], remotes: ["origin"] },
);
const ids = (at: number, remotes = ["origin"]) => actionsFor(list[at] as never, remotes).map(([id]) => id);

test("a branch that is checked out somewhere is not offered for deletion", () => {
  assert.equal(ids(0).includes("delete"), false);
  assert.equal(ids(1).includes("delete"), true);
  assert.equal(ids(2).includes("delete"), false);
});

test("only a branch of the same name on the remote goes with a rename", () => {
  assert.equal(remoteOf(list[0] as never, ["origin"]), "origin");
  assert.equal(remoteOf(list[1] as never, ["origin"]), "");
  assert.equal(remoteOf(list[3] as never, ["origin"]), "origin");
});

test("a branch named like a tag is shown in full, and a tag is not pushed without a remote", () => {
  assert.equal(list[2]?.label, "refs/heads/v1");
  assert.deepEqual(ids(4, []), ["merge", "rebase", "reset", "checkoutTag", "deleteTag", "newBranch", "newTag"]);
});
