// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import type { Block, Inline } from "./markdown.ts";
import { addsOrRemovesAll, markChanges, oldSide } from "./markdown-changes.ts";
import { parsePatch } from "./patch.ts";

/** A compact view of the marks: `+x` added, `-x` removed, `{+w}` and `{-w}` words. */
function show(blocks: Block[]): string[] {
  const inline = (nodes: Inline[]): string =>
    nodes
      .map((n) => {
        if (n.t === "text" || n.t === "code") return n.text;
        if (n.t === "ins") return `{+${inline(n.c)}}`;
        if (n.t === "cut") return `{-${n.text}}`;
        if (n.t === "softbreak") return " ";
        return "c" in n ? inline(n.c) : "";
      })
      .join("");
  return blocks.flatMap((b): string[] => {
    if (b.t === "added" || b.t === "removed") return show(b.c).map((s) => `${b.t === "added" ? "+" : "-"}${s}`);
    if (b.t === "paragraph" || b.t === "heading") return [inline(b.c)];
    if (b.t === "list") {
      return b.items.flatMap((i) => show(i.c).map((s) => `${i.mark === "added" ? "+" : i.mark ? "-" : ""}* ${s}`));
    }
    if (b.t === "table") {
      return b.rows.map(
        (r, k) => `${b.marks?.[k] === "added" ? "+" : b.marks?.[k] ? "-" : ""}|${r.map((c) => inline(c.c)).join("|")}`,
      );
    }
    if (b.t === "code") return [b.text.trim()];
    return [b.t];
  });
}

const marks = (a: string, b: string) => show(markChanges(a, b).blocks);

test("a reflowed paragraph shows unchanged", () => {
  assert.deepEqual(marks("one two three\nfour five\n", "one two\nthree four five\n"), ["one two three four five"]);
});

test("words are marked inside a changed block", () => {
  assert.deepEqual(marks("the quick brown fox\n", "the slow brown fox\n"), ["the {-quick} {+slow} brown fox"]);
  assert.deepEqual(marks("keep this and that\n", "keep this\n"), ["keep this {-and that}"]);
});

test("added and removed blocks are marked whole", () => {
  assert.deepEqual(marks("# A\n\nold words here\n", "# A\n\nsomething else entirely\n"), [
    "A",
    "-old words here",
    "+something else entirely",
  ]);
  assert.deepEqual(marks("a\n", "a\n\nb\n"), ["a", "+b"]);
});

test("list items and table rows are compared one by one", () => {
  assert.deepEqual(marks("- one\n- two\n- three\n", "- one\n- three\n- four\n"), [
    "* one",
    "-* two",
    "* three",
    "+* four",
  ]);
  const table = (rows: string) => `|h|i|\n|-|-|\n${rows}`;
  assert.deepEqual(marks(table("|a|b|\n|c|d|\n"), table("|a|b|\n|e|f|\n")), ["|a|b", "-|c|d", "+|e|f"]);
});

test("short entries with no word in common are one gone and one new, not one changed", () => {
  assert.deepEqual(marks("- one\n- two\n", "- one\n- three\n"), ["* one", "-* two", "+* three"]);
  assert.deepEqual(marks("## Two\n", "## Three\n"), ["-Two", "+Three"]);
});

test("a changed code block shows the old one and the new one", () => {
  assert.deepEqual(marks("```\nx = 1\n```\n", "```\nx = 2\n```\n"), ["-x = 1", "+x = 2"]);
});

test("the old version is made by undoing the hunks", () => {
  const patch = "@@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n@@ -6 +5,0 @@\n-f";
  assert.equal(oldSide("a\r\nB\r\nc\r\nd\r\ne\r\ng\r\n", parsePatch(patch)), "a\nb\nc\nd\ne\nf\ng\n");
  assert.equal(oldSide("a\nX\nc\n", parsePatch(patch)), null, "the file moved on since the diff");
  assert.equal(oldSide("a\n", []), "a\n");
});

test("a new or deleted file has nothing to mark against", () => {
  assert.equal(addsOrRemovesAll(parsePatch("@@ -0,0 +1,2 @@\n+a\n+b")), true);
  assert.equal(addsOrRemovesAll(parsePatch("@@ -1 +0,0 @@\n-a")), true);
  assert.equal(addsOrRemovesAll(parsePatch("@@ -1 +1 @@\n-a\n+b")), false);
});
