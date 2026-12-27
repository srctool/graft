// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import { filterOfPayload, refsStateOf, revealOf, showOf } from "./link.ts";

test("a reveal names a root, a ref and a commit, or is not one", () => {
  const reveal = { root: "croft://local/p/", ref: "refs/heads/main", hash: "abc" };
  assert.deepEqual(revealOf({ ...reveal, extra: 1 }), reveal);
  assert.equal(revealOf({ ...reveal, hash: 1 }), null);
  assert.equal(revealOf({ root: reveal.root }), null);
  assert.equal(revealOf(null), null);
});

test("a show names a page or a pull request's number, or is not one", () => {
  const root = "croft://local/p/";
  assert.deepEqual(showOf({ root, uri: `${root}?pulls=open` }), { root, uri: `${root}?pulls=open` });
  assert.deepEqual(showOf({ root, pull: 3 }), { root, pull: 3 });
  assert.equal(showOf({ root, pull: -1 }), null);
  assert.equal(showOf({ root, pull: "3" }), null);
  assert.equal(showOf({ uri: "x" }), null);
});

test("a filter with both lists sets them, one with none asks, and anything else is neither", () => {
  const set = { root: "r", solo: ["refs/heads/a"], hidden: [] };
  assert.deepEqual(filterOfPayload(set), set);
  assert.deepEqual(filterOfPayload({ root: "r" }), { root: "r" });
  assert.equal(filterOfPayload({ root: "r", solo: [1], hidden: [] }), null);
  assert.equal(filterOfPayload({ root: "r", solo: [] }), null);
  assert.equal(refsStateOf({ root: "r" }), null);
});
