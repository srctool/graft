// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { DiffLine, DiffResult, GraftMethods } from "@srctool/graft-protocol";
import { RpcFailure, type Sidecar, type Target } from "@srctool/graft-shared";
import { CONTEXT, DiffStore, isMarkdown } from "./store.ts";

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

type Files = Record<string, string | RpcFailure>;

function fake(result: DiffResult | (() => DiffResult | Error), files: Files = {}) {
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
      if (method === "graft.file") {
        const p = params as { side: unknown };
        const side = typeof p.side === "string" ? p.side : JSON.stringify(p.side);
        const file = files[side];
        if (file === undefined) throw new RpcFailure(-32002, "no file", { code: "GIT-R-FILE-NOTFOUND" });
        if (file instanceof RpcFailure) throw file;
        return out({ text: file, size: file.length });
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

const README: Target = { root: "croft://local/p/", path: "docs/README.md", side: "worktree" };
const fileCalls = (calls: Call[]) => calls.filter((c) => c.method === "graft.file");

test("only Markdown files have a preview", () => {
  for (const path of ["a.md", "docs/A.MD", "x.markdown", "y.mdx"]) {
    assert.equal(isMarkdown({ ...WORKTREE, path }), true, path);
  }
  for (const path of ["a.txt", "md", "notes.md.bak", "a.mdc", "README"]) {
    assert.equal(isMarkdown({ ...WORKTREE, path }), false, path);
  }
  assert.equal(isMarkdown(null), false);
});

test("Diff is the default, and Preview reads the file on the side the diff shows", async () => {
  const { sidecar, calls } = fake(RESULT, { worktree: "# Title\n" });
  const store = new DiffStore(sidecar);
  await store.show(README);
  assert.equal(store.state.view, "diff");
  assert.equal(fileCalls(calls).length, 0, "nothing is read until Preview is asked for");
  await store.setView("preview");
  assert.equal(store.state.view, "preview");
  assert.equal(store.state.preview.phase, "ready");
  assert.equal(store.state.preview.text, "# Title\n");
  assert.deepEqual(fileCalls(calls)[0]?.params, { root: README.root, path: "docs/README.md", side: "worktree" });
  await store.cycleView();
  assert.equal(store.state.view, "changes");
  await store.cycleView();
  assert.equal(store.state.view, "diff");
});

test("a new file has nothing to mark against, so the keys go from Preview back to Diff", async () => {
  const created = { ...RESULT, hunks: RESULT.hunks.slice(0, 1).map((hunk) => ({ ...hunk, oldStart: 0, oldCount: 0 })) };
  const { sidecar } = fake(created, { worktree: "new\n" });
  const store = new DiffStore(sidecar);
  await store.show(README);
  await store.cycleView();
  assert.equal(store.markable, false);
  await store.cycleView();
  assert.equal(store.state.view, "diff");
});

test("each side reads its own version: staged and a commit", async () => {
  const files = { index: "staged", '{"commit":"abc1234"}': "committed" };
  const { sidecar } = fake(RESULT, files);
  const store = new DiffStore(sidecar);
  await store.show({ ...README, side: "index" });
  await store.setView("preview");
  assert.equal(store.state.preview.text, "staged");
  await store.show({ ...README, side: { commit: "abc1234" } });
  assert.equal(store.state.preview.text, "committed");
});

test("a file that is not Markdown stays on Diff and reads nothing", async () => {
  const { sidecar, calls } = fake(RESULT, { worktree: "x" });
  const store = new DiffStore(sidecar);
  await store.show(WORKTREE);
  await store.setView("preview");
  assert.equal(store.state.view, "diff");
  assert.equal(fileCalls(calls).length, 0);
  assert.equal(store.previewable, false);
});

test("the choice is kept for the repository and applies to the next Markdown file there", async () => {
  const { sidecar } = fake(RESULT, { worktree: "one" });
  const store = new DiffStore(sidecar);
  await store.show(README);
  await store.setView("preview");
  await store.show({ ...README, path: "other.md" });
  assert.equal(store.state.view, "preview");
  assert.equal(store.state.preview.phase, "ready");
  // A file that is not Markdown shows its diff; the repository's choice is not lost.
  await store.show(WORKTREE);
  assert.equal(store.state.view, "diff");
  await store.show(README);
  assert.equal(store.state.view, "preview");
  // Another repository has its own choice, Diff by default.
  await store.show({ ...README, root: "croft://local/q/" });
  assert.equal(store.state.view, "diff");
  // It survives a saved state.
  const saved = store.views;
  const again = new DiffStore(sidecar);
  again.restoreViews(saved);
  await again.show(README);
  assert.equal(again.state.view, "preview");
});

test("a deleted file shows the version before the change, and says so", async () => {
  const { sidecar, calls } = fake(RESULT, { index: "# old\n" });
  const store = new DiffStore(sidecar);
  await store.show(README);
  await store.setView("preview");
  assert.equal(store.state.preview.text, "# old\n");
  assert.match(store.state.preview.note ?? "", /deleted/);
  assert.deepEqual(
    fileCalls(calls).map((c) => c.params.side),
    ["worktree", "index"],
  );
  // Staged deletion: the version in HEAD. A commit's deletion: the parent.
  const staged = fake(RESULT, { '{"commit":"HEAD"}': "head" });
  const a = new DiffStore(staged.sidecar);
  await a.show({ ...README, side: "index" });
  await a.setView("preview");
  assert.equal(a.state.preview.text, "head");
  const commit = fake(RESULT, { '{"commit":"abc1234^"}': "parent" });
  const b = new DiffStore(commit.sidecar);
  await b.show({ ...README, side: { commit: "abc1234" } });
  await b.setView("preview");
  assert.equal(b.state.preview.text, "parent");
});

test("a file with no text is unavailable with the reason; any other failure can be retried", async () => {
  const notText = new RpcFailure(-32021, "That file is not UTF-8 text.", { code: "GRAFT-S-FILE-NOTTEXT" });
  const { sidecar } = fake(RESULT, { worktree: notText });
  const store = new DiffStore(sidecar);
  await store.show(README);
  await store.setView("preview");
  assert.equal(store.state.preview.phase, "unavailable");
  assert.equal(store.state.preview.problem?.code, "GRAFT-S-FILE-NOTTEXT");
  assert.equal(store.state.phase, "ready", "the diff is still there");

  const broken = new RpcFailure(-32019, "git failed", { code: "GIT-X-RUN-FAIL" });
  const other = new DiffStore(fake(RESULT, { worktree: broken }).sidecar);
  await other.show(README);
  await other.setView("preview");
  assert.equal(other.state.preview.phase, "failed");
});

test("a reload while Preview is shown reads the file again, and keeps the old text meanwhile", async () => {
  let text = "one";
  const { sidecar } = fake(RESULT);
  const reading: Sidecar = {
    async call(method, params) {
      if (method === "graft.file") return { text, size: text.length };
      return sidecar.call(method, params);
    },
  };
  const store = new DiffStore(reading);
  await store.show(README);
  await store.setView("preview");
  text = "two";
  await store.reload();
  assert.equal(store.state.preview.text, "two");
});
