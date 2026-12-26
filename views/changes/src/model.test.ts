// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { FileChange, StatusResult } from "@srctool/graft-protocol";
import { childRoot, describeHead, flatten, groupsOf, parentRoot, successor } from "./model.ts";

function file(path: string, over: Partial<FileChange> = {}): FileChange {
  return { path, index: null, worktree: null, untracked: false, conflict: null, submodule: null, ...over };
}

const status = (...groups: StatusResult["groups"]): StatusResult => ({ groups, statusVersion: 1 });

test("a file with staged and unstaged changes is in both lists", () => {
  const [group] = groupsOf(
    status({ root: "", files: [file("src/a.rs", { index: "modified", worktree: "modified" })] }),
  );
  assert.equal(group?.staged.length, 1);
  assert.equal(group?.unstaged.length, 1);
  assert.equal(group?.staged[0]?.name, "a.rs");
  assert.equal(group?.staged[0]?.dir, "src/");
  assert.notEqual(group?.staged[0]?.key, group?.unstaged[0]?.key);
});

test("letters and labels follow the kind of change", () => {
  const [group] = groupsOf(
    status({
      root: "",
      files: [
        file("m", { worktree: "modified" }),
        file("a", { index: "added" }),
        file("d", { worktree: "deleted" }),
        file("r", { index: "renamed", renamedFrom: "old" }),
        file("t", { worktree: "typeChanged" }),
        file("u", { untracked: true }),
      ],
    }),
  );
  const letters = (rows: { letter: string }[] | undefined) => rows?.map((r) => r.letter).join("");
  assert.equal(letters(group?.staged), "AR");
  assert.equal(letters(group?.unstaged), "MDT?");
  assert.equal(group?.unstaged.at(-1)?.label, "Untracked");
});

test("a conflicted file is listed as unmerged and can't be toggled", () => {
  const [group] = groupsOf(
    status({ root: "", files: [file("c", { conflict: "bothModified", worktree: "modified", index: "modified" })] }),
  );
  assert.equal(group?.staged.length, 0);
  assert.equal(group?.unstaged[0]?.letter, "U");
  assert.equal(group?.unstaged[0]?.canToggle, false);
  assert.match(group?.unstaged[0]?.label ?? "", /both modified/);
});

test("a submodule row says what changed inside it", () => {
  const [group] = groupsOf(
    status({
      root: "",
      files: [
        file("lib", {
          worktree: "modified",
          submodule: { commitChanged: true, trackedModified: false, untracked: true },
        }),
      ],
    }),
  );
  assert.equal(group?.unstaged[0]?.label, "Submodule: new commits, untracked content");
});

test("a path that is not UTF-8 keeps its bytes in the key and the reference", () => {
  const [group] = groupsOf(status({ root: "", files: [file("café", { pathB64: "Y2Fm6Q==", worktree: "modified" })] }));
  assert.ok(group?.unstaged[0]?.key.endsWith("Y2Fm6Q=="));
});

test("rows are walked per working copy, staged first", () => {
  const groups = groupsOf(
    status(
      { root: "", files: [file("a", { worktree: "modified" }), file("b", { index: "added" })] },
      { root: "libs/x", files: [file("c", { worktree: "modified" })] },
    ),
  );
  assert.deepEqual(
    flatten(groups).map((r) => `${r.groupKey || "."}:${r.name}:${r.section}`),
    [".:b:staged", ".:a:unstaged", "libs/x:c:unstaged"],
  );
});

test("a submodule's root is the project root with its folder added", () => {
  assert.equal(childRoot("croft://local/p/", ""), "croft://local/p/");
  assert.equal(childRoot("croft://local/p/", "libs/x"), "croft://local/p/libs/x");
  assert.equal(childRoot("croft://local/p", "my libs/x"), "croft://local/p/my%20libs/x");
  assert.equal(childRoot("/home/me/repo", "libs/x"), "/home/me/repo/libs/x");
});

test("the cursor moves on to the next row of the same list, else the one before", () => {
  const groups = groupsOf(
    status({
      root: "",
      files: [file("a", { worktree: "modified" }), file("b", { worktree: "modified" }), file("c", { index: "added" })],
    }),
  );
  const rows = flatten(groups);
  const key = (name: string) => rows.find((r) => r.name === name)?.key ?? "";
  assert.equal(successor(rows, key("a")), key("b"));
  assert.equal(successor(rows, key("b")), key("a"));
  assert.equal(successor(rows, key("c")), null);
});

test("a working copy's header and parent", () => {
  assert.equal(describeHead({ branch: "main", head: "abcdef0123", ahead: 1, behind: 0 }), "main, 1 ahead");
  assert.equal(describeHead({ branch: null, head: "abcdef0123" }), "detached at abcdef0");
  assert.equal(parentRoot("a/b/c", ["", "a", "a/b", "a/b/c"]), "a/b");
  assert.equal(parentRoot("a", ["", "a"]), "");
});
