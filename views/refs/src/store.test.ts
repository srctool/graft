// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { BranchesResult, TagsResult } from "@srctool/graft-protocol";
import type { Sidecar } from "@srctool/graft-shared";
import { RefsStore, refsOf, rowsOf } from "./store.ts";

const branch = (name: string, extra: Partial<BranchesResult["local"][number]> = {}) => ({
  name,
  fullRef: `refs/heads/${name}`,
  id: `id-${name}`,
  current: false,
  upstream: null,
  ahead: 0,
  behind: 0,
  upstreamGone: false,
  tipTime: 0,
  worktree: null,
  ...extra,
});
const remote = (name: string) => branch(name, { fullRef: `refs/remotes/${name}` });

const branches: BranchesResult = {
  recent: [],
  local: [branch("main", { current: true, ahead: 2, behind: 1 }), branch("fix/login")],
  remote: [remote("origin/HEAD"), remote("origin/main"), remote("origin/other")],
};
const tags: TagsResult = { tags: [{ name: "v1.0.0", commit: "c1" }], remotes: ["origin"] };
const all = { local: true, remote: true, tags: true };

const counts = (rows: ReturnType<typeof rowsOf>) =>
  rows.flatMap((r) => (r.kind === "section" ? [[r.id, r.count, r.open]] : []));

test("headers count their refs, and a closed section keeps its count but shows no row", () => {
  const rows = rowsOf(refsOf(branches, tags), "", { local: true, remote: false, tags: false });
  assert.deepEqual(counts(rows), [
    ["local", 2, true],
    ["remote", 2, false],
    ["tags", 1, false],
  ]);
  assert.deepEqual(
    rows.flatMap((r) => (r.kind === "ref" ? [r.ref.name] : [])),
    ["main", "fix/login"],
  );
  assert.equal(rows[1]?.kind === "ref" && rows[1].ref.detail, "↑2 ↓1");
});

test("typing filters every section, opens the ones with a match and counts the matches", () => {
  const rows = rowsOf(refsOf(branches, tags), "MAIN", { local: false, remote: false, tags: true });
  assert.deepEqual(counts(rows), [
    ["local", 1, true],
    ["remote", 1, true],
    ["tags", 0, false],
  ]);
});

test("an empty repository has three empty sections", () => {
  const rows = rowsOf(refsOf({ recent: [], local: [], remote: [] }, { tags: [], remotes: [] }), "", all);
  assert.deepEqual(
    rows.map((r) => r.kind === "section" && r.count),
    [0, 0, 0],
  );
});

test("5,000 refs are filtered at once", () => {
  const many = Array.from({ length: 5000 }, (_, i) => branch(`topic/${i}`));
  const refs = refsOf({ recent: [], local: many, remote: [] }, { tags: [], remotes: [] });
  assert.equal(rowsOf(refs, "", all).length, 5003);
  assert.equal(rowsOf(refs, "topic/4999", all).length, 4);
});

function fake(calls: Array<[string, unknown]>): Sidecar {
  return {
    call: async (method: string, params: unknown) => {
      calls.push([method, params]);
      if (method === "graft.branches") return branches;
      if (method === "graft.tags") return tags;
      return { snapshot: { branch: "main" } };
    },
  } as unknown as Sidecar;
}

test("choosing a remote branch checks its local twin out, and the current one is left alone", async () => {
  const calls: Array<[string, unknown]> = [];
  const store = new RefsStore(fake(calls), "root");
  await store.load();
  const ref = (name: string) => {
    const found = store.state.refs.find((r) => r.name === name);
    assert.ok(found);
    return found;
  };
  calls.length = 0;
  await store.choose(ref("origin/main"));
  assert.equal(store.state.notice, "This is the current branch.");
  assert.deepEqual(calls, []);
  await store.choose(ref("origin/other"));
  assert.deepEqual(calls[0], ["graft.checkout", { root: "root", ref: "origin/other" }]);
});

test("a tag is checked out only after it is confirmed", async () => {
  const calls: Array<[string, unknown]> = [];
  const store = new RefsStore(fake(calls), "root");
  await store.load();
  calls.length = 0;
  const tag = store.state.refs.find((r) => r.section === "tags");
  assert.ok(tag);
  await store.choose(tag);
  assert.deepEqual(calls, []);
  await store.checkoutTag();
  assert.deepEqual(calls[0], ["graft.tag.checkout", { root: "root", name: "v1.0.0" }]);
});
