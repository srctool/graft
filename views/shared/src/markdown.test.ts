// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import {
  type Block,
  classifyHref,
  exceedsLimit,
  type Inline,
  MARKDOWN_LIMIT,
  parseMarkdown,
  plainText,
  slug,
} from "./markdown.ts";

const blocks = (source: string) => parseMarkdown(source).blocks;
const first = (source: string): Block => {
  const b = blocks(source)[0];
  assert.ok(b, "a block");
  return b;
};

/** Every inline node in a document, depth first. */
function walk(bs: Block[], out: Inline[] = []): Inline[] {
  const visit = (nodes: Inline[]) => {
    for (const n of nodes) {
      out.push(n);
      if ("c" in n) visit(n.c);
    }
  };
  for (const b of bs) {
    if (b.t === "heading" || b.t === "paragraph") visit(b.c);
    else if (b.t === "quote") walk(b.c, out);
    else if (b.t === "list") for (const item of b.items) walk(item.c, out);
    else if (b.t === "table") {
      for (const cell of [...b.head, ...b.rows.flat()]) visit(cell.c);
    }
  }
  return out;
}

test("headings, paragraphs, emphasis, code and links become the model", () => {
  const doc = blocks("# Title\n\nSome *em* and **strong** and `code` and [a link](https://example.com/x).\n");
  assert.equal(doc[0]?.t, "heading");
  assert.equal(doc[1]?.t, "paragraph");
  const inlines = walk(doc);
  assert.ok(inlines.some((n) => n.t === "em"));
  assert.ok(inlines.some((n) => n.t === "strong"));
  assert.ok(inlines.some((n) => n.t === "code" && n.text === "code"));
  const link = inlines.find((n) => n.t === "link");
  assert.deepEqual(link && link.t === "link" ? [link.href, link.kind] : null, ["https://example.com/x", "external"]);
});

test("raw HTML is text, never markup", () => {
  const doc = blocks(
    '<script>alert(1)</script>\n\nText <img src=x onerror="alert(1)"> and <b>bold</b>.\n\n<div onclick="x()">block</div>\n',
  );
  const text = walk(doc)
    .map((n) => (n.t === "text" ? n.text : ""))
    .join("|");
  assert.match(text, /<script>alert\(1\)<\/script>/);
  assert.match(text, /<img src=x onerror="alert\(1\)">/);
  assert.match(text, /<b>bold<\/b>/);
  for (const n of walk(doc)) assert.notEqual(n.t, "image", "an <img> in the text is not an image");
  assert.equal(doc.filter((b) => b.t === "code").length, 0, "html blocks are paragraphs of text here, not elements");
});

test("links that could run code or read a file are their text", () => {
  const hostile = [
    "[x](javascript:alert(1))",
    "[x](JavaScript:alert(1))",
    "[x](java\tscript:alert(1))",
    "[x](vbscript:msgbox)",
    "[x](data:text/html;base64,PHNjcmlwdD4=)",
    "[x](file:///etc/passwd)",
    "[x](&#106;avascript:alert(1))",
  ];
  for (const source of hostile) {
    const links = walk(blocks(source)).filter((n) => n.t === "link");
    assert.equal(links.length, 0, `${source} must not be a link`);
  }
});

test("classifyHref sorts a link by where it goes", () => {
  assert.equal(classifyHref("#section"), "anchor");
  assert.equal(classifyHref("docs/guide.md"), "relative");
  assert.equal(classifyHref("../README.md#install"), "relative");
  assert.equal(classifyHref("https://example.com"), "external");
  assert.equal(classifyHref("HTTP://example.com"), "external");
  assert.equal(classifyHref("mailto:a@example.com"), "external");
  assert.equal(classifyHref("//evil.example/x"), "external");
  assert.equal(classifyHref("javascript:alert(1)"), "blocked");
  assert.equal(classifyHref(" java\tscript:alert(1)"), "blocked");
  assert.equal(classifyHref("data:text/html,x"), "blocked");
  assert.equal(classifyHref("file:///etc/passwd"), "blocked");
  assert.equal(classifyHref("ssh://host/x"), "blocked");
  assert.equal(classifyHref(""), "blocked");
});

test("relative and anchor links keep their target for the caller to resolve", () => {
  const links = walk(blocks("[a](docs/x.md) and [b](#top)")).filter((n) => n.t === "link");
  assert.deepEqual(
    links.map((n) => (n.t === "link" ? [n.href, n.kind] : null)),
    [
      ["docs/x.md", "relative"],
      ["#top", "anchor"],
    ],
  );
});

