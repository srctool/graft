// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { Changelists, GraftMethods, StatusResult } from "@srctool/graft-protocol";
import { RpcFailure, type Sidecar } from "@srctool/graft-shared";
import { actionName, ChangesStore } from "./store.ts";

type Call = { method: string; params: unknown };

/** A sidecar that holds a tiny working copy in memory and applies whole-file stage and unstage to it. */
function fake(
  initial: Record<string, "unstaged" | "staged" | "untracked">,
  extra: { notRepo?: boolean; failStatus?: number; lists?: Changelists } = {},
) {
  const files = new Map(Object.entries(initial));
  const calls: Call[] = [];
  let failures = extra.failStatus ?? 0;
  const status = (): StatusResult => ({
    statusVersion: calls.length,
    groups: [
      {
        root: "",
        files: [...files].map(([path, where]) => ({
          path,
          index: where === "staged" ? "modified" : null,
          worktree: where === "unstaged" ? "modified" : null,
          untracked: where === "untracked",
          conflict: null,
          submodule: null,
        })),
      },
    ],
  });
  const sidecar: Sidecar = {
    async call<M extends keyof GraftMethods>(
      method: M,
      params: GraftMethods[M]["params"],
    ): Promise<GraftMethods[M]["result"]> {
      calls.push({ method, params });
      const result = (value: unknown) => value as GraftMethods[M]["result"];
      if (method === "graft.open")
        return result({ sessionId: "s", isRepo: !extra.notRepo, gitVersion: "2.54.0", snapshot: null });
      if (method === "graft.changelists.get") return result(extra.lists ?? { enabled: false, active: 0, lists: [] });
      if (method === "graft.changelists.move") return result(extra.lists);
      if (method === "graft.discard") return result({});
      if (method === "graft.status") {
        if (failures > 0) {
          failures -= 1;
          throw new RpcFailure(-32019, "Git couldn't read the status.", {
            code: "GIT-X-RUN-FAIL",
            detail: { exit: 128, stderr: "fatal: oops" },
          });
        }
        return result(status());
      }
      if (method === "graft.stage" || method === "graft.unstage") {
        for (const item of (params as { selection: { path: string }[] }).selection)
          files.set(item.path, method === "graft.stage" ? "staged" : "unstaged");
        return result({ statusVersion: calls.length });
      }
      throw new Error(`unexpected ${method}`);
    },
  };
  return { sidecar, calls, files };
}

const ROOT = "croft://local/p/";
const names = (store: ChangesStore) => store.state.rows.map((r) => `${r.section[0]}:${r.name}`);

test("load opens the session, reads the status with submodules, and puts the cursor on the first row", async () => {
  const { sidecar, calls } = fake({ "a.txt": "unstaged", "b.txt": "staged" });
  const store = new ChangesStore(sidecar, ROOT);
  assert.equal(store.state.phase, "loading");
  await store.load();
  assert.equal(store.state.phase, "ready");
  assert.deepEqual(names(store), ["s:b.txt", "u:a.txt"]);
  assert.equal(store.state.rows.find((r) => r.key === store.state.cursor)?.name, "b.txt");
  assert.deepEqual(
    calls.map((c) => c.method),
    ["graft.open", "graft.status", "graft.changelists.get", "graft.oplog.list"],
  );
  assert.deepEqual(calls[1]?.params, { root: ROOT, includeSubmodules: true });
});

test("a folder that is not a repository says so", async () => {
  const { sidecar } = fake({}, { notRepo: true });
  const store = new ChangesStore(sidecar, ROOT);
  await store.load();
  assert.equal(store.state.phase, "notRepo");
});

test("Space on an unstaged file stages it and moves the cursor to the next unstaged file", async () => {
  const { sidecar, calls } = fake({ "a.txt": "unstaged", "b.txt": "unstaged", "c.txt": "unstaged" });
  const store = new ChangesStore(sidecar, ROOT);
  await store.load();
  await store.toggle();
  assert.deepEqual(names(store), ["s:a.txt", "u:b.txt", "u:c.txt"]);
  assert.equal(store.state.rows.find((r) => r.key === store.state.cursor)?.name, "b.txt");
  const stage = calls.find((c) => c.method === "graft.stage");
  assert.deepEqual(stage?.params, { root: ROOT, selection: [{ path: "a.txt" }] });
  assert.match(store.state.notice ?? "", /Staged a\.txt/);
});

test("Space on a staged file unstages it", async () => {
  const { sidecar, files } = fake({ "a.txt": "staged" });
  const store = new ChangesStore(sidecar, ROOT);
  await store.load();
  await store.toggle();
  assert.equal(files.get("a.txt"), "unstaged");
  assert.deepEqual(names(store), ["u:a.txt"]);
});

