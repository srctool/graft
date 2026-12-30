// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { BranchesResult, TagsResult } from "@srctool/graft-protocol";
import type { Sidecar } from "@srctool/graft-shared";
import { RefsStore, refsOf, rowsOf, type Shown } from "./store.ts";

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

const open = {
  ...all,
  worktrees: false,
  agents: false,
  ci: false,
  stacks: false,
  bisect: false,
  pulls: false,
  issues: false,
  submodules: false,
};
const shown = (refs: ReturnType<typeof refsOf>, filter: string, sections: Partial<Shown["open"]> = {}) =>
  rowsOf({
    refs,
    filter,
    open: { ...open, ...sections },
    worktrees: [],
    submodules: [],
    agents: null,
    stacks: 0,
    bisecting: false,
    hosted: false,
    pulls: null,
    issues: null,
    pinned: [],
  });

const counts = (rows: ReturnType<typeof rowsOf>) =>
  rows.flatMap((r) => (r.kind === "section" ? [[r.id, r.count, r.open]] : []));

test("headers count their refs, and a closed section keeps its count but shows no row", () => {
  const rows = shown(refsOf(branches, tags), "", { remote: false, tags: false });
  assert.deepEqual(counts(rows), [
    ["local", 2, true],
    ["remote", 2, false],
    ["tags", 1, false],
    ["worktrees", 0, false],
  ]);
  assert.deepEqual(
    rows.flatMap((r) => (r.kind === "ref" ? [r.ref.name] : [])),
    ["main", "fix/login"],
  );
  assert.equal(rows[1]?.kind === "ref" && rows[1].ref.detail, "↑2 ↓1");
});

test("typing filters every section, opens the ones with a match and counts the matches", () => {
  const rows = shown(refsOf(branches, tags), "MAIN", { local: false, remote: false });
  assert.deepEqual(counts(rows), [
    ["local", 1, true],
    ["remote", 1, true],
    ["tags", 0, false],
    ["worktrees", 0, false],
  ]);
});

test("an empty repository has its sections empty, and none for submodules or GitHub", () => {
  const rows = shown(refsOf({ recent: [], local: [], remote: [] }, { tags: [], remotes: [] }), "");
  assert.deepEqual(
    rows.map((r) => r.kind === "section" && r.count),
    [0, 0, 0, 0],
  );
});

test("5,000 refs are filtered at once", () => {
  const many = Array.from({ length: 5000 }, (_, i) => branch(`topic/${i}`));
  const refs = refsOf({ recent: [], local: many, remote: [] }, { tags: [], remotes: [] });
  assert.equal(shown(refs, "").length, 5004);
  assert.equal(shown(refs, "topic/4999").length, 5);
});

function fake(calls: Array<[string, unknown]>): Sidecar {
  return {
    call: async (method: string, params: unknown) => {
      calls.push([method, params]);
      if (method === "graft.branches") return branches;
      if (method === "graft.tags") return tags;
      if (method === "graft.worktree.list") return { worktrees: [] };
      if (method === "graft.submodule.list") return { submodules: [] };
      if (method === "graft.stack.list") return { current: null, stacks: [], note: "" };
      if (method === "graft.bisect.state") return { bisect: null };
      if (method === "graft.hosting.repo") return { remote: null, target: null };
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

test("a pinned ref is first in its section, and solo and hide are the lists the history is asked for", async () => {
  const store = new RefsStore(fake([]), "root");
  await store.load();
  const names = () => rowsOf(store.state).flatMap((r) => (r.kind === "ref" ? [r.ref.name] : []));
  assert.deepEqual(names().slice(0, 2), ["main", "fix/login"]);
  store.togglePin("refs/heads/fix/login");
  assert.deepEqual(names().slice(0, 2), ["fix/login", "main"]);
  assert.deepEqual(store.toggleRefFilter("solo", "refs/heads/main"), { solo: ["refs/heads/main"], hidden: [] });
  assert.deepEqual(store.toggleRefFilter("solo", "refs/heads/main"), { solo: [], hidden: [] });
});

test("Agents, Stacks and Bisect are there only when they hold something", () => {
  const ids = (state: Partial<Shown>) =>
    rowsOf({
      refs: [],
      filter: "",
      open,
      worktrees: [],
      submodules: [],
      agents: null,
      stacks: 0,
      bisecting: false,
      hosted: false,
      pulls: null,
      issues: null,
      pinned: [],
      ...state,
    }).map((r) => r.id);
  assert.deepEqual(ids({}), ["local", "remote", "tags", "worktrees"]);
  const tree = { path: "/r", head: null, branch: "main", bare: false, locked: null, prunable: null, current: true };
  const two = [tree, { ...tree, path: "/r-agent", current: false }] as Shown["worktrees"];
  assert.deepEqual(ids({ worktrees: two, stacks: 1, bisecting: true }).slice(3), [
    "worktrees",
    "agents",
    "stacks",
    "bisect",
  ]);
});
