// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { PullDetailResult } from "@srctool/graft-protocol";
import { eventText, headline, isGithubUrl, mergeText, reviewVerdict, statusLetter } from "./format.ts";

const detail = (
  over: Partial<PullDetailResult["request"]> = {},
  mergeable: PullDetailResult["mergeable"] = "unknown",
) =>
  ({
    request: {
      author: { login: "wiki", avatarUrl: null },
      headRef: "feat/x",
      baseRef: "main",
      headRepo: null,
      state: "open",
      draft: false,
      ...over,
    },
    mergeable,
    commits: 1,
  }) as PullDetailResult;

test("the headline says who, how many commits, from where into where", () => {
  assert.equal(headline(detail()), "wiki wants to merge 1 commit from feat/x into main");
  assert.equal(
    headline(detail({ state: "closed", headRepo: { host: "github.com", owner: "o", name: "r" }, author: null })),
    "Someone wanted to merge 1 commit from o:feat/x into main",
  );
});

test("the merge line follows state, draft and mergeability", () => {
  assert.equal(mergeText(detail({}, "mergeable")), "No conflicts with the base branch.");
  assert.equal(mergeText(detail({}, "conflicting")), "This branch has conflicts that must be resolved.");
  assert.equal(mergeText(detail({ draft: true }, "mergeable")), "This is still a draft.");
  assert.equal(mergeText(detail({ state: "merged" }, "unknown")), "This pull request is merged.");
  assert.equal(mergeText(detail()), "GitHub is still checking whether it can be merged.");
});

test("events, verdicts and file letters have their words", () => {
  const event = (name: "labeled" | "closed", text: string | null) =>
    eventText({ kind: "event", actor: { login: "a", avatarUrl: null }, event: name, detail: text, createdAt: "" });
  assert.equal(event("labeled", "ui"), "a added the label ui");
  assert.equal(event("closed", null), "a closed this");
  assert.equal(reviewVerdict("changesRequested"), "requested changes");
  assert.equal(statusLetter("removed"), "D");
  assert.equal(isGithubUrl("https://github.com/a/b/pull/1"), true);
  assert.equal(isGithubUrl("https://github.com.evil.example/a"), false);
});
