// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { Branch, BranchesResult, GraftMethods, Snapshot } from "@srctool/graft-protocol";
import { RpcFailure, type Sidecar } from "@srctool/graft-shared";
import { countsOf, nameProblem, popupItems, ToolbarStore } from "./toolbar.ts";

const ROOT = "croft://local/p/";
type Call = { method: string; params: Record<string, unknown> };

const snap = (over: Partial<Snapshot> = {}): Snapshot => ({
  head: "abc",
  branch: "main",
  upstream: "origin/main",
  ahead: 0,
  behind: 0,
  upstreamGone: false,
  operation: null,
  refsVersion: 1,
  statusVersion: 1,
  ...over,
});

const branch = (name: string, over: Partial<Branch> = {}): Branch => ({
  name,
  fullRef: `refs/heads/${name}`,
  id: "abc",
  current: false,
  upstream: null,
  ahead: 0,
  behind: 0,
  upstreamGone: false,
  tipTime: 0,
  worktree: null,
  ...over,
});

const branches: BranchesResult = {
  recent: ["feature"],
  local: [
    branch("zeta"),
    branch("main", { current: true, ahead: 1, behind: 2 }),
    branch("feature"),
    branch("busy", { worktree: "/wt" }),
  ],
  remote: [branch("origin/HEAD"), branch("origin/main"), branch("origin/other")],
};

function fake(handlers: Partial<Record<keyof GraftMethods, (p: Record<string, unknown>) => unknown>> = {}) {
  const calls: Call[] = [];
  const sidecar: Sidecar = {
    async call<M extends keyof GraftMethods>(
      method: M,
      params: GraftMethods[M]["params"],
    ): Promise<GraftMethods[M]["result"]> {
      const p = params as unknown as Record<string, unknown>;
      calls.push({ method, params: p });
      const h = handlers[method];
      if (h) return h(p) as GraftMethods[M]["result"];
      if (method === "graft.snapshot") return snap() as never;
      if (method === "graft.branches") return branches as never;
      return {} as never;
    },
  };
  return { sidecar, calls };
}
const of = (calls: Call[], m: string) => calls.filter((c) => c.method === m);

test("ahead and behind read as arrows, and nothing when level", () => {
  assert.equal(countsOf(2, 1), "↑2 ↓1");
  assert.equal(countsOf(0, 3), "↓3");
  assert.equal(countsOf(0, 0), "");
});

test("a branch name can't be empty or hold spaces", () => {
  assert.match(nameProblem(" ") ?? "", /empty/);
  assert.match(nameProblem("a b") ?? "", /spaces/);
  assert.equal(nameProblem("feat/x"), null);
});

test("the popup lists the current branch first, then recent, then the rest, then remote branches without a local twin", () => {
  const items = popupItems(branches, "");
  assert.deepEqual(
    items.map((i) => i.label),
    ["main", "feature", "busy", "zeta", "origin/other"],
  );
  assert.equal(items[0]?.current, true);
  assert.equal(items[0]?.detail, "↑1 ↓2");
  assert.match(items[0]?.disabled ?? "", /current/);
  assert.equal(items[2]?.detail, "in another worktree");
  assert.match(items[2]?.disabled ?? "", /\/wt/);
  assert.equal(items[4]?.kind, "remote");
});

test("the filter narrows the list and offers to create a new name", () => {
  const items = popupItems(branches, "Fea");
  assert.deepEqual(
    items.map((i) => [i.kind, i.label]),
    [
      ["local", "feature"],
      ["create", "Create branch “Fea”"],
    ],
  );
  assert.equal(items[1]?.ref, "Fea");
  const exact = popupItems(branches, "feature");
  assert.ok(!exact.some((i) => i.kind === "create"), "an existing name isn't offered again");
  assert.match(popupItems(branches, "a b").at(-1)?.disabled ?? "", /spaces/);
});

test("refresh reads the snapshot; the popup also reads the branches", async () => {
  const { sidecar, calls } = fake({ "graft.snapshot": () => snap({ ahead: 2 }) });
  const store = new ToolbarStore(sidecar, ROOT, async () => {});
  await store.refresh();
  assert.equal(store.state.snapshot?.ahead, 2);
  assert.equal(of(calls, "graft.branches").length, 0);
  await store.openPopup();
  assert.equal(store.state.branches?.local.length, 4);
});

test("checkout switches, closes the popup, says so and reloads the list", async () => {
  let reloaded = 0;
  const { sidecar, calls } = fake({ "graft.checkout": () => ({ snapshot: snap({ branch: "feature" }) }) });
  const store = new ToolbarStore(sidecar, ROOT, async () => {
    reloaded += 1;
  });
  await store.openPopup();
  await store.checkout("feature");
  assert.deepEqual(of(calls, "graft.checkout")[0]?.params, { root: ROOT, ref: "feature" });
  assert.equal(store.state.popup, false);
  assert.equal(store.state.notice, "Switched to feature.");
  assert.equal(reloaded, 1);
});