test("images keep their source and description for the caller to decide on", () => {
  const image = walk(blocks("![a diagram](img/d.png 'The title')")).find((n) => n.t === "image");
  assert.deepEqual(image, { t: "image", src: "img/d.png", alt: "a diagram", title: "The title" });
});

test("a task list has open and done items, and the marker is not in the text", () => {
  const list = first("- [ ] write it\n- [x] test it\n- plain\n");
  assert.equal(list.t, "list");
  if (list.t !== "list") return;
  assert.deepEqual(
    list.items.map((i) => i.task),
    ["open", "done", null],
  );
  const text = list.items.map((i) => plainText(i.c[0]?.t === "paragraph" ? i.c[0].c : []));
  assert.deepEqual(text, ["write it", "test it", "plain"]);
});

test("ordered lists keep their start, and nesting reads through", () => {
  const list = first("3. three\n4. four\n   - nested\n");
  assert.equal(list.t, "list");
  if (list.t !== "list") return;
  assert.equal(list.ordered, true);
  assert.equal(list.start, 3);
  assert.equal(list.items.length, 2);
  assert.equal(
    list.items[1]?.c.some((b) => b.t === "list"),
    true,
  );
});

test("a table has a head, rows and each column's alignment", () => {
  const table = first("| a | b | c |\n|:--|:-:|--:|\n| 1 | 2 | 3 |\n| 4 | 5 | 6 |\n");
  assert.equal(table.t, "table");
  if (table.t !== "table") return;
  assert.deepEqual(
    table.head.map((c) => c.align),
    ["left", "center", "right"],
  );
  assert.equal(table.rows.length, 2);
  assert.equal(plainText(table.rows[1]?.[2]?.c ?? []), "6");
});

test("strikethrough and fenced code with a language", () => {
  const doc = blocks("~~gone~~\n\n```rust\nfn main() {}\n```\n");
  assert.ok(walk(doc).some((n) => n.t === "del"));
  const code = doc.find((b) => b.t === "code");
  assert.deepEqual(code && code.t === "code" ? [code.lang, code.text] : null, ["rust", "fn main() {}\n"]);
});

test("front matter is its own block, and the text after it is the document", () => {
  const doc = blocks("---\ntitle: A plan\ntags: a, b\n---\n\n# Heading\n");
  const front = doc[0];
  assert.equal(front?.t, "frontmatter");
  if (front?.t !== "frontmatter") return;
  assert.deepEqual(front.entries, [
    { key: "title", value: "A plan" },
    { key: "tags", value: "a, b" },
  ]);
  assert.equal(doc[1]?.t, "heading");
});

test("a horizontal rule that is not at the top is a rule, not front matter", () => {
  const doc = blocks("Text\n\n---\n\nMore\n");
  assert.deepEqual(
    doc.map((b) => b.t),
    ["paragraph", "hr", "paragraph"],
  );
});

test("headings get GitHub's ids, with a number for a repeat", () => {
  const ids = blocks("# Install\n\n## Install\n\n## What's new?\n").map((b) => (b.t === "heading" ? b.id : ""));
  assert.deepEqual(ids, ["install", "install-1", "whats-new"]);
  assert.equal(slug("Ünïcode Heading", new Map()), "ünïcode-heading");
});

test("a block quote holds blocks", () => {
  const quote = first("> one\n>\n> - two\n");
  assert.equal(quote.t, "quote");
  if (quote.t !== "quote") return;
  assert.deepEqual(
    quote.c.map((b) => b.t),
    ["paragraph", "list"],
  );
});

test("very deep nesting and an unterminated fence do not throw", () => {
  const deep = `${"> ".repeat(500)}text\n`;
  assert.doesNotThrow(() => parseMarkdown(deep));
  assert.doesNotThrow(() => parseMarkdown("```js\nnever closed\n"));
  assert.doesNotThrow(() => parseMarkdown("[a](<unclosed\n"));
});

test("the size limit is in bytes, not characters", () => {
  assert.equal(exceedsLimit("a".repeat(MARKDOWN_LIMIT)), false);
  assert.equal(exceedsLimit("a".repeat(MARKDOWN_LIMIT + 1)), true);
  assert.equal(exceedsLimit("é".repeat(MARKDOWN_LIMIT / 2 + 1)), true);
});
