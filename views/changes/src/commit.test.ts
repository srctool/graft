// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { Finding, GraftMethods } from "@srctool/graft-protocol";
import { RpcFailure, type Sidecar } from "@srctool/graft-shared";
import { blockedReason, CommitStore, messageOf, summaryHint } from "./commit.ts";

type Call = { method: string; params: Record<string, unknown> };

const finding = (over: Partial<Finding> = {}): Finding => ({
  rule: "github-token",
  check: "secrets",
  severity: "block",
  path: "src/config.ts",
  line: 3,
  masked: "ghp_****…a91F",
  message: "this looks like a GitHub token",
  fingerprint: "fp1",
  ...over,
});

function fake(handlers: Partial<Record<keyof GraftMethods, (params: Record<string, unknown>) => unknown>> = {}) {
  const calls: Call[] = [];
  const sidecar: Sidecar = {
    async call<M extends keyof GraftMethods>(
      method: M,
      params: GraftMethods[M]["params"],
    ): Promise<GraftMethods[M]["result"]> {
      const p = params as unknown as Record<string, unknown>;
      calls.push({ method, params: p });
      const handler = handlers[method];
      if (handler) return handler(p) as GraftMethods[M]["result"];
      if (method === "graft.guardCheck") return { findings: [], blocks: false } as never;
      if (method === "graft.commit") return { commit: "0123456789abcdef" } as never;
      return {} as never;
    },
  };
  return { sidecar, calls };
}

const ROOT = "croft://local/p/";
const of = (calls: Call[], method: string) => calls.filter((c) => c.method === method);

test("the message is the summary, a blank line and the description", () => {
  assert.equal(messageOf("  Fix it ", ""), "Fix it");
  assert.equal(messageOf("Fix it", "\nWhy.\n"), "Fix it\n\nWhy.");
});

test("the 50/72 guide speaks up only when the summary is long", () => {
  assert.equal(summaryHint("a".repeat(50)), null);
  assert.match(summaryHint("a".repeat(51)) ?? "", /51 characters.*50 or fewer/);
  assert.match(summaryHint("a".repeat(73)) ?? "", /cut the summary at 72/);
});

test("Commit says why it can't be pressed", () => {
  const base = {
    summary: "x",
    description: "",
    amend: false,
    signoff: false,
    staged: 1,
    findings: [],
    allowed: new Set<string>(),
    busy: false,
    error: null,
    notice: null,
    list: null,
  };
  assert.equal(blockedReason(base), null);
  assert.match(blockedReason({ ...base, staged: 0 }) ?? "", /Stage changes/);
  assert.match(blockedReason({ ...base, summary: " " }) ?? "", /Write a summary/);
  assert.match(blockedReason({ ...base, findings: [finding()] }) ?? "", /1 finding blocks this commit/);
  assert.equal(blockedReason({ ...base, findings: [finding({ severity: "warn" })] }), null, "a warning doesn't block");
  assert.equal(blockedReason({ ...base, staged: 0, amend: true, summary: "" }), null, "an amend needs neither");
});

test("staged files are checked with the guards; nothing staged means no check", async () => {
  const { sidecar, calls } = fake({ "graft.guardCheck": () => ({ findings: [finding()], blocks: true }) });
  const store = new CommitStore(sidecar, ROOT, async () => {});
  await store.staged(0);
  assert.equal(of(calls, "graft.guardCheck").length, 0);
  await store.staged(2);
  assert.deepEqual(of(calls, "graft.guardCheck")[0]?.params, { root: ROOT, scope: "staged", allow: [] });
  assert.equal(store.state.findings[0]?.rule, "github-token");
  await store.staged(0);
  assert.deepEqual(store.state.findings, []);
});

test("an answer that arrives after a newer check is dropped", async () => {
  let release: (() => void) | undefined;
  let n = 0;
  const { sidecar } = fake({
    "graft.guardCheck": () => {
      n += 1;
      if (n === 1)
        return new Promise((resolve) => {
          release = () => resolve({ findings: [finding()], blocks: true });
        });
      return { findings: [], blocks: false };
    },
  });
  const store = new CommitStore(sidecar, ROOT, async () => {});
  const first = store.staged(1);
  await store.staged(1);
  release?.();
  await first;
  assert.deepEqual(store.state.findings, [], "the old answer didn't come back");
});

test("Allow once sends the fingerprint to the next check and to the commit", async () => {
  const { sidecar, calls } = fake({
    "graft.guardCheck": (p) =>
      (p.allow as string[]).includes("fp1") ? { findings: [], blocks: false } : { findings: [finding()], blocks: true },
  });
  const store = new CommitStore(sidecar, ROOT, async () => {});
  await store.staged(1);
  store.setSummary("Add config");
  assert.match(blockedReason(store.state) ?? "", /blocks/);
  await store.allowOnce("fp1");
  assert.deepEqual(store.state.findings, []);
  await store.commit();
  assert.deepEqual(of(calls, "graft.commit")[0]?.params.allow, ["fp1"]);
  assert.equal(store.state.allowed.size, 0, "the allowance lasts for one commit");
});

test("a commit sends the message, sign-off and amend, clears the box and reloads the list", async () => {
  let reloaded = 0;
  const { sidecar, calls } = fake();
  const store = new CommitStore(sidecar, ROOT, async () => {
    reloaded += 1;
  });
  await store.staged(1);
  store.setSummary("Fix the thing");
  store.setDescription("Because.");
  store.setSignoff(true);
  await store.commit();
  assert.deepEqual(of(calls, "graft.commit")[0]?.params, {
    root: ROOT,
    message: "Fix the thing\n\nBecause.",
    amend: false,
    signoff: true,
    allow: [],
  });
  assert.equal(store.state.summary, "");
  assert.equal(store.state.description, "");
  assert.equal(store.state.notice, "Committed 0123456.");
  assert.equal(reloaded, 1);
});

