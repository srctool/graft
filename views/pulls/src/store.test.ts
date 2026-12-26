// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { ChangeRequest, GraftMethods, HostedRepo } from "@srctool/graft-protocol";
import { RpcFailure, type Sidecar } from "@srctool/graft-shared";
import { PullsStore } from "./store.ts";

const ROOT = "croft://local/p/";
const REPO: HostedRepo = { host: "github.com", owner: "srctool", name: "graft" };

const pull = (number: number, over: Partial<ChangeRequest> = {}): ChangeRequest => ({
  number,
  title: `PR ${number}`,
  state: "open",
  draft: false,
  author: null,
  headRef: "feat/x",
  baseRef: "main",
  headSha: null,
  headRepo: null,
  labels: [],
  comments: 0,
  review: "none",
  checks: null,
  createdAt: "2026-12-21T12:00:00Z",
  updatedAt: "2026-12-22T09:00:00Z",
  url: "https://github.com/srctool/graft/pull/1",
  ...over,
});

type Handler = (params: never) => unknown | Promise<unknown>;

/** A sidecar that answers from a table and remembers what it was asked. */
function fake(handlers: Record<string, Handler>): { sidecar: Sidecar; calls: Array<[string, unknown]> } {
  const calls: Array<[string, unknown]> = [];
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

const account =
  (signedIn: boolean, ghAvailable = false) =>
  () => ({
    signedIn,
    login: signedIn ? "octocat" : null,
    avatarUrl: null,
    tokenRejected: false,
    ghAvailable,
  });
const where = (target: HostedRepo | null) => () => ({ remote: target, target, defaultBranch: "main", rateLimit: null });
const page =
  (items: ChangeRequest[], next: string | null = null, total: number | null = null) =>
  () => ({
    items,
    next,
    total,
    rateLimit: null,
  });

test("signed in, with a remote: the first page of open pull requests", async () => {
  const { sidecar, calls } = fake({
    "graft.hosting.account": account(true),
    "graft.hosting.repo": where(REPO),
    "graft.pulls.list": page([pull(2), pull(1)], "CUR", 40),
  });
  const store = new PullsStore(sidecar, ROOT);
  assert.equal(store.state.phase, "loading");
  await store.load();
  assert.equal(store.state.phase, "ready");
  assert.deepEqual(
    store.state.items.map((p) => p.number),
    [2, 1],
  );
  assert.equal(store.state.next, "CUR");
  assert.equal(store.state.total, 40);
  assert.deepEqual(store.state.repo, REPO);
  assert.deepEqual(calls.at(-1), ["graft.pulls.list", { repo: REPO, listing: "open" }]);
});

test("signed out: the form, with the GitHub CLI offered when it is there", async () => {
  const { sidecar, calls } = fake({ "graft.hosting.account": account(false, true) });
  const store = new PullsStore(sidecar, ROOT);
  await store.load();
  assert.equal(store.state.phase, "signedOut");
  assert.equal(store.state.ghAvailable, true);
  assert.equal(calls.length, 1, "nothing else is asked of the sidecar");
});

test("no remote on GitHub: nothing to list", async () => {
  const { sidecar, calls } = fake({ "graft.hosting.account": account(true), "graft.hosting.repo": where(null) });
  const store = new PullsStore(sidecar, ROOT);
  await store.load();
  assert.equal(store.state.phase, "noRemote");
  assert.ok(!calls.some(([m]) => m === "graft.pulls.list"));
});

test("a rate limit is a failure that says when it renews, and Retry reads again", async () => {
  let limited = true;
  const { sidecar } = fake({
    "graft.hosting.account": account(true),
    "graft.hosting.repo": where(REPO),
    "graft.pulls.list": () => {
      if (limited) {
        throw new RpcFailure(-32030, "GitHub's request limit is used up.", {
          code: "GRAFT-S-HOSTING-RATELIMIT",
          resetsAt: 1_766_400_000,
        });
      }
      return { items: [pull(1)], next: null, total: 1, rateLimit: null };
    },
  });
  const store = new PullsStore(sidecar, ROOT);
  await store.load();
  assert.equal(store.state.phase, "failed");
  assert.equal(store.state.problem?.code, "GRAFT-S-HOSTING-RATELIMIT");
  assert.equal(store.state.problem?.resetsAt, 1_766_400_000);
  limited = false;
  await store.load();
  assert.equal(store.state.phase, "ready");
  assert.equal(store.state.items.length, 1);
});

test("a filter and a listing go to the sidecar, and each starts the list again", async () => {
  const { sidecar, calls } = fake({
    "graft.hosting.account": account(true),
    "graft.hosting.repo": where(REPO),
    "graft.pulls.list": page([pull(1)]),
  });
  const store = new PullsStore(sidecar, ROOT);
  await store.load();
  await store.setScope("reviewRequested");
  assert.deepEqual(calls.at(-1), ["graft.pulls.list", { repo: REPO, listing: "open", filter: "reviewRequested" }]);
  await store.setListing("closed");
  assert.deepEqual(calls.at(-1), ["graft.pulls.list", { repo: REPO, listing: "closed", filter: "reviewRequested" }]);
  await store.setScope("all");
  assert.deepEqual(calls.at(-1), ["graft.pulls.list", { repo: REPO, listing: "closed" }]);
  assert.equal(calls.filter(([m]) => m === "graft.hosting.repo").length, 1, "the repository is not asked again");
});

test("more appends the next page with its cursor, and stops at the end", async () => {
  const { sidecar, calls } = fake({
    "graft.hosting.account": account(true),
    "graft.hosting.repo": where(REPO),
    "graft.pulls.list": (params: { after?: string }) =>
      params.after
        ? { items: [pull(1)], next: null, total: 2, rateLimit: null }
        : { items: [pull(2)], next: "CUR", total: 2, rateLimit: null },
  });
  const store = new PullsStore(sidecar, ROOT);
  await store.load();
  await store.more();
  assert.deepEqual(
    store.state.items.map((p) => p.number),
    [2, 1],
  );
  assert.equal(store.state.next, null);
  assert.deepEqual(calls.at(-1), ["graft.pulls.list", { repo: REPO, listing: "open", after: "CUR" }]);
  const before = calls.length;
  await store.more();
  assert.equal(calls.length, before, "no page left");
});

test("an answer that arrives after the list changed is dropped", async () => {
  const slow: Array<() => void> = [];
  const { sidecar } = fake({
    "graft.hosting.account": account(true),
    "graft.hosting.repo": where(REPO),
    "graft.pulls.list": (params: { listing: string }) =>
      new Promise((resolve) => {
        const answer = { items: [pull(params.listing === "open" ? 1 : 9)], next: null, total: 1, rateLimit: null };
        if (params.listing === "open") slow.push(() => resolve(answer));
        else resolve(answer);
      }),
  });
  const store = new PullsStore(sidecar, ROOT);
  const first = store.load();
  await new Promise((r) => setTimeout(r, 10));
  await store.setListing("closed");
  slow[0]?.();
  await first;
  assert.deepEqual(
    store.state.items.map((p) => p.number),
    [9],
    "the open list that was slow does not replace the closed one",
  );
});

test("a refresh keeps the list on screen, and a failed one only says so", async () => {
  let fail = false;
  const { sidecar } = fake({
    "graft.hosting.account": account(true),
    "graft.hosting.repo": where(REPO),
    "graft.pulls.list": () => {
      if (fail) throw new RpcFailure(-32030, "Could not reach GitHub.", { code: "GRAFT-S-HOSTING-NETWORK" });
      return { items: [pull(1)], next: null, total: 1, rateLimit: null };
    },
  });
  const store = new PullsStore(sidecar, ROOT);
  await store.load();
  fail = true;
  await store.refresh();
  assert.equal(store.state.phase, "ready", "the list stays");
  assert.equal(store.state.items.length, 1);
  assert.equal(store.state.problem?.code, "GRAFT-S-HOSTING-NETWORK");
  assert.equal(store.state.refreshing, false);
  fail = false;
  await store.refresh();
  assert.equal(store.state.problem, null);
});

test("signing in with a token reads the list, and the token is nowhere in the state", async () => {
  let signedIn = false;
  const token = "ghp_ThisIsAFakeTokenForTheTest0000000000";
  const { sidecar, calls } = fake({
    "graft.hosting.account": () => account(signedIn)(),
    "graft.hosting.signIn": () => {
      signedIn = true;
      return account(true)();
    },
    "graft.hosting.repo": where(REPO),
    "graft.pulls.list": page([pull(1)]),
  });
  const store = new PullsStore(sidecar, ROOT);
  await store.load();
  assert.equal(store.state.phase, "signedOut");
  await store.signIn(token);
  assert.equal(store.state.phase, "ready");
  assert.deepEqual(calls.find(([m]) => m === "graft.hosting.signIn")?.[1], { token, root: ROOT });
  assert.ok(!JSON.stringify(store.state).includes(token));
});

test("a token GitHub refuses leaves the form with the reason, and the list is not read", async () => {
  const { sidecar, calls } = fake({
    "graft.hosting.account": account(false),
    "graft.hosting.signIn": () => {
      throw new RpcFailure(-32030, "GitHub did not accept that token.", { code: "GRAFT-S-HOSTING-BADTOKEN" });
    },
  });
  const store = new PullsStore(sidecar, ROOT);
  await store.load();
  await store.signIn("ghp_WrongTokenWrongTokenWrongToken0000");
  assert.equal(store.state.phase, "signedOut");
  assert.equal(store.state.signInProblem?.code, "GRAFT-S-HOSTING-BADTOKEN");
  assert.equal(store.state.signingIn, false);
  assert.ok(!calls.some(([m]) => m === "graft.pulls.list"));
});

test("a token revoked midway puts the form back", async () => {
  let revoked = false;
  const { sidecar } = fake({
    "graft.hosting.account": () => account(!revoked)(),
    "graft.hosting.repo": where(REPO),
    "graft.pulls.list": () => {
      if (revoked)
        throw new RpcFailure(-32030, "Sign in to GitHub to see this.", { code: "GRAFT-S-HOSTING-SIGNEDOUT" });
      return { items: [pull(1)], next: null, total: 1, rateLimit: null };
    },
  });
  const store = new PullsStore(sidecar, ROOT);
  await store.load();
  revoked = true;
  await store.setListing("closed");
  await new Promise((r) => setTimeout(r, 20));
  assert.equal(store.state.phase, "signedOut");
});
