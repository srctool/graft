// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import {
  diffUri,
  parseDiffUri,
  parseIssueUri,
  parseListUri,
  parsePullUri,
  parseReviewUri,
  reviewUri,
} from "./target.ts";

const ROOT = "croft://local/p/";

test("a diff URI round-trips path, side and bytes", () => {
  const uri = diffUri(ROOT, { path: "src/my file.rs" }, "index");
  assert.equal(uri, "croft://local/p/src/my%20file.rs?side=index");
  assert.deepEqual(parseDiffUri(uri), { root: ROOT, path: "src/my file.rs", side: "index" });
  const bytes = diffUri(ROOT, { path: "café", pathB64: "Y2Fm6Q==" }, "worktree");
  assert.deepEqual(parseDiffUri(bytes), { root: ROOT, path: "café", pathB64: "Y2Fm6Q==", side: "worktree" });
});

test("no side means the working tree; a commit hash is a commit side", () => {
  assert.equal(parseDiffUri("croft://local/p/a.txt")?.side, "worktree");
  assert.deepEqual(parseDiffUri("croft://local/p/a.txt?side=0a1b2c3d")?.side, { commit: "0a1b2c3d" });
});

test("anything else is not a diff target", () => {
  assert.equal(parseDiffUri("file:///tmp/a.txt"), null);
  assert.equal(parseDiffUri("croft://local/p/"), null);
  assert.equal(parseDiffUri("croft://local/p/a.txt?side=nonsense"), null);
  assert.equal(parseDiffUri("not a uri"), null);
});

test("a file in a submodule names the submodule's folder, and the target's root includes it", () => {
  const uri = diffUri(ROOT, { path: "src/in.rs" }, "worktree", "libs/my x");
  assert.equal(uri, "croft://local/p/src/in.rs?side=worktree&folder=libs%2Fmy+x");
  assert.deepEqual(parseDiffUri(uri), { root: "croft://local/p/libs/my%20x", path: "src/in.rs", side: "worktree" });
});

test("an untracked file is marked in the URI", () => {
  const uri = diffUri(ROOT, { path: "new.txt" }, "worktree", "", true);
  assert.equal(uri, "croft://local/p/new.txt?side=worktree&untracked=1");
  assert.equal(parseDiffUri(uri)?.untracked, true);
  assert.equal(parseDiffUri("croft://local/p/new.txt?side=worktree")?.untracked, undefined);
});

test("a review URI carries a chat's files and is not a diff of one file", () => {
  const uri = reviewUri(ROOT, ["a.rs", "src/my file.rs", "libs/sub/x.rs"]);
  assert.equal(uri, "croft://local/p/?review=a.rs&review=src%2Fmy+file.rs&review=libs%2Fsub%2Fx.rs");
  assert.deepEqual(parseReviewUri(uri), { root: ROOT, paths: ["a.rs", "src/my file.rs", "libs/sub/x.rs"] });
  assert.equal(parseDiffUri(uri), null);
});

test("anything else is not a review", () => {
  assert.equal(parseReviewUri("croft://local/p/"), null);
  assert.equal(parseReviewUri("croft://local/p/?review="), null);
  assert.equal(parseReviewUri("croft://local/p/a.txt?review=a.txt"), null);
  assert.equal(parseReviewUri("file:///tmp/?review=a"), null);
  assert.equal(parseReviewUri("nope"), null);
});

test("a file URI from another sprout, with no query, is a diff of the working tree", () => {
  assert.deepEqual(parseDiffUri("croft://local/p/src/a.rs"), { root: ROOT, path: "src/a.rs", side: "worktree" });
});

test("a pull request URI is the project root with a number, and nothing else", () => {
  assert.deepEqual(parsePullUri("croft://local/p/?pull=12"), { root: ROOT, number: 12 });
  for (const uri of [
    "croft://local/p/?pull=0",
    "croft://local/p/?pull=abc",
    "croft://local/p/?pull=-1",
    "croft://local/p/a.txt?pull=1",
    "croft://local/p/",
    "croft://local/?pull=1",
    "https://github.com/a/b/pull/1",
    "not a uri",
  ]) {
    assert.equal(parsePullUri(uri), null, uri);
  }
  assert.equal(parseDiffUri("croft://local/p/?pull=12"), null, "the diff opener leaves it alone");
  assert.equal(parseReviewUri("croft://local/p/?pull=12"), null, "so does the review opener");
});

test("an issue URI is the root with ?issue=, and not a pull request's", () => {
  assert.deepEqual(parseIssueUri("croft://local/p/?issue=5"), { root: "croft://local/p/", number: 5 });
  assert.equal(parseIssueUri("croft://local/p/?pull=5"), null);
  assert.equal(parsePullUri("croft://local/p/?issue=5"), null);
  assert.equal(parseIssueUri("croft://local/p/?issue=0"), null);
});

test("a list URI is the project root asking for pull requests or issues", () => {
  assert.equal(parseListUri("croft://local/p/?pulls=open"), "pulls");
  assert.equal(parseListUri("croft://local/p/?issues=open"), "issues");
  for (const uri of [
    "croft://local/p/?pull=1",
    "croft://local/p/",
    "croft://local/p/a?pulls=open",
    "x",
    "https://a/?pulls=open",
  ]) {
    assert.equal(parseListUri(uri), null, uri);
  }
});
