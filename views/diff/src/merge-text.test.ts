// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import { type Block, blocksOf, take } from "./merge-text.ts";

const TEXT = "a\n<<<<<<< HEAD\nours\n||||||| base\nwas\n=======\ntheirs\n>>>>>>> topic\nb\n=======\n";

test("a block is found, its base left out, and a stray separator is text", () => {
  const [block, ...rest] = blocksOf(TEXT);
  assert.equal(rest.length, 0);
  assert.deepEqual([block?.ours, block?.theirs], ["ours\n", "theirs\n"]);
  assert.equal(take(TEXT, block as Block, "ours"), "a\nours\nb\n=======\n");
  assert.equal(take(TEXT, block as Block, "both"), "a\nours\ntheirs\nb\n=======\n");
});

test("endings are kept and an unclosed marker is no block", () => {
  const crlf = "<<<<<<< a\r\nx\r\n=======\r\ny\r\n>>>>>>> b";
  assert.equal(take(crlf, blocksOf(crlf)[0] as Block, "theirs"), "y\r\n");
  assert.deepEqual(blocksOf("<<<<<<< a\nx\n"), []);
});
