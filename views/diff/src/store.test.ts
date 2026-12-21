// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { DiffLine, DiffResult, GraftMethods } from "@srctool/graft-protocol";
import { RpcFailure, type Sidecar, type Target } from "@srctool/graft-shared";
import { CONTEXT, DiffStore } from "./store.ts";

type Call = { method: string; params: Record<string, unknown> };

const L = (
  id: string | null,
  kind: DiffLine["kind"],
  text: string,
  oldNo: number | null,
  newNo: number | null,
): DiffLine => ({
  id,
  kind,
  oldNo,
  newNo,
  text,
  noNewline: false,
});

const RESULT: DiffResult = {
  binary: false,
  tooLarge: false,
  hunks: [
    {
      id: "h1",
      header: "@@ -1,3 +1,3 @@",
      oldStart: 1,
      oldCount: 3,
      newStart: 1,
      newCount: 3,
      section: "",
      lines: [L("a", "removed", "one", 1, null), L("b", "added", "ONE", null, 1), L(null, "context", "two", 2, 2)],
    },
    {
      id: "h2",
      header: "@@ -20,2 +20,3 @@",
      oldStart: 20,
      oldCount: 2,
      newStart: 20,
      newCount: 3,
      section: "",
      lines: [L(null, "context", "x", 20, 20), L("c", "added", "y", null, 21), L("d", "added", "z", null, 22)],
    },
  ],
};

function fake(result: DiffResult | (() => DiffResult | Error)) {
  const calls: Call[] = [];
  const sidecar: Sidecar = {
    async call<M extends keyof GraftMethods>(
      method: M,
      params: GraftMethods[M]["params"],
    ): Promise<GraftMethods[M]["result"]> {
      calls.push({ method, params: params as unknown as Record<string, unknown> });
      const out = (value: unknown) => value as GraftMethods[M]["result"];
      if (method === "graft.open") return out({ sessionId: "s", isRepo: true, gitVersion: "2.54.0", snapshot: null });
      if (method === "graft.diff") {
        const r = typeof result === "function" ? result() : result;
        if (r instanceof Error) throw r;
        return out(r);
      }
      return out({ statusVersion: 1 });
    },
  };
  return { sidecar, calls };
}

const WORKTREE: Target = { root: "croft://local/p/", path: "f.txt", side: "worktree" };
const stages = (calls: Call[]) => calls.filter((c) => c.method === "graft.stage" || c.method === "graft.unstage");

test("show opens the session once and reads the diff with the context the stage calls will use", async () => {
  const { sidecar, calls } = fake(RESULT);
  const store = new DiffStore(sidecar);
  await store.show(WORKTREE);
  await store.show(WORKTREE);
  assert.equal(calls.filter((c) => c.method === "graft.open").length, 1);
  assert.deepEqual(calls.find((c) => c.method === "graft.diff")?.params, {
    root: WORKTREE.root,
    path: "f.txt",
    side: "worktree",
    context: CONTEXT,
  });
  assert.equal(store.state.phase, "ready");
  assert.equal(store.state.rows.length, 8);
  assert.equal(store.state.rows.filter((r) => r.kind === "hunk").length, 2);
});

test("a path that is not UTF-8 is sent as its bytes", async () => {
  const { sidecar, calls } = fake(RESULT);
  await new DiffStore(sidecar).show({ ...WORKTREE, path: "café", pathB64: "Y2Fm6Q==" });
  const params = calls.find((c) => c.method === "graft.diff")?.params;
  assert.equal(params?.pathB64, "Y2Fm6Q==");
  assert.equal("path" in (params ?? {}), false);
});

test("Enter with nothing picked stages the hunk under the cursor", async () => {
  const { sidecar, calls } = fake(RESULT);
  const store = new DiffStore(sidecar);
  await store.show(WORKTREE);
  store.moveHunk(1);
  await store.apply();
  const [call] = stages(calls);
  assert.equal(call?.method, "graft.stage");
  assert.deepEqual(call?.params, {
    root: WORKTREE.root,
    selection: [{ path: "f.txt", hunks: ["h2"] }],
    context: CONTEXT,
  });
  assert.match(store.state.notice ?? "", /Staged hunk 2/);
});

test("Space picks lines, Enter stages exactly those, and the picks are cleared by the reload", async () => {
  const { sidecar, calls } = fake(RESULT);
  const store = new DiffStore(sidecar);
  await store.show(WORKTREE);
  store.move("next"); // a: removed "one"
  store.toggleSelect();
  store.move("next", 5); // c: added "y"
  store.toggleSelect();
  assert.deepEqual([...store.state.selected].sort(), ["a", "c"]);
  await store.apply();
  const [call] = stages(calls);
  assert.deepEqual((call?.params.selection as { lines: string[] }[] | undefined)?.[0]?.lines.sort(), ["a", "c"]);
  assert.equal(store.state.selected.size, 0);
  assert.match(store.state.notice ?? "", /Staged 2 lines/);
});

test("Space on a hunk header picks the whole hunk and again drops it; a context line picks nothing", async () => {
  const { sidecar } = fake(RESULT);
  const store = new DiffStore(sidecar);
  await store.show(WORKTREE);
  store.toggleSelect();
  assert.deepEqual([...store.state.selected].sort(), ["a", "b"]);
  store.toggleSelect();
  assert.equal(store.state.selected.size, 0);
  store.move("last");
  store.move("previous");
  store.toggleSelect();
  assert.equal(store.state.selected.size, 1);
  store.move("first");
  store.move("next", 3);
  const before = store.state.selected.size;
  store.toggleSelect();
  assert.equal(store.state.selected.size, before, "row 3 is context");
});

