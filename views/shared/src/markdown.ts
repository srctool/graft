// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * Markdown as a document model: what `MarkdownView` draws, with nothing that can run.
 *
 * Markdown from a pull request, an issue or a repository's files is written by someone else (Threat Model T5), so the
 * model has no raw HTML at all: `markdown-it` runs with `html: false`, which leaves `<script>` as the text it is, and
 * the DOM side (`markdown-view.ts`) builds elements with `createElement` and `textContent`, never `innerHTML`. A link
 * whose target could run code or read a local file is dropped to its text here, whatever `markdown-it` allowed.
 *
 * This file has no DOM, so a plain `node --test` can check it on a corpus of hostile input.
 */

import MarkdownIt from "markdown-it";

type Token = ReturnType<InstanceType<typeof MarkdownIt>["parse"]>[number];

/** Over this many bytes the preview asks before it renders (Markdown Preview: "Very large file"). */
export const MARKDOWN_LIMIT = 1_048_576;

export function exceedsLimit(source: string): boolean {
  return new TextEncoder().encode(source).length > MARKDOWN_LIMIT;
}

/** Where a link goes: the same file, another file of the repository, or out of Graft. `blocked` is never drawn as a link. */
export type LinkKind = "anchor" | "relative" | "external" | "blocked";

/** Schemes a link may open outside Graft, after the user is asked. */
const EXTERNAL = new Set(["http:", "https:", "mailto:"]);

export function classifyHref(href: string): LinkKind {
  const trimmed = href.trim();
  if (trimmed === "") return "blocked";
  if (trimmed.startsWith("#")) return "anchor";
  // A scheme is letters, digits, `+`, `.`, `-` and a colon, with control characters and spaces allowed inside by
  // browsers' parsers: strip them before looking, so `java\tscript:` is not a way round.
  // biome-ignore lint/suspicious/noControlCharactersInRegex: the point is to see through them
  const squashed = trimmed.replace(/[\u0000- \u007f-\u009f]/g, "");
  const scheme = /^([a-z][a-z0-9+.-]*):/i.exec(squashed);
  if (scheme) return EXTERNAL.has(`${(scheme[1] ?? "").toLowerCase()}:`) ? "external" : "blocked";
  // `//host/path` is a network address, not a file of the repository.
  if (squashed.startsWith("//")) return "external";
  return "relative";
}

export type Inline =
  | { t: "text"; text: string }
  | { t: "code"; text: string }
  | { t: "em"; c: Inline[] }
  | { t: "strong"; c: Inline[] }
  | { t: "del"; c: Inline[] }
  | { t: "link"; href: string; title: string; kind: Exclude<LinkKind, "blocked">; c: Inline[] }
  | { t: "image"; src: string; alt: string; title: string }
  | { t: "softbreak" }
  | { t: "break" }
  // Only the Changes mode makes these (`markdown-changes.ts`): words that came, and words that went.
  | { t: "ins"; c: Inline[] }
  | { t: "cut"; text: string };

export interface ListItem {
  /** A task list item: `[ ] ` or `[x] ` at the start of its first paragraph. */
  task: "open" | "done" | null;
  c: Block[];
  mark?: "added" | "removed";
}

export interface TableCell {
  align: "left" | "center" | "right" | null;
  c: Inline[];
}

export type Block =
  | { t: "heading"; level: number; id: string; c: Inline[] }
  | { t: "paragraph"; c: Inline[]; tight: boolean }
  | { t: "code"; lang: string; text: string }
  | { t: "quote"; c: Block[] }
  | { t: "list"; ordered: boolean; start: number; tight: boolean; items: ListItem[] }
  | { t: "table"; head: TableCell[]; rows: TableCell[][]; marks?: ("added" | "removed" | null)[] }
  | { t: "added" | "removed"; c: Block[] }
  | { t: "hr" }
  | { t: "frontmatter"; entries: { key: string | null; value: string }[] };

export interface MarkdownDocument {
  blocks: Block[];
}

/** One parser for everything: no HTML, GitHub's table and strikethrough, bare links found. */
const parser = new MarkdownIt({ html: false, linkify: true, typographer: false, breaks: false });

