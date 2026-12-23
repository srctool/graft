// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { GraftMethods, HostedRepo } from "@srctool/graft-protocol";
import { RpcFailure, type Sidecar } from "@srctool/graft-shared";
import { IssueStore } from "./store.ts";

const REPO: HostedRepo = { host: "github.com", owner: "srctool", name: "graft" };

type Handler = (params: never) => unknown;

function fake(over: Record<string, Handler> = {}) {
  const handlers: Record<string, Handler> = {
    "graft.hosting.account": () => ({ signedIn: true, login: "o", ghAvailable: false }),
    "graft.hosting.repo": () => ({ remote: REPO, target: REPO, defaultBranch: "main", rateLimit: null }),
    "graft.issues.get": () => ({ issue: { number: 5 }, rateLimit: null }),
    ...over,
  };
  const sidecar: Sidecar = {
    async call<M extends keyof GraftMethods>(method: M, params: GraftMethods[M]["params"]) {
      const handler = handlers[method];
      if (!handler) throw new Error(`no handler for ${method}`);
      return handler(params as never) as GraftMethods[M]["result"];
    },
  };
  return sidecar;
}

const failing = (code: string) => () => {
  throw new RpcFailure(-32030, "x", { code });
};

test("load reads the issue; a failed refresh keeps the page and says so", async () => {
  let fail = false;
  const sidecar = fake({
    "graft.issues.get": () => {
      if (fail) failing("GRAFT-S-HOSTING-NETWORK")();
      return { issue: { number: 5 }, rateLimit: null };
    },
  });
  const store = new IssueStore(sidecar, "croft://local/p/", 5);
  await store.load();
  assert.equal(store.state.phase, "ready");
  fail = true;
  await store.refresh();
  assert.equal(store.state.phase, "ready");
  assert.equal(store.state.problem?.code, "GRAFT-S-HOSTING-NETWORK");
  assert.equal(store.state.refreshing, false);
});

test("signed out, no remote and a missing issue have their phases", async () => {
  const at = async (over: Record<string, Handler>) => {
    const store = new IssueStore(fake(over), "croft://local/p/", 5);
    await store.load();
    return store.state.phase;
  };
  assert.equal(await at({ "graft.hosting.account": () => ({ signedIn: false, ghAvailable: true }) }), "signedOut");
  assert.equal(await at({ "graft.hosting.repo": () => ({ target: null }) }), "noRemote");
  assert.equal(await at({ "graft.issues.get": failing("GRAFT-S-HOSTING-NOTFOUND") }), "failed");
});
