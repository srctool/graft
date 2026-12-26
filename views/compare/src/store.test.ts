// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { Sidecar } from "@srctool/graft-shared";
import { CompareStore } from "./store.ts";

function fake() {
  const calls: [string, Record<string, unknown>][] = [];
  const sidecar = {
    call: async (method: string, params: Record<string, unknown>) => {
      calls.push([method, params]);
      if (method === "graft.branches")
        return { recent: [], local: [{ name: "feature", current: true }, { name: "main" }], remote: [] };
      if (params.target === "gone") throw new Error("not a branch");
      return { files: [] };
    },
  } as unknown as Sidecar;
  return { calls, store: new CompareStore(sidecar, "file:///repo") };
}

test("main is compared with the current branch, and swapping turns them round", async () => {
  const { calls, store } = fake();
  await store.load();
  assert.deepEqual([store.state.base, store.state.target], ["main", "feature"]);
  await store.swap();
  assert.deepEqual(calls.at(-1)?.[1], { root: "file:///repo", base: "feature", target: "main", direct: false });
});

test("a side that names nothing says so and shows no result", async () => {
  const { store } = fake();
  await store.load();
  await store.pick({ target: "gone" });
  assert.equal(store.state.problem, "not a branch");
  assert.equal(store.state.result, null);
});
