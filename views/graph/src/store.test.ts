// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { DetailsResult, GraftMethods, GraphRow, Snapshot } from "@srctool/graft-protocol";
import { RpcFailure, type Sidecar } from "@srctool/graft-shared";
import { CHUNK } from "./geometry.ts";
import { filterOf, GraphStore, NO_FILTERS } from "./store.ts";

const ROOT = "croft://local/p/";

const rowAt = (index: number): GraphRow => ({
  index,
  hash: `h${index}`,
  parents: [`h${index + 1}`],
  lane: 0,
  color: 0,
  width: index % 7 === 0 ? 3 : 1,
  edges: [],
  refs: [],
  subject: `commit ${index}`,
  author: { name: "Ada", email: "ada@example.com", type: "person" },
  authorTime: 1_700_000_000 + index,
  committer: "Ada",
  committerTime: 1_700_000_000 + index,
});

const details = (hash: string): DetailsResult => ({
  id: hash,
  parents: [],
  author: { name: "Ada", email: "ada@example.com", time: 1_700_000_000, offsetMinutes: 0 },
  committer: { name: "Ada", email: "ada@example.com", time: 1_700_000_000, offsetMinutes: 0 },
  signature: "none",
  trailers: [],
  subject: `subject of ${hash}`,
  message: `subject of ${hash}\n`,
  files: [],
});

interface Fake {
  sidecar: Sidecar;
  graph: { from: number; count: number }[];
  details: string[];
  total: number;
  refsVersion: number;
  snapshots: number;
  failGraph: boolean;
  /** Holds each details answer until released. */
  holdDetails: boolean;
  release: (() => void)[];
}

function fake(total: number): Fake {
  const state: Fake = {
    graph: [],
    details: [],
    total,
    refsVersion: 1,
    snapshots: 0,
    failGraph: false,
    holdDetails: false,
    release: [],
    sidecar: {
      async call<M extends keyof GraftMethods>(method: M, params: GraftMethods[M]["params"]) {
        if (method === "graft.graph") {
          const { from = 0, count } = params as { from?: number; count: number };
          state.graph.push({ from, count });
          if (state.failGraph)
            throw new RpcFailure(-32019, "Git couldn't read the history.", { code: "GIT-X-LOG-FAIL" });
          const rows = Array.from({ length: Math.max(0, Math.min(count, state.total - from)) }, (_, i) =>
            rowAt(from + i),
          );
          return { rows, runs: [], total: state.total, complete: true } as GraftMethods[M]["result"];
        }
        if (method === "graft.snapshot") {
          state.snapshots += 1;
          return { refsVersion: state.refsVersion } as Snapshot as GraftMethods[M]["result"];
        }
        if (method === "graft.commit.details") {
          const { hash } = params as { hash: string };
          state.details.push(hash);
          if (state.holdDetails) await new Promise<void>((done) => state.release.push(done));
          return details(hash) as GraftMethods[M]["result"];
        }
        throw new Error(`unexpected ${method}`);
      },
    },
  };
  return state;
}

test("load reads the first window and the total", async () => {
  const f = fake(450);
  const store = new GraphStore(f.sidecar, ROOT);
  await store.load();
  assert.equal(store.state.phase, "ready");
  assert.equal(store.state.total, 450);
  assert.deepEqual(f.graph, [{ from: 0, count: CHUNK }]);
  assert.equal(store.row(5)?.subject, "commit 5");
  assert.equal(store.row(CHUNK + 1), undefined, "other windows wait until they are shown");
  assert.equal(store.state.widest, 3);
});

test("ensure loads the shown windows and one on each side, once", async () => {
  const f = fake(1000);
  const store = new GraphStore(f.sidecar, ROOT);
  await store.load();
  f.graph.length = 0;
  await store.ensure({ first: 450, last: 470 });
  assert.deepEqual(
    f.graph.map((g) => g.from).sort((a, b) => a - b),
    [200, 400, 600],
  );
  await store.ensure({ first: 450, last: 470 });
  assert.equal(f.graph.length, 3, "windows already held are not asked for again");
  assert.equal(store.row(455)?.hash, "h455");
});

test("two asks for the same window share one request", async () => {
  const f = fake(1000);
  const store = new GraphStore(f.sidecar, ROOT);
  await store.load();
  f.graph.length = 0;
  await Promise.all([store.ensure({ first: 500, last: 510 }), store.ensure({ first: 500, last: 510 })]);
  assert.equal(f.graph.filter((g) => g.from === 400).length, 1);
});

test("a failed first window shows the problem with its code; a later load recovers", async () => {
  const f = fake(10);
  f.failGraph = true;
  const store = new GraphStore(f.sidecar, ROOT);
  await store.load();
  assert.equal(store.state.phase, "failed");
  assert.equal(store.state.failure?.code, "GIT-X-LOG-FAIL");
  f.failGraph = false;
  await store.load();
  assert.equal(store.state.phase, "ready");
  assert.equal(store.state.failure, null);
});

test("an empty history is ready with no rows", async () => {
  const store = new GraphStore(fake(0).sidecar, ROOT);
  await store.load();
  assert.equal(store.state.phase, "ready");
  assert.equal(store.state.total, 0);
  await store.move("next");
  assert.equal(store.state.selected, null);
});

