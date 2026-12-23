// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { ChangeRequest, GraftMethods, HostedRepo, Snapshot } from "@srctool/graft-protocol";
import type { Sidecar } from "@srctool/graft-shared";
import { BranchPullStore, pullOfBranch } from "./branch-pull.ts";

const REPO: HostedRepo = { host: "github.com", owner: "srctool", name: "graft" };
const fork = (owner: string): HostedRepo => ({ host: "github.com", owner, name: "graft" });
const pr = (number: number, headRef: string, headRepo: HostedRepo | null = null, headSha = "s") =>
  ({ number, headRef, headRepo, headSha }) as ChangeRequest;
const snap = (branch: string | null, head = "h") => ({ branch, head }) as Snapshot;

test("the branch's pull request is the one from this repository, or the one at the checked out commit", () => {
  const items = [pr(1, "feat", fork("someone")), pr(2, "feat")];
  assert.equal(pullOfBranch(items, "feat", "h", REPO)?.number, 2);
  assert.equal(pullOfBranch([pr(1, "feat", fork("someone"))], "feat", "h", REPO), null);
  assert.equal(pullOfBranch([pr(1, "feat", fork("someone"), "h")], "feat", "h", REPO)?.number, 1);
  assert.equal(pullOfBranch([pr(1, "feat", fork("Me"))], "feat", "h", fork("me"))?.number, 1);
  assert.equal(pullOfBranch(items, "other", "h", REPO), null);
});

function fake(signedIn = true, fail = false) {
  const calls: string[] = [];
  const answers: Record<string, unknown> = {
    "graft.hosting.account": { signedIn },
    "graft.hosting.repo": { remote: REPO, target: REPO, defaultBranch: "main" },
    "graft.pulls.list": { items: [pr(7, "feat"), pr(8, "main")] },
  };
  const sidecar: Sidecar = {
    async call<M extends keyof GraftMethods>(method: M, _params: GraftMethods[M]["params"]) {
      calls.push(method);
      if (fail) throw new Error("offline");
      return answers[method] as GraftMethods[M]["result"];
    },
  };
  const lists = () => calls.filter((c) => c === "graft.pulls.list").length;
  return { sidecar, calls, lists };
}

test("it reads again only when the branch or HEAD moves or a minute has passed", async () => {
  let now = 0;
  const { sidecar, lists } = fake();
  const store = new BranchPullStore(sidecar, "croft://local/p/", () => now);
  await store.update(snap("feat"));
  assert.equal(store.pull?.number, 7);
  await store.update(snap("feat"));
  assert.equal(lists(), 1);
  await store.update(snap("feat", "h2"));
  assert.equal(lists(), 2);
  now = 61_000;
  await store.update(snap("feat", "h2"));
  assert.equal(lists(), 3);
});

test("the default branch, a detached HEAD, signed out and a failure show nothing", async () => {
  for (const [made, branch] of [
    [fake(), "main"],
    [fake(), null],
    [fake(false), "feat"],
    [fake(true, true), "feat"],
  ] as const) {
    const store = new BranchPullStore(made.sidecar, "croft://local/p/");
    await store.update(snap(branch));
    assert.equal(store.pull, null);
    assert.equal(made.lists(), 0);
  }
});