test("on the staged side the same keys unstage", async () => {
  const { sidecar, calls } = fake(RESULT);
  const store = new DiffStore(sidecar);
  await store.show({ ...WORKTREE, side: "index" });
  await store.apply();
  assert.equal(stages(calls)[0]?.method, "graft.unstage");
  assert.match(store.state.notice ?? "", /Unstaged hunk 1/);
});

test("a commit's diff is read only: nothing is picked and nothing is sent", async () => {
  const { sidecar, calls } = fake(RESULT);
  const store = new DiffStore(sidecar);
  await store.show({ ...WORKTREE, side: { commit: "0a1b2c3d" } });
  store.toggleSelect();
  await store.apply();
  assert.equal(store.state.selected.size, 0);
  assert.equal(stages(calls).length, 0);
});

test("changing the layout keeps the cursor on the same hunk and the same line", async () => {
  const { sidecar } = fake(RESULT);
  const store = new DiffStore(sidecar);
  await store.show(WORKTREE);
  store.moveHunk(1);
  store.move("next", 2); // "y", added line in hunk 2
  const here = store.state.rows[store.state.cursor];
  store.setMode("split");
  const there = store.state.rows[store.state.cursor];
  assert.equal(there?.hunkIndex, 1);
  assert.equal(there?.kind === "line" && there.right?.text, here?.kind === "line" && here.left?.text);
  store.setMode("unified");
  assert.equal(store.state.mode, "unified");
});

test("a failure keeps its code and git's output, and a failed stage keeps the diff on screen", async () => {
  let fail = true;
  const { sidecar } = fake(() =>
    fail
      ? new RpcFailure(-32019, "Git couldn't read the diff.", { code: "GIT-X-RUN-FAIL", detail: "exit 128" })
      : RESULT,
  );
  const store = new DiffStore(sidecar);
  await store.show(WORKTREE);
  assert.equal(store.state.phase, "failed");
  assert.equal(store.state.failure?.code, "GIT-X-RUN-FAIL");
  assert.equal(store.state.failure?.detail, "exit 128");
  fail = false;
  await store.reload();
  assert.equal(store.state.phase, "ready");

  const stale: Sidecar = {
    call: async (method, params) => {
      if (method === "graft.stage")
        throw new RpcFailure(-32003, "That change is out of date.", { code: "GIT-S-STAGE-STALE" });
      return sidecar.call(method, params);
    },
  };
  const again = new DiffStore(stale);
  await again.show(WORKTREE);
  await again.apply();
  assert.equal(again.state.phase, "ready");
  assert.equal(again.state.actionError?.code, "GIT-S-STAGE-STALE");
});

test("a binary or too large file has no rows", async () => {
  const { sidecar } = fake({ hunks: [], binary: true, tooLarge: false });
  const store = new DiffStore(sidecar);
  await store.show(WORKTREE);
  assert.equal(store.state.rows.length, 0);
  assert.equal(store.state.result?.binary, true);
});

test("a reload that finds the same diff keeps the picked lines (the window gaining focus reloads)", async () => {
  const { sidecar } = fake(RESULT);
  const store = new DiffStore(sidecar);
  await store.show(WORKTREE);
  store.move("next");
  store.toggleSelect();
  const rows = store.state.rows;
  await store.reload();
  assert.deepEqual([...store.state.selected], ["a"]);
  assert.equal(store.state.rows, rows);
});

test("Stage file stages an untracked file as a whole and then shows it on the staged side", async () => {
  const { sidecar, calls } = fake(RESULT);
  const store = new DiffStore(sidecar);
  await store.show({ ...WORKTREE, untracked: true });
  await store.stageFile();
  assert.deepEqual(stages(calls)[0]?.params.selection, [{ path: "f.txt" }]);
  assert.equal(store.state.target?.side, "index");
  assert.equal(store.state.target?.untracked, undefined);
  assert.equal(store.state.phase, "ready");
  assert.match(store.state.notice ?? "", /Staged f\.txt/);
});

test("a file another sprout opens that git doesn't track yet is found out, so the view can say so", async () => {
  const empty: DiffResult = { hunks: [], binary: false, tooLarge: false };
  const calls: string[] = [];
  const sidecar: Sidecar = {
    async call<M extends keyof GraftMethods>(method: M): Promise<GraftMethods[M]["result"]> {
      calls.push(method);
      const out = (value: unknown) => value as GraftMethods[M]["result"];
      if (method === "graft.open") return out({ sessionId: "s", isRepo: true, gitVersion: "2.54.0", snapshot: null });
      if (method === "graft.diff") return out(empty);
      return out({
        statusVersion: 1,
        groups: [
          {
            root: "",
            files: [
              { path: "f.txt", index: null, worktree: null, untracked: true, conflict: null, submodule: null },
              { path: "g.txt", index: null, worktree: "modified", untracked: false, conflict: null, submodule: null },
            ],
          },
        ],
      });
    },
  };
  const store = new DiffStore(sidecar);
  await store.show(WORKTREE);
  assert.equal(store.state.target?.untracked, true);
  await store.show({ ...WORKTREE, path: "g.txt" });
  assert.equal(store.state.target?.untracked, undefined);
  // The staged side has no such question.
  calls.length = 0;
  await store.show({ ...WORKTREE, side: "index" });
  assert.equal(calls.includes("graft.status"), false);
});
