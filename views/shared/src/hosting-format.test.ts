// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { ChangeRequest } from "@srctool/graft-protocol";
import {
  checksLabel,
  checksTone,
  durationLabel,
  relativeTime,
  resetText,
  reviewLabel,
  rowLabel,
  stateLabel,
} from "./hosting-format.ts";

const NOW = Date.parse("2026-12-22T12:00:00Z");

test("a time is said as how long ago it was", () => {
  const ago = (seconds: number) => relativeTime(new Date(NOW - seconds * 1000).toISOString(), NOW);
  assert.equal(ago(5), "just now");
  assert.equal(ago(50), "1 minute ago");
  assert.equal(ago(5 * 60), "5 minutes ago");
  assert.equal(ago(3600), "1 hour ago");
  assert.equal(ago(3 * 3600), "3 hours ago");
  assert.equal(ago(26 * 3600), "1 day ago");
  assert.equal(ago(40 * 24 * 3600), "1 month ago");
  assert.equal(ago(800 * 24 * 3600), "2 years ago");
  assert.equal(relativeTime(new Date(NOW + 60_000).toISOString(), NOW), "just now", "a time ahead of the clock");
  assert.equal(relativeTime("not a time", NOW), "not a time");
});

test("checks have a word and a tone", () => {
  assert.equal(checksLabel(null), "No checks");
  assert.equal(checksLabel("success"), "Checks passed");
  assert.equal(checksLabel("failure"), "Checks failed");
  assert.equal(checksLabel("running"), "Checks running");
  assert.equal(checksTone("success"), "pass");
  assert.equal(checksTone("failure"), "fail");
  assert.equal(checksTone("queued"), "wait");
  assert.equal(checksTone("neutral"), "none");
  assert.equal(checksTone(null), "none");
});

const pull = (over: Partial<ChangeRequest> = {}): ChangeRequest => ({
  number: 7,
  title: "Add preview",
  state: "open",
  draft: false,
  author: { login: "wiki", avatarUrl: null },
  headRef: "feat/x",
  baseRef: "main",
  headSha: null,
  headRepo: null,
  labels: [],
  comments: 1,
  review: "approved",
  checks: { state: "success" },
  createdAt: "2026-12-21T12:00:00Z",
  updatedAt: "2026-12-22T09:00:00Z",
  url: "https://github.com/srctool/graft/pull/7",
  ...over,
});

test("a row reads out in one sentence", () => {
  assert.equal(
    rowLabel(pull(), NOW),
    "#7 Add preview, Open, by wiki, feat/x into main, Checks passed, Approved, 1 comment, updated 3 hours ago",
  );
  assert.equal(
    rowLabel(pull({ draft: true, author: null, review: "none", checks: null, comments: 0 }), NOW),
    "#7 Add preview, Draft, feat/x into main, No checks, 0 comments, updated 3 hours ago",
  );
});

test("the state and the review have their words", () => {
  assert.equal(stateLabel(pull({ state: "merged" })), "Merged");
  assert.equal(stateLabel(pull({ state: "closed" })), "Closed");
  assert.equal(stateLabel(pull({ draft: true })), "Draft");
  assert.equal(reviewLabel("changesRequested"), "Changes requested");
  assert.equal(reviewLabel("none"), null);
});

test("a rate limit says when it renews", () => {
  assert.equal(resetText(null, NOW), "It renews within the hour.");
  assert.equal(resetText(NOW / 1000 + 30, NOW), "It renews in a minute.");
  assert.equal(resetText(NOW / 1000 + 12 * 60, NOW), "It renews in 12 minutes.");
});

test("a check's duration reads in seconds, minutes or hours, and is empty while it runs", () => {
  const at = (seconds: number) => new Date(seconds * 1000).toISOString();
  assert.equal(durationLabel(at(0), at(45)), "45 s");
  assert.equal(durationLabel(at(0), at(185)), "3 min 5 s");
  assert.equal(durationLabel(at(0), at(120)), "2 min");
  assert.equal(durationLabel(at(0), at(3720)), "1 h 2 min");
  assert.equal(durationLabel(at(0), null), "");
  assert.equal(durationLabel(null, at(1)), "");
});
