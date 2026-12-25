// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { Sidecar } from "@srctool/graft-shared";
import { HistoryStore } from "./store.ts";

const entry = { id: "abc", time: 1, trigger: "manual", label: null, head: null };

function fake(calls: Array<[string, unknown]>, fail?: string): Sidecar {
  const results: Record<string, unknown> = {
    "graft.history.list": { entries: [entry] },
    "graft.history.files": { files: [{ path: "a.txt", change: "deleted" }] },
    "graft.history.snapshot": { entry: null },
    "graft.history.restore": {},
  };
  return {
    call: async (method, params) => {
      calls.push([method, params]);
      if (method === fail) throw new Error("no");
      return results[method] as never;
    },
  };
}

test("it lists what differs from the picked snapshot and restores one file", async () => {
  const calls: Array<[string, unknown]> = [];
  const store = new HistoryStore(fake(calls), "croft://local/p/");
  await store.load();
  await store.select("abc");
  assert.deepEqual(store.state.files, [{ path: "a.txt", change: "deleted" }]);
  await store.restore(store.state.files?.[0] ?? null);
  const restored = calls.find(([method]) => method === "graft.history.restore");
  assert.deepEqual(restored?.[1], { root: "croft://local/p/", id: "abc", files: [{ path: "a.txt" }] });
  assert.equal(store.state.notice, "Restored a.txt.");
  assert.equal(store.state.busy, false);
});

test("it says when nothing changed, and shows a failure", async () => {
  const quiet = new HistoryStore(fake([]), "croft://local/p/");
  await quiet.snapshot("  ");
  assert.equal(quiet.state.notice, "Nothing has changed since the last snapshot.");
  const failing = new HistoryStore(fake([], "graft.history.list"), "croft://local/p/");
  await failing.load();
  assert.deepEqual([failing.state.phase, failing.state.problem], ["failed", "no"]);
});
