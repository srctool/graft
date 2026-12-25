// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { Sidecar } from "@srctool/graft-shared";
import { PAGE, ReflogStore, shortRef } from "./store.ts";

function fake(fail: string | null = null) {
  const calls: [string, unknown][] = [];
  const sidecar = {
    call: async (method: string, params: unknown) => {
      calls.push([method, params]);
      if (method === fail) throw new Error("refused");
      if (method === "graft.reflog.list")
        return { entries: [{ ref: "HEAD", new: "a".repeat(40), old: null, time: 1, message: "commit" }], total: 500 };
      if (method === "graft.branches") return { recent: [], local: [{ name: "main" }], remote: [] };
      if (method === "graft.reflog.lost") return { commits: [] };
      return {};
    },
  } as unknown as Sidecar;
  return { calls, store: new ReflogStore(sidecar, "file:///repo") };
}

test("the timeline is read a page at a time, for every ref or one", async () => {
  const { calls, store } = fake();
  await store.load();
  assert.deepEqual(store.state.refs, ["HEAD", "refs/heads/main"]);
  await store.show("refs/heads/main");
  await store.more();
  const asked = calls.filter(([m]) => m === "graft.reflog.list").map(([, p]) => p);
  assert.deepEqual(asked, [
    { root: "file:///repo", count: PAGE },
    { root: "file:///repo", count: PAGE, ref: "refs/heads/main" },
    { root: "file:///repo", count: PAGE + 1, ref: "refs/heads/main" },
  ]);
  assert.equal(shortRef("refs/heads/feature/x"), "feature/x");
});

test("a refused restore says why and reads the timeline again", async () => {
  const { calls, store } = fake("graft.reflog.restore");
  await store.restore("main", "a".repeat(40));
  assert.equal(store.state.problem, "refused");
  assert.equal(store.state.busy, false);
  assert.ok(calls.some(([m]) => m === "graft.reflog.list"));
});
