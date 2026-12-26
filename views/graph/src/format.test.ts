// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { CommitFile, GraphRow } from "@srctool/graft-protocol";
import { chipsOf, countsText, dayOf, fileLabel, rowLabel, shortHash, signatureText, timeOf } from "./format.ts";

const row = (over: Partial<GraphRow> = {}): GraphRow => ({
  index: 0,
  hash: "0123456789abcdef",
  parents: ["a"],
  lane: 0,
  color: 0,
  width: 1,
  edges: [],
  refs: [],
  subject: "Fix the thing",
  author: { name: "Ada", email: "ada@example.com", type: "person" },
  authorTime: 1_766_313_000, // 2025-12-21 10:30 UTC
  committer: "Ada",
  committerTime: 1_766_313_000,
  ...over,
});

test("a date is UTC, and a commit's time keeps its own zone", () => {
  assert.equal(dayOf(1_766_313_000), "2025-12-21");
  assert.equal(timeOf(1_766_313_000, 0), "2025-12-21 10:30 +00:00");
  assert.equal(timeOf(1_766_313_000, 420), "2025-12-21 17:30 +07:00");
  assert.equal(timeOf(1_766_313_000, -330), "2025-12-21 05:00 -05:30");
  assert.equal(timeOf(1_766_313_000 + 14 * 3600, 600), "2025-12-22 10:30 +10:00", "the zone can move the day");
});

test("a row is read as its subject, who, when, refs and short hash", () => {
  assert.equal(shortHash("0123456789abcdef"), "01234567");
  assert.equal(rowLabel(row()), "Fix the thing, Ada, 2025-12-21, 01234567");
  const full = rowLabel(
    row({
      parents: ["a", "b"],
      author: { name: "Claude", email: "c@x", type: "aiAssisted" },
      refs: [
        { name: "main", kind: "local", current: true },
        { name: "origin/main", kind: "remote", current: false },
        { name: "v1", kind: "tag", current: false },
      ],
    }),
  );
  assert.equal(
    full,
    "Fix the thing, Claude, 2025-12-21, AI assisted, merge of 2 parents, main, checked out, origin/main, tag v1, 01234567",
  );
  assert.match(rowLabel(row({ subject: "" })), /^\(no message\)/);
});

test("signature states read as sentences, and none says nothing", () => {
  assert.equal(signatureText("none"), null);
  assert.equal(signatureText("good"), "Good signature");
  assert.equal(signatureText("bad"), "Bad signature");
});

const file = (over: Partial<CommitFile> = {}): CommitFile => ({
  path: "src/a.rs",
  status: "modified",
  additions: 3,
  deletions: 1,
  binary: false,
  submodule: false,
  ...over,
});

test("a file line has counts, or binary, or nothing", () => {
  assert.equal(countsText(file()), "+3 −1");
  assert.equal(countsText(file({ binary: true, additions: null, deletions: null })), "binary");
  assert.equal(countsText(file({ additions: null, deletions: null })), "");
  assert.equal(fileLabel(file()), "src/a.rs, Modified, +3 −1");
  assert.equal(
    fileLabel(file({ status: "renamed", oldPath: "src/b.rs", additions: 0, deletions: 0 })),
    "src/a.rs (from src/b.rs), Renamed, +0 −0",
  );
});

test("a local branch and its remote twin share one label; the checked-out branch comes first", () => {
  const chips = chipsOf([
    { name: "origin/main", kind: "remote", current: false },
    { name: "v1", kind: "tag", current: false },
    { name: "feature", kind: "local", current: false },
    { name: "main", kind: "local", current: true },
    { name: "upstream/other", kind: "remote", current: false },
  ]);
  assert.deepEqual(
    chips.map((c) => [c.text, c.kind, c.paired]),
    [
      ["main ⇄ origin/main", "local", true],
      ["feature", "local", false],
      ["upstream/other", "remote", false],
      ["v1", "tag", false],
    ],
  );
  assert.equal(chips[0]?.current, true);
});

test("a branch with an open pull request carries its number", () => {
  const refs = [
    { name: "feat", kind: "local" as const, current: false },
    { name: "origin/feat", kind: "remote" as const, current: false },
    { name: "origin/fix", kind: "remote" as const, current: false },
  ];
  const chips = chipsOf(
    refs,
    new Map([
      ["feat", 3],
      ["fix", 4],
    ]),
  );
  assert.deepEqual(
    chips.map((c) => [c.text, c.pull]),
    [
      ["feat ⇄ origin/feat #3", 3],
      ["origin/fix #4", 4],
    ],
  );
});
