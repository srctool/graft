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

const file = (path: string, status = "modified") => ({
  path,
  previousPath: null,
  status,
  additions: 1,
  deletions: 0,
  patch: "@@ -0,0 +1 @@\n+x",
});

async function onFiles(over: Record<string, Handler> = {}) {
  let head = "abc";
  const made = fake({
    "graft.pulls.get": () => ({ request: { number: 7, headSha: head, baseRef: "main" }, rateLimit: null }),
    "graft.pulls.files": () => ({
      items: [file("src/a.ts"), file("README.md"), file("old.md", "removed")],
      next: null,
      total: null,
      rateLimit: null,
    }),
    "graft.hosting.file": (p: { path: string; ref: string }) => ({
      text: `${p.path}@${p.ref}`,
      size: 1,
      rateLimit: null,
    }),
    ...over,
  });
  const store = new PullStore(made.sidecar, "croft://local/p/", 7);
  await store.load();
  await store.setTab("files");
  const reads = () => made.calls.filter(([m]) => m === "graft.hosting.file").map(([, p]) => p);
  const push = (sha: string) => {
    head = sha;
  };
  return { store, reads, push };
}

test("the first file is selected, and only a Markdown file is read to preview it", async () => {
  const { store, reads, push } = await onFiles();
  assert.equal(store.selectedFile?.path, "src/a.ts");
  await store.setFileView("preview");
  assert.equal(reads().length, 0, "not a Markdown file");
  await store.selectFile("README.md");
  assert.deepEqual(reads(), [{ repo: REPO, path: "README.md", ref: "abc" }]);
  assert.equal(store.state.preview.text, "README.md@abc");
  await store.refresh();
  assert.equal(reads().length, 1, "same head, not read again");
  push("def");
  await store.refresh();
  assert.equal(store.state.preview.text, "README.md@def");
});

test("a removed file is previewed from the base branch and says so", async () => {
  const { store } = await onFiles();
  await store.selectFile("old.md");
  await store.setFileView("preview");
  assert.equal(store.state.preview.text, "old.md@main");
  assert.match(store.state.preview.note ?? "", /removes the file/);
});

test("a file with no text to show says so; another failure can be retried", async () => {
  let code = "GRAFT-S-HOSTING-TOOLARGE";
  const { store } = await onFiles({
    "graft.hosting.file": () => {
      throw new RpcFailure(-32030, "too large", { code });
    },
  });
  await store.selectFile("README.md");
  await store.setFileView("preview");
  assert.equal(store.state.preview.phase, "unavailable");
  code = "GRAFT-S-HOSTING-NETWORK";
  await store.selectFile("old.md");
  assert.equal(store.state.preview.phase, "failed");
});

test("a tab picked before the pull request has loaded is read once it has", async () => {
  const { sidecar, calls } = fake();
  const store = new PullStore(sidecar, "croft://local/p/", 7);
  const loading = store.load();
  await store.setTab("commits");
  await loading;
  assert.equal(store.state.commits.phase, "ready");
  assert.equal(names(calls).filter((m) => m === "graft.pulls.commits").length, 1);
});
