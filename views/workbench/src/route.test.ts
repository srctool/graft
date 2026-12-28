// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import { diffUri, reviewUri } from "@srctool/graft-shared";
import { routeOf } from "./route.ts";

const root = "croft://local/p/";

test("a file's changes on each side are a diff page of the project", () => {
  for (const side of ["worktree", "index", { commit: "0123abc" }] as const) {
    assert.deepEqual(routeOf(diffUri(root, { path: "dir/a b.txt" }, side)), {
      root,
      page: { kind: "diff", target: { root, path: "dir/a b.txt", side } },
    });
  }
});

test("a file in a submodule belongs to the project, and its target to the submodule's folder", () => {
  const uri = diffUri(root, { path: "a.txt", pathB64: "YS50eHQ=" }, "worktree", "vendor/lib", true);
  assert.deepEqual(routeOf(uri), {
    root,
    page: {
      kind: "diff",
      target: {
        root: "croft://local/p/vendor/lib",
        path: "a.txt",
        pathB64: "YS50eHQ=",
        side: "worktree",
        untracked: true,
      },
    },
  });
});

test("a pull request or an issue by number", () => {
  assert.deepEqual(routeOf(`${root}?pull=12`), { root, page: { kind: "pull", number: 12 } });
  assert.deepEqual(routeOf(`${root}?issue=7`), { root, page: { kind: "issue", number: 7 } });
});

test("each list is its own page", () => {
  for (const kind of ["pulls", "issues", "history", "reflog", "compare"] as const) {
    assert.deepEqual(routeOf(`${root}?${kind}=open`), { root, page: { kind } });
  }
});

test("a review names its files and has no page", () => {
  assert.deepEqual(routeOf(reviewUri(root, ["a.txt", "b/c.txt"])), { root, review: ["a.txt", "b/c.txt"] });
});

test("anything that is not Graft's is refused", () => {
  for (const uri of [
    "",
    "not a uri",
    "file:///tmp/a.txt",
    "https://local/p/a.txt",
    "croft://remote/p/a.txt",
    "croft://local/",
    root,
    `${root}?pull=0`,
    `${root}?pull=x`,
    `${root}?pulls=closed`,
    `${root}a.txt?side=HEAD`,
  ]) {
    assert.equal(routeOf(uri), null, uri);
  }
});