test("a refused checkout keeps the popup open and shows the code and git's output", async () => {
  const { sidecar } = fake({
    "graft.checkout": () => {
      throw new RpcFailure(-32019, "Git couldn't switch branches.", {
        code: "GIT-X-RUN-FAIL",
        detail: "error: Your local changes would be overwritten",
      });
    },
  });
  const store = new ToolbarStore(sidecar, ROOT, async () => {});
  await store.openPopup();
  await store.checkout("zeta");
  assert.equal(store.state.popup, true);
  assert.equal(store.state.error?.code, "GIT-X-RUN-FAIL");
  assert.match(store.state.error?.detail ?? "", /overwritten/);
  assert.equal(store.state.busy, null);
});

test("a new branch starts at the current one", async () => {
  const { sidecar, calls } = fake({ "graft.checkout": (p) => ({ snapshot: snap({ branch: p.ref as string }) }) });
  const store = new ToolbarStore(sidecar, ROOT, async () => {});
  await store.refresh();
  await store.createBranch(" topic ");
  assert.deepEqual(of(calls, "graft.checkout")[0]?.params, { root: ROOT, ref: "topic", createFrom: "main" });
  assert.equal(store.state.notice, "Created and switched to topic.");
  await store.createBranch("two words");
  assert.equal(of(calls, "graft.checkout").length, 1, "a bad name is not sent");
  assert.match(store.state.error?.message ?? "", /spaces/);
});

test("fetch says how many refs moved", async () => {
  const { sidecar } = fake({ "graft.fetch": () => ({ updated: ["refs/remotes/origin/a", "refs/remotes/origin/b"] }) });
  const store = new ToolbarStore(sidecar, ROOT, async () => {});
  await store.fetch();
  assert.equal(store.state.notice, "Fetched: 2 refs updated.");
  const none = new ToolbarStore(fake({ "graft.fetch": () => ({ updated: [] }) }).sidecar, ROOT, async () => {});
  await none.fetch();
  assert.equal(none.state.notice, "Fetched: nothing new.");
});

test("pull sends the mode and names the result", async () => {
  const { sidecar, calls } = fake({ "graft.pull": () => ({ result: "rebased" }) });
  const store = new ToolbarStore(sidecar, ROOT, async () => {});
  await store.pull("rebase");
  assert.deepEqual(of(calls, "graft.pull")[0]?.params, { root: ROOT, mode: "rebase" });
  assert.equal(store.state.notice, "Pulled: rebased.");
  await store.pull();
  assert.equal(of(calls, "graft.pull")[1]?.params.mode, "ffOnly");
});

test("a pull that stops on conflicts is a result, not an error", async () => {
  const { sidecar } = fake({ "graft.pull": () => ({ result: "conflicts" }) });
  const store = new ToolbarStore(sidecar, ROOT, async () => {});
  await store.pull("merge");
  assert.match(store.state.notice ?? "", /conflicts/);
  assert.equal(store.state.error, null);
});

test("the first push of a branch sets its upstream; later ones don't", async () => {
  let upstream: string | null = null;
  const { sidecar, calls } = fake({
    "graft.snapshot": () => snap({ upstream }),
    "graft.push": () => {
      upstream = "origin/main";
      return { pushed: true, remote: "origin" };
    },
  });
  const store = new ToolbarStore(sidecar, ROOT, async () => {});
  await store.refresh();
  await store.push();
  assert.equal(of(calls, "graft.push")[0]?.params.setUpstream, true);
  assert.equal(of(calls, "graft.push")[0]?.params.branch, "main");
  assert.equal(store.state.notice, "Pushed main to origin.");
  await store.push();
  assert.equal(of(calls, "graft.push")[1]?.params.setUpstream, false);
});

test("a rejected push shows the message and code, and leaves the buttons usable", async () => {
  const { sidecar } = fake({
    "graft.push": () => {
      throw new RpcFailure(-32019, "The remote rejected the push.", {
        code: "GIT-R-PUSH-REJ",
        detail: "! [rejected] main -> main (non-fast-forward)",
      });
    },
  });
  const store = new ToolbarStore(sidecar, ROOT, async () => {});
  await store.refresh();
  await store.push();
  assert.equal(store.state.error?.code, "GIT-R-PUSH-REJ");
  assert.equal(store.state.busy, null);
});

test("one action at a time", async () => {
  let release: (() => void) | undefined;
  const { sidecar, calls } = fake({
    "graft.fetch": () =>
      new Promise((resolve) => {
        release = () => resolve({ updated: [] });
      }),
  });
  const store = new ToolbarStore(sidecar, ROOT, async () => {});
  const first = store.fetch();
  await store.pull();
  assert.equal(of(calls, "graft.pull").length, 0);
  assert.equal(store.state.busy, "fetch");
  release?.();
  await first;
});