/** The text of inline nodes, for a heading's slug and an image's description. */
export function plainText(nodes: Inline[]): string {
  let out = "";
  for (const n of nodes) {
    if (n.t === "text" || n.t === "code") out += n.text;
    else if (n.t === "em" || n.t === "strong" || n.t === "del" || n.t === "link" || n.t === "ins")
      out += plainText(n.c);
    else if (n.t === "image") out += n.alt;
    else out += " ";
  }
  return out;
}

/** GitHub's heading id: lower case, punctuation gone, spaces to dashes, and `-1`, `-2` for a repeat. */
export function slug(text: string, seen: Map<string, number>): string {
  const base = text
    .toLowerCase()
    .replace(/[^\p{L}\p{N}\s_-]/gu, "")
    .trim()
    .replace(/\s/g, "-");
  const n = seen.get(base) ?? 0;
  seen.set(base, n + 1);
  return n === 0 ? base : `${base}-${n}`;
}

/** `---` front matter at the very top: the lines between the fences, shown apart from the text. */
function frontMatter(source: string): { block: Block; rest: string } | null {
  const match = /^---[ \t]*\r?\n([\s\S]*?)\r?\n---[ \t]*(?:\r?\n|$)/.exec(source);
  if (!match) return null;
  const entries = (match[1] ?? "").split(/\r?\n/).map((line) => {
    const kv = /^([A-Za-z0-9_-]+):\s*(.*)$/.exec(line);
    return kv ? { key: kv[1] ?? null, value: kv[2] ?? "" } : { key: null, value: line };
  });
  return { block: { t: "frontmatter", entries }, rest: source.slice(match[0].length) };
}

export function parseMarkdown(source: string): MarkdownDocument {
  const front = frontMatter(source);
  const tokens = parser.parse(front ? front.rest : source, {});
  const seen = new Map<string, number>();
  const [blocks] = readBlocks(tokens, 0, seen);
  return { blocks: front ? [front.block, ...blocks] : blocks };
}

/** Reads blocks until a closing token (which belongs to the caller) or the end. Returns them and where it stopped. */
function readBlocks(tokens: Token[], from: number, seen: Map<string, number>): [Block[], number] {
  const blocks: Block[] = [];
  let i = from;
  while (i < tokens.length) {
    const token = tokens[i];
    if (!token || token.type.endsWith("_close")) break;
    switch (token.type) {
      case "heading_open": {
        const c = inlineOf(tokens[i + 1]);
        blocks.push({ t: "heading", level: Number(token.tag.slice(1)) || 1, id: slug(plainText(c), seen), c });
        i += 3;
        break;
      }
      case "paragraph_open": {
        blocks.push({ t: "paragraph", c: inlineOf(tokens[i + 1]), tight: token.hidden });
        i += 3;
        break;
      }
      case "fence":
      case "code_block": {
        blocks.push({ t: "code", lang: (token.info ?? "").trim().split(/\s+/)[0] ?? "", text: token.content });
        i += 1;
        break;
      }
      case "html_block": {
        // Not reached with `html: false`; if it ever is, it is text in a code block, never markup.
        blocks.push({ t: "code", lang: "", text: token.content });
        i += 1;
        break;
      }
      case "hr": {
        blocks.push({ t: "hr" });
        i += 1;
        break;
      }
      case "blockquote_open": {
        const [inner, next] = readBlocks(tokens, i + 1, seen);
        blocks.push({ t: "quote", c: inner });
        i = next + 1;
        break;
      }
      case "bullet_list_open":
      case "ordered_list_open": {
        const [list, next] = readList(tokens, i, seen);
        blocks.push(list);
        i = next;
        break;
      }
      case "table_open": {
        const [table, next] = readTable(tokens, i);
        blocks.push(table);
        i = next;
        break;
      }
      default:
        i += 1;
    }
  }
  return [blocks, i];
}

function readList(tokens: Token[], from: number, seen: Map<string, number>): [Block, number] {
  const open = tokens[from];
  const ordered = open?.type === "ordered_list_open";
  const start = Number(open?.attrGet("start") ?? 1) || 1;
  const items: ListItem[] = [];
  let tight = true;
  let i = from + 1;
  while (i < tokens.length && tokens[i]?.type === "list_item_open") {
    const [inner, next] = readBlocks(tokens, i + 1, seen);
    const first = inner[0];
    if (first && first.t === "paragraph" && !first.tight) tight = false;
    items.push(taskOf(inner));
    i = next + 1;
  }
  // `i` is at the list's closing token.
  return [{ t: "list", ordered, start, tight, items }, i + 1];
}