test("keys pressed quickly run in order and none is lost", async () => {
  const { sidecar, files } = fake({ "a.txt": "unstaged", "b.txt": "unstaged", "c.txt": "unstaged" });
  const store = new ChangesStore(sidecar, ROOT);
  await store.load();
  const a = store.state.rows[0]?.key ?? "";
  const b = store.state.rows[1]?.key ?? "";
  const c = store.state.rows[2]?.key ?? "";
  await Promise.all([store.toggle(a), store.toggle(b), store.toggle(c)]);
  assert.deepEqual([...files.values()], ["staged", "staged", "staged"]);
  assert.equal(store.state.busy, false);
});

test("move stops at both ends and jumps with first and last", async () => {
  const { sidecar } = fake({ "a.txt": "unstaged", "b.txt": "unstaged", "c.txt": "unstaged" });
  const store = new ChangesStore(sidecar, ROOT);
  await store.load();
  const at = () => store.state.rows.find((r) => r.key === store.state.cursor)?.name;
  store.move("previous");
  assert.equal(at(), "a.txt");
  store.move("next", 10);
  assert.equal(at(), "c.txt");
  store.move("first");
  assert.equal(at(), "a.txt");
  store.move("last");
  assert.equal(at(), "c.txt");
});

test("a conflicted file is not staged: the notice says why and nothing is sent", async () => {
  const { sidecar, calls } = fake({});
  const conflicted: Sidecar = {
    call: async (method, params) =>
      method === "graft.status"
        ? ({
            statusVersion: 1,
            groups: [
              {
                root: "",
                files: [
                  {
                    path: "x.txt",
                    index: "modified",
                    worktree: "modified",
                    untracked: false,
                    conflict: "bothModified",
                    submodule: null,
                  },
                ],
              },
            ],
          } as never)
        : sidecar.call(method, params),
  };
  const store = new ChangesStore(conflicted, ROOT);
  await store.load();
  await store.toggle();
  assert.match(store.state.notice ?? "", /conflict/);
  assert.equal(
    calls.some((c) => c.method === "graft.stage"),
    false,
  );
});

test("a failed load shows the code and git's output, and Retry works", async () => {
  const { sidecar } = fake({ "a.txt": "unstaged" }, { failStatus: 1 });
  const store = new ChangesStore(sidecar, ROOT);
  await store.load();
  assert.equal(store.state.phase, "failed");
  assert.equal(store.state.failure?.code, "GIT-X-RUN-FAIL");
  assert.match(store.state.failure?.detail ?? "", /fatal: oops/);
  await store.load();
  assert.equal(store.state.phase, "ready");
  assert.equal(store.state.failure, null);
});

test("a failed stage keeps the list and reports the error", async () => {
  const { sidecar } = fake({ "a.txt": "unstaged" });
  const failing: Sidecar = {
    call: async (method, params) => {
      if (method === "graft.stage")
        throw new RpcFailure(-32017, "Can't stage that.", { code: "GIT-S-STAGE-UNSUPPORTED" });
      return sidecar.call(method, params);
    },
  };
  const store = new ChangesStore(failing, ROOT);
  await store.load();
  await store.toggle();
  assert.equal(store.state.phase, "ready");
  assert.deepEqual(names(store), ["u:a.txt"]);
  assert.equal(store.state.actionError?.code, "GIT-S-STAGE-UNSUPPORTED");
  store.dismissActionError();
  assert.equal(store.state.actionError, null);
});

test("Stage all and Unstage all send every file of the list in one call", async () => {
  const { sidecar, calls, files } = fake({ "a.txt": "unstaged", "b.txt": "untracked", "c.txt": "staged" });
  const store = new ChangesStore(sidecar, ROOT);
  await store.load();
  await store.all("unstaged");
  assert.deepEqual([...files.values()], ["staged", "staged", "staged"]);
  const stage = calls.filter((c) => c.method === "graft.stage");
  assert.equal(stage.length, 1);
  assert.deepEqual(stage[0]?.params, { root: ROOT, selection: [{ path: "a.txt" }, { path: "b.txt" }] });
  await store.all("staged");
  assert.deepEqual([...files.values()], ["unstaged", "unstaged", "unstaged"]);
});

