// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { BlameLine, BlameResult } from "@srctool/graft-protocol";
import type { Sidecar } from "@srctool/graft-shared";
import { BlameStore, groups, uncommitted } from "./store.ts";

const line = (commit: number, finalLine: number, previous: string | null = null): BlameLine => ({
  commit,
  originalLine: finalLine,
  finalLine,
  path: "a.txt",
  previous: previous ? { hash: previous, path: "a.txt" } : null,
  text: `line ${finalLine}`,
});

test("neighbouring lines of one commit are one group, unless what came before differs", () => {
  const blame: BlameResult = { commits: [], lines: [line(0, 1), line(0, 2), line(1, 3), line(0, 4), line(0, 5, "f")] };
  assert.deepEqual(
    groups(blame).map((g) => g.lines.map((l) => l.finalLine)),
    [[1, 2], [3], [4], [5]],
  );
  assert.ok(uncommitted("0".repeat(40)));
  assert.ok(!uncommitted("a0".repeat(20)));
});

test("a commit is asked for by name and is not read again", async () => {
  const calls: unknown[] = [];
  const sidecar = {
    call: async (_: string, params: unknown) => {
      calls.push(params);
      return { commits: [], lines: [] };
    },
  } as unknown as Sidecar;
  const at = new BlameStore(sidecar, { root: "file:///repo", path: "a.txt", rev: "abc1234" });
  await at.load();
  await at.refresh();
  const disk = new BlameStore(sidecar, { root: "file:///repo", path: "a.txt", rev: "worktree" });
  await disk.load();
  assert.deepEqual(calls, [
    { root: "file:///repo", path: "a.txt", rev: "abc1234" },
    { root: "file:///repo", path: "a.txt" },
  ]);
});
