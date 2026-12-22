// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { GraftMethods, HostedRepo } from "@srctool/graft-protocol";
import { RpcFailure, type Sidecar } from "@srctool/graft-shared";
import { PullStore } from "./store.ts";

const REPO: HostedRepo = { host: "github.com", owner: "srctool", name: "graft" };

type Handler = (params: never) => unknown | Promise<unknown>;

function fake(over: Record<string, Handler> = {}) {
  const calls: Array<[string, unknown]> = [];
  const handlers: Record<string, Handler> = {
    "graft.hosting.account": () => ({ signedIn: true, login: "o", ghAvailable: false }),
    "graft.hosting.repo": () => ({ remote: REPO, target: REPO, defaultBranch: "main", rateLimit: null }),
    "graft.pulls.get": () => ({ request: { number: 7 }, rateLimit: null }),
    "graft.pulls.checks": () => ({ summary: null, checks: [], rateLimit: null }),
    "graft.pulls.commits": (p: { after?: string }) =>
      p.after
        ? { items: [{ sha: "b" }], next: null, total: null, rateLimit: null }
        : { items: [{ sha: "a" }], next: "2", total: null, rateLimit: null },
    "graft.pulls.files": () => ({ items: [], next: null, total: null, rateLimit: null }),
    ...over,
  };
  const sidecar: Sidecar = {
    async call<M extends keyof GraftMethods>(method: M, params: GraftMethods[M]["params"]) {
      calls.push([method, params]);
      const handler = handlers[method];
      if (!handler) throw new Error(`no handler for ${method}`);
      return (await handler(params as never)) as GraftMethods[M]["result"];
    },
  };
  return { sidecar, calls };
}

const names = (calls: Array<[string, unknown]>) => calls.map(([m]) => m);

test("load reads the detail and the checks, and no tab list until it is looked at", async () => {
  const { sidecar, calls } = fake();
  const store = new PullStore(sidecar, "croft://local/p/", 7);
  await store.load();
  assert.equal(store.state.phase, "ready");
  assert.ok(store.state.checks);
  assert.ok(!names(calls).includes("graft.pulls.commits"));
  await store.setTab("commits");
  await store.setTab("conversation");
  await store.setTab("commits");
  assert.equal(names(calls).filter((m) => m === "graft.pulls.commits").length, 1, "read once");
  await store.more("commits");
  assert.equal(store.state.commits.items.length, 2);
  assert.equal(store.state.commits.next, null);
});

test("a refresh keeps the page, and a failed one only says so", async () => {
  let fail = false;
  const { sidecar, calls } = fake({
    "graft.pulls.get": () => {
      if (fail) throw new RpcFailure(-32030, "x", { code: "GRAFT-S-HOSTING-NETWORK" });
      return { request: { number: 7 }, rateLimit: null };
    },
  });
  const store = new PullStore(sidecar, "croft://local/p/", 7);
  await store.load();
  await store.setTab("commits");
  fail = true;
  await store.refresh();
  assert.equal(store.state.phase, "ready");
  assert.equal(store.state.problem?.code, "GRAFT-S-HOSTING-NETWORK");
  assert.equal(store.state.refreshing, false);
  fail = false;
  await store.refresh();
  assert.equal(store.state.problem, null);
  assert.equal(names(calls).filter((m) => m === "graft.pulls.commits").length, 2, "the open tab is read again");
});

test("checks that cannot be read leave the page with the reason", async () => {
  const { sidecar } = fake({
    "graft.pulls.checks": () => {
      throw new RpcFailure(-32030, "x", { code: "GRAFT-S-HOSTING-FORBIDDEN" });
    },
  });
  const store = new PullStore(sidecar, "croft://local/p/", 7);
  await store.load();
  assert.equal(store.state.phase, "ready");
  assert.equal(store.state.checksProblem?.code, "GRAFT-S-HOSTING-FORBIDDEN");
});

test("signed out and a missing pull request have their phases", async () => {
  const out = new PullStore(
    fake({ "graft.hosting.account": () => ({ signedIn: false, ghAvailable: true }) }).sidecar,
    "croft://local/p/",
    7,
  );
  await out.load();
  assert.equal(out.state.phase, "signedOut");
  assert.equal(out.state.ghAvailable, true);
  const gone = new PullStore(
    fake({
      "graft.pulls.get": () => {
        throw new RpcFailure(-32030, "x", { code: "GRAFT-S-HOSTING-NOTFOUND" });
      },
    }).sidecar,
    "croft://local/p/",
    7,
  );
  await gone.load();
  assert.equal(gone.state.phase, "failed");
});