test("a file in a submodule is staged through the submodule's own root, opened first", async () => {
  const calls: Call[] = [];
  const sidecar: Sidecar = {
    async call(method, params) {
      calls.push({ method, params });
      if (method === "graft.open")
        return { sessionId: "s", isRepo: true, gitVersion: "2.54.0", snapshot: null } as never;
      if (method === "graft.status")
        return {
          statusVersion: 1,
          groups: [
            { root: "", files: [] },
            {
              root: "libs/x",
              files: [
                {
                  path: "src/in.rs",
                  index: null,
                  worktree: "modified",
                  untracked: false,
                  conflict: null,
                  submodule: null,
                },
              ],
            },
          ],
        } as never;
      return { statusVersion: 2 } as never;
    },
  };
  const store = new ChangesStore(sidecar, ROOT);
  await store.load();
  await store.toggle();
  const stage = calls.find((c) => c.method === "graft.stage");
  assert.deepEqual(stage?.params, { root: "croft://local/p/libs/x", selection: [{ path: "src/in.rs" }] });
  const opens = calls.filter((c) => c.method === "graft.open").map((c) => (c.params as { root: string }).root);
  assert.deepEqual(opens, [ROOT, "croft://local/p/libs/x"]);
});

test("a background reload does not mark the view busy, so a button under the pointer stays enabled", async () => {
  const { sidecar } = fake({ "a.txt": "unstaged" });
  const store = new ChangesStore(sidecar, ROOT);
  await store.load();
  const seen: boolean[] = [];
  store.subscribe((state) => seen.push(state.busy));
  await store.load();
  assert.deepEqual(seen.filter(Boolean), []);
  const before = store.state.rows;
  await store.load();
  assert.equal(store.state.rows, before, "an unchanged status keeps the same rows");
});

test("a review narrows the list to the chat's files, keeps them narrowed on reload, and Show all brings the rest back", async () => {
  const { sidecar } = fake({ "a.txt": "unstaged", "b.txt": "staged", "c.txt": "unstaged", "d.txt": "untracked" });
  const store = new ChangesStore(sidecar, ROOT);
  await store.load();
  assert.equal(store.state.review, null);

  const first = await store.review(["c.txt", "b.txt", "gone.txt"]);
  assert.deepEqual(names(store), ["s:b.txt", "u:c.txt"]);
  assert.equal(first?.name, "b.txt");
  // Three were asked for; one has no changes any more.
  assert.deepEqual(store.state.review, { asked: 3, shown: 2 });

  await store.load();
  assert.deepEqual(names(store), ["s:b.txt", "u:c.txt"]);

  await store.review(null);
  assert.deepEqual(names(store), ["s:b.txt", "u:a.txt", "u:c.txt", "u:d.txt"]);
  assert.equal(store.state.review, null);
});

test("a review of files that no longer have changes shows an empty list and says how many were asked", async () => {
  const { sidecar } = fake({ "a.txt": "unstaged" });
  const store = new ChangesStore(sidecar, ROOT);
  const first = await store.review(["x.txt"]);
  assert.equal(first, null);
  assert.deepEqual(names(store), []);
  assert.deepEqual(store.state.review, { asked: 1, shown: 0 });
});

test("with changelists the rows are grouped by list, move to another, and a discard unstages first", async () => {
  const lists: Changelists = {
    enabled: true,
    active: 1,
    lists: [
      { id: 0, name: "Default", description: "", draft: "", files: [{ path: "b.txt" }] },
      { id: 1, name: "Keys", description: "", draft: "", files: [] },
    ],
  };
  const { sidecar, calls } = fake({ "a.txt": "unstaged", "b.txt": "staged" }, { lists });
  const store = new ChangesStore(sidecar, ROOT);
  await store.load();
  assert.deepEqual(
    store.state.rows.map((r) => `${r.listId}:${r.section}:${r.name}`),
    ["0:list:b.txt", "1:list:a.txt"],
    "a file no list knows yet shows in the active one",
  );

  await store.toggle();
  assert.equal(
    calls.some((c) => c.method === "graft.stage" || c.method === "graft.unstage"),
    false,
  );

  await store.moveToList(store.state.rows[1]?.key ?? "", 0);
  assert.deepEqual(calls.find((c) => c.method === "graft.changelists.move")?.params, {
    root: ROOT,
    files: [{ path: "a.txt" }],
    to: 0,
  });

  await store.discardList(0);
  const writes = calls.filter((c) => c.method === "graft.unstage" || c.method === "graft.discard");
  assert.deepEqual(
    writes.map((c) => c.method),
    ["graft.unstage", "graft.discard"],
  );
});

test("the actions of the log are named in words", () => {
  assert.equal(actionName("graft.changelists.commit"), "commit");
  assert.equal(actionName("graft.something.new"), "last action");
  assert.equal(actionName(undefined), null);
});