/** `[ ] ` and `[x] ` at the start of an item's first paragraph make a task: GitHub's task list, shown not clickable. */
function taskOf(blocks: Block[]): ListItem {
  const first = blocks[0];
  const lead = first && first.t === "paragraph" ? first.c[0] : undefined;
  if (first && first.t === "paragraph" && lead && lead.t === "text") {
    const m = /^\[([ xX])\]\s+/.exec(lead.text);
    if (m) {
      const text = lead.text.slice(m[0].length);
      const c: Inline[] = text === "" ? first.c.slice(1) : [{ t: "text", text }, ...first.c.slice(1)];
      return { task: m[1] === " " ? "open" : "done", c: [{ ...first, c }, ...blocks.slice(1)] };
    }
  }
  return { task: null, c: blocks };
}

function readTable(tokens: Token[], from: number): [Block, number] {
  const head: TableCell[] = [];
  const rows: TableCell[][] = [];
  let row: TableCell[] | null = null;
  let inHead = false;
  let i = from + 1;
  for (; i < tokens.length; i++) {
    const token = tokens[i];
    if (!token || token.type === "table_close") break;
    if (token.type === "thead_open") inHead = true;
    else if (token.type === "thead_close") inHead = false;
    else if (token.type === "tr_open") row = [];
    else if (token.type === "tr_close" && row) {
      if (inHead) head.push(...row);
      else rows.push(row);
      row = null;
    } else if ((token.type === "th_open" || token.type === "td_open") && row) {
      const style = attr(token, "style");
      const align = /text-align:\s*(left|center|right)/.exec(style)?.[1] as TableCell["align"] | undefined;
      row.push({ align: align ?? null, c: inlineOf(tokens[i + 1]) });
    }
  }
  return [{ t: "table", head, rows }, i + 1];
}

/** An attribute of a token as text; the parser types it as text or number. */
function attr(token: Token, name: string): string {
  return String(token.attrGet(name) ?? "");
}

/** The inline nodes of an `inline` token. */
function inlineOf(token: Token | undefined): Inline[] {
  const [nodes] = readInline(token?.children ?? [], 0);
  return nodes;
}

function readInline(tokens: Token[], from: number): [Inline[], number] {
  const out: Inline[] = [];
  let i = from;
  while (i < tokens.length) {
    const token = tokens[i];
    if (!token) break;
    if (token.type.endsWith("_close")) return [out, i];
    switch (token.type) {
      case "text":
        out.push({ t: "text", text: token.content });
        break;
      case "code_inline":
        out.push({ t: "code", text: token.content });
        break;
      case "softbreak":
        out.push({ t: "softbreak" });
        break;
      case "hardbreak":
        out.push({ t: "break" });
        break;
      case "html_inline":
        // Not reached with `html: false`; if it ever is, it is the text it was written as.
        out.push({ t: "text", text: token.content });
        break;
      case "image":
        out.push({
          t: "image",
          src: attr(token, "src"),
          alt: token.content,
          title: attr(token, "title"),
        });
        break;
      case "em_open":
      case "strong_open":
      case "s_open": {
        const [c, close] = readInline(tokens, i + 1);
        out.push({ t: token.type === "em_open" ? "em" : token.type === "strong_open" ? "strong" : "del", c });
        i = close;
        break;
      }
      case "link_open": {
        const href = attr(token, "href");
        const [c, close] = readInline(tokens, i + 1);
        const kind = classifyHref(href);
        // A link that could run code or read a file is its text, whatever the parser allowed.
        if (kind === "blocked") out.push(...c);
        else out.push({ t: "link", href, title: attr(token, "title"), kind, c });
        i = close;
        break;
      }
      default:
        break;
    }
    i += 1;
  }
  return [out, i];
}

/** A file offered as rendered Markdown, by its name. */
export function isMarkdownPath(path: string): boolean {
  return /\.(md|markdown|mdx)$/i.test(path);
}