test("a blocked commit is not sent", async () => {
  const { sidecar, calls } = fake({ "graft.guardCheck": () => ({ findings: [finding()], blocks: true }) });
  const store = new CommitStore(sidecar, ROOT, async () => {});
  await store.staged(1);
  store.setSummary("Add config");
  await store.commit();
  assert.equal(of(calls, "graft.commit").length, 0);
  assert.match(store.state.error?.message ?? "", /1 finding blocks/);
});

test("when the sidecar refuses with findings the box shows them, naming the rule, not an error", async () => {
  const { sidecar } = fake({
    "graft.commit": () => {
      throw new RpcFailure(-32010, "A commit guard blocks this commit.", {
        code: "GIT-C-COMMIT-GUARD",
        findings: [finding({ rule: "private-key", fingerprint: "fp2" })],
      });
    },
  });
  const store = new CommitStore(sidecar, ROOT, async () => {});
  await store.staged(1);
  store.setSummary("Add key");
  await store.commit();
  assert.equal(store.state.findings[0]?.rule, "private-key");
  assert.equal(store.state.error, null);
  assert.equal(store.state.summary, "Add key", "the message stays");
});

test("another failure keeps the message and shows the code", async () => {
  const { sidecar } = fake({
    "graft.commit": () => {
      throw new RpcFailure(-32019, "A hook failed.", { code: "GIT-X-RUN-FAIL", detail: "pre-commit exited 1" });
    },
  });
  const store = new CommitStore(sidecar, ROOT, async () => {});
  await store.staged(1);
  store.setSummary("Keep me");
  await store.commit();
  assert.equal(store.state.error?.code, "GIT-X-RUN-FAIL");
  assert.equal(store.state.summary, "Keep me");
  assert.equal(store.state.busy, false);
});

test("Amend fills an empty box with the last message, and leaves what was typed alone", async () => {
  const { sidecar, calls } = fake({
    "graft.snapshot": () => ({ head: "abc1234" }),
    "graft.commit.details": () => ({ message: "Old summary\n\nOld body\n" }),
  });
  const store = new CommitStore(sidecar, ROOT, async () => {});
  await store.setAmend(true);
  assert.equal(store.state.summary, "Old summary");
  assert.equal(store.state.description, "Old body");
  assert.deepEqual(of(calls, "graft.commit.details")[0]?.params, { root: ROOT, hash: "abc1234" });

  const typed = new CommitStore(sidecar, ROOT, async () => {});
  typed.setSummary("Mine");
  await typed.setAmend(true);
  assert.equal(typed.state.summary, "Mine");
});

test("an amend with nothing staged goes through, and says Amended", async () => {
  const { sidecar, calls } = fake();
  const store = new CommitStore(sidecar, ROOT, async () => {});
  store.setSummary("Reworded");
  await store.setAmend(true);
  await store.commit();
  assert.equal(of(calls, "graft.commit")[0]?.params.amend, true);
  assert.match(store.state.notice ?? "", /^Amended/);
});

test("Unstage file takes the file out by its bytes when the path isn't UTF-8, then reloads the list", async () => {
  let reloaded = 0;
  const { sidecar, calls } = fake();
  const store = new CommitStore(sidecar, ROOT, async () => {
    reloaded += 1;
  });
  await store.unstage(finding({ path: "café", pathB64: "Y2Fm6Q==" }));
  assert.deepEqual(of(calls, "graft.unstage")[0]?.params, { root: ROOT, selection: [{ pathB64: "Y2Fm6Q==" }] });
  assert.equal(reloaded, 1);
});

test("the session is opened once, before the first call, even if the list hasn't opened it yet", async () => {
  const { sidecar, calls } = fake({ "graft.snapshot": () => ({ head: null }) });
  const store = new CommitStore(sidecar, ROOT, async () => {});
  await store.setAmend(true);
  await store.staged(1);
  assert.deepEqual(calls.map((c) => c.method).slice(0, 2), ["graft.open", "graft.snapshot"]);
  assert.equal(of(calls, "graft.open").length, 1);
});

const lists = (enabled: boolean, active = 0) => ({
  enabled,
  active,
  lists: [
    { id: 0, name: "Default", description: "", draft: "Default work\n\nWhy.", files: [{ path: "a.txt" }] },
    { id: 1, name: "Keys", description: "", draft: "", files: [] },
  ],
});

test("with changelists the box shows the active list's draft, and commits and saves that list", async () => {
  const { sidecar, calls } = fake({ "graft.changelists.commit": () => ({ commit: "abcdef0123" }) });
  const store = new CommitStore(sidecar, ROOT, async () => {});
  store.setSummary("staging message");
  store.lists(lists(true));
  assert.equal(store.state.summary, "Default work");
  assert.equal(store.state.description, "Why.");
  assert.equal(blockedReason(store.state), null);

  store.setSummary("Better");
  await store.pickList(1);
  assert.deepEqual(of(calls, "graft.changelists.edit")[0]?.params, { root: ROOT, id: 0, draft: "Better\n\nWhy." });
  assert.match(blockedReason(store.state) ?? "", /no changes/);

  await store.pickList(0);
  store.setSummary("Ship it");
  await store.commit();
  assert.equal(of(calls, "graft.changelists.commit")[0]?.params.id, 0);
  assert.equal(of(calls, "graft.commit").length, 0);
  assert.equal(of(calls, "graft.guardCheck").length, 0);

  store.lists(lists(false));
  assert.equal(store.state.list, null);
  assert.equal(store.state.summary, "staging message", "the staging area's message comes back");
});