test("selecting a row reads its details", async () => {
  const f = fake(30);
  const store = new GraphStore(f.sidecar, ROOT);
  await store.load();
  await store.select(4);
  assert.equal(store.state.selected, 4);
  assert.equal(store.state.details.phase, "ready");
  assert.deepEqual(f.details, ["h4"]);
  const shown = store.state.details;
  assert.ok(shown.phase === "ready" && shown.commit.subject === "subject of h4");
});

test("an answer for a commit the selection left is dropped", async () => {
  const f = fake(30);
  f.holdDetails = true;
  const store = new GraphStore(f.sidecar, ROOT);
  await store.load();
  const first = store.select(1);
  const second = store.select(2);
  await new Promise((r) => setTimeout(r, 0));
  f.release[1]?.(); // the answer for h2 arrives first
  await second;
  f.release[0]?.(); // then the late one for h1
  await first;
  const d = store.state.details;
  assert.ok(d.phase === "ready" && d.hash === "h2", "the late answer did not replace the newer one");
});

test("the keyboard moves: next, previous, first, last, and by page; the ends stop", async () => {
  const f = fake(100);
  const store = new GraphStore(f.sidecar, ROOT, { page: () => 11 });
  await store.load();
  await store.move("next");
  assert.equal(store.state.selected, 0, "from nothing, next lands on the first row");
  await store.move("previous");
  assert.equal(store.state.selected, 0);
  await store.move("pageDown");
  assert.equal(store.state.selected, 10, "a page is one row less than the rows shown");
  await store.move("pageUp");
  assert.equal(store.state.selected, 0);
  await store.move("last");
  assert.equal(store.state.selected, 99);
  assert.equal(store.row(99)?.hash, "h99", "the window of the last row was loaded to select it");
  await store.move("next");
  assert.equal(store.state.selected, 99);
  await store.move("first");
  assert.equal(store.state.selected, 0);
});

test("a reload keeps the selected commit when it is still in the first window", async () => {
  const f = fake(100);
  const store = new GraphStore(f.sidecar, ROOT);
  await store.load();
  await store.select(7);
  await store.load();
  assert.equal(store.state.selected, 7);
  assert.equal(store.state.details.phase, "ready", "its details stay");
  f.total = 0;
  await store.load();
  assert.equal(store.state.selected, null);
  assert.equal(store.state.details.phase, "none");
});

test("selectHash finds a loaded commit", async () => {
  const f = fake(100);
  const store = new GraphStore(f.sidecar, ROOT);
  await store.load();
  assert.equal(await store.selectHash("h12"), true);
  assert.equal(store.state.selected, 12);
  assert.equal(await store.selectHash("nope"), false);
});

test("a failed details read shows the problem and Retry reads again", async () => {
  const f = fake(10);
  const store = new GraphStore(f.sidecar, ROOT);
  await store.load();
  const original = f.sidecar.call.bind(f.sidecar);
  let fail = true;
  f.sidecar.call = (async (method: keyof GraftMethods, params: never) => {
    if (method === "graft.commit.details" && fail)
      throw new RpcFailure(-32019, "No such commit.", { code: "GIT-X-SHOW-FAIL" });
    return original(method, params);
  }) as Sidecar["call"];
  await store.select(2);
  const bad = store.state.details;
  assert.ok(bad.phase === "failed" && bad.problem.code === "GIT-X-SHOW-FAIL");
  fail = false;
  await store.retryDetails();
  assert.equal(store.state.details.phase, "ready");
});

test("windows far from the view are dropped past the limit", async () => {
  const f = fake(CHUNK * 130);
  const store = new GraphStore(f.sidecar, ROOT);
  await store.load();
  for (let c = 1; c < 125; c += 3) await store.ensure({ first: c * CHUNK, last: c * CHUNK });
  await store.ensure({ first: 124 * CHUNK, last: 124 * CHUNK + 5 });
  assert.equal(store.row(124 * CHUNK + 2)?.hash, `h${124 * CHUNK + 2}`);
  assert.equal(store.row(2), undefined, "the oldest window, far from the view, was dropped");
});

test("a selection made while the history is being read again is kept", async () => {
  const f = fake(50);
  const store = new GraphStore(f.sidecar, ROOT);
  await store.load();
  const reload = store.load();
  await store.select(3); // the user clicks while the answer is on its way
  await reload;
  assert.equal(store.state.selected, 3);
  assert.equal(store.state.details.phase, "ready");
});

test("coming back reads the history again only when a ref moved", async () => {
  const f = fake(50);
  const store = new GraphStore(f.sidecar, ROOT);
  await store.load();
  f.graph.length = 0;
  await store.refreshIfStale();
  assert.equal(f.graph.length, 0, "nothing moved: the same rows stay");
  f.refsVersion = 2;
  await store.refreshIfStale();
  assert.equal(f.graph.length, 1);
  await store.refreshIfStale();
  assert.equal(f.graph.length, 1, "and the new version is remembered");
});

test("the filters become what graft.graph takes: solo wins over the current branch, remotes are a pattern", () => {
  assert.equal(filterOf(NO_FILTERS), undefined);
  assert.deepEqual(filterOf({ ...NO_FILTERS, currentOnly: true, hideRemotes: true }), {
    refs: ["HEAD"],
    hidden: ["refs/remotes/*"],
    firstParent: false,
  });
  assert.deepEqual(filterOf({ ...NO_FILTERS, currentOnly: true, solo: ["refs/heads/a"] })?.refs, ["refs/heads/a"]);
});
