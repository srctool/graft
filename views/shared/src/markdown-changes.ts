// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The **Changes** mode of a Markdown file (Markdown Preview, "The toggle"): the new version's document with what
 * changed marked in place. It compares by block (heading, paragraph, list item, code block, table row), not by
 * source line, then marks words inside a changed block, so a reflowed paragraph shows as unchanged. No DOM.
 */

import type { Hunk } from "@srctool/graft-protocol";
import {
  type Block,
  type Inline,
  type ListItem,
  type MarkdownDocument,
  parseMarkdown,
  type TableCell,
} from "./markdown.ts";

/**
 * The old version of a file, made by undoing its diff's hunks on the new one, so no second read is needed. `null`
 * when the two don't line up (the file changed between the reads).
 */
export function oldSide(newText: string, hunks: Hunk[]): string | null {
  const lines = newText.split(/\r?\n/);
  if (lines.at(-1) === "") lines.pop();
  const out: string[] = [];
  let at = 0;
  for (const hunk of hunks) {
    // A hunk that only removes names the line before it.
    const start = hunk.newCount === 0 ? hunk.newStart : hunk.newStart - 1;
    if (start < at || start > lines.length) return null;
    out.push(...lines.slice(at, start));
    at = start;
    for (const line of hunk.lines) {
      const text = line.text.replace(/\r$/, "");
      if (line.kind === "removed") {
        out.push(text);
        continue;
      }
      if (lines[at] !== text) return null;
      if (line.kind === "context") out.push(text);
      at++;
    }
  }
  out.push(...lines.slice(at));
  return out.map((line) => `${line}\n`).join("");
}

/** A diff that creates or deletes the whole file: there is no other version to mark against. */
export function addsOrRemovesAll(hunks: Hunk[]): boolean {
  return (
    hunks.length === 1 &&
    ((hunks[0]?.oldCount === 0 && hunks[0].oldStart === 0) || (hunks[0]?.newCount === 0 && hunks[0].newStart === 0))
  );
}

/** Above this many cell pairs the longest common subsequence is not worked out: everything counts as changed. */
const LIMIT = 4_000_000;

/** Which entries of `a` and `b` are the same, in order: pairs of indexes. */
function common(a: string[], b: string[]): [number, number][] {
  if (a.length * b.length > LIMIT) return [];
  const width = b.length + 1;
  const table = new Uint32Array((a.length + 1) * width);
  for (let i = a.length - 1; i >= 0; i--) {
    for (let j = b.length - 1; j >= 0; j--) {
      table[i * width + j] =
        a[i] === b[j]
          ? (table[(i + 1) * width + j + 1] ?? 0) + 1
          : Math.max(table[(i + 1) * width + j] ?? 0, table[i * width + j + 1] ?? 0);
    }
  }
  const pairs: [number, number][] = [];
  for (let i = 0, j = 0; i < a.length && j < b.length; ) {
    if (a[i] === b[j]) pairs.push([i++, j++]);
    else if ((table[(i + 1) * width + j] ?? 0) >= (table[i * width + j + 1] ?? 0)) i++;
    else j++;
  }
  return pairs;
}

/** The words of inline nodes, leaf by leaf, as `markWords` walks them. */
function words(nodes: Inline[]): string[] {
  return nodes.flatMap((n) => {
    if (n.t === "text" || n.t === "code") return n.text.split(/\s+/).filter((w) => w !== "");
    if (n.t === "em" || n.t === "strong" || n.t === "del" || n.t === "link" || n.t === "ins") return words(n.c);
    return n.t === "image" ? [n.alt || n.src] : [];
  });
}

/** Inline nodes as text that ignores where the source wraps its lines. */
function inlineKey(nodes: Inline[]): string {
  const key = nodes
    .map((n) => {
      if (n.t === "text") return n.text;
      if (n.t === "code") return `\`${n.text}\``;
      if (n.t === "softbreak") return " ";
      if (n.t === "break") return "\\n";
      if (n.t === "image") return `![${n.alt}](${n.src})`;
      if (n.t === "cut") return n.text;
      if (n.t === "link") return `[${inlineKey(n.c)}](${n.href})`;
      return `<${n.t}>${inlineKey(n.c)}</${n.t}>`;
    })
    .join("");
  return key.replace(/\s+/g, " ");
}

const cellsKey = (cells: TableCell[]) => cells.map((c) => `${c.align}:${inlineKey(c.c)}`).join("|");

function blockKey(b: Block): string {
  switch (b.t) {
    case "heading":
      return `h${b.level} ${inlineKey(b.c)}`;
    case "paragraph":
      return `p ${inlineKey(b.c)}`;
    case "code":
      return `code ${b.lang} ${b.text}`;
    case "quote":
    case "added":
    case "removed":
      return `${b.t} ${b.c.map(blockKey).join("\n")}`;
    case "list":
      return `list ${b.ordered} ${b.start} ${b.items.map(itemKey).join("\n")}`;
    case "table":
      return `table ${cellsKey(b.head)} ${b.rows.map(cellsKey).join("\n")}`;
    case "hr":
      return "hr";
    case "frontmatter":
      return `front ${b.entries.map((e) => `${e.key}:${e.value}`).join("\n")}`;
  }
}

const itemKey = (item: ListItem) => `${item.task} ${item.c.map(blockKey).join("\n")}`;

/** The words a block says, for telling whether two blocks are one that changed. Not its key: that names its kind. */
function blockWords(b: Block): string[] {
  switch (b.t) {
    case "heading":
    case "paragraph":
      return words(b.c);
    case "code":
      return b.text.split(/\s+/).filter((w) => w !== "");
    case "quote":
    case "added":
    case "removed":
      return b.c.flatMap(blockWords);
    case "list":
      return b.items.flatMap(itemWords);
    case "table":
      return [b.head, ...b.rows].flatMap(rowWords);
    default:
      return [];
  }
}

const itemWords = (item: ListItem): string[] => item.c.flatMap(blockWords);
const rowWords = (cells: TableCell[]) => cells.flatMap((c) => words(c.c));

/** How alike two lists of words are, 0 to 1. */
function alike(left: string[], right: string[]): number {
  if (left.length + right.length === 0) return 0;
  return (2 * common(left, right).length) / (left.length + right.length);
}

/** Over this share of words in common, a removed and an added block are one block that changed. */
const SAME_BLOCK = 0.35;

type Step<T> = { kind: "same" | "added" | "removed"; item: T } | { kind: "changed"; item: T; old: T };

/** Old and new entries in reading order: what stayed, went, came, or changed. */
function align<T>(
  before: T[],
  after: T[],
  key: (x: T) => string,
  said: (x: T) => string[],
  pairable: (a: T, b: T) => boolean,
): Step<T>[] {
  const a = before.map(key);
  const b = after.map(key);
  const steps: Step<T>[] = [];
  let i = 0;
  let j = 0;
  for (const [x, y] of [...common(a, b), [a.length, b.length] as [number, number]]) {
    // Between two unchanged entries, pair each new one with the next old one that is like it. In what is left over,
    // the old entries come before the new ones that replace them.
    let added: Step<T>[] = [];
    const flush = (until: number) => {
      for (; i < until; i++) steps.push({ kind: "removed", item: before[i] as T });
      steps.push(...added);
      added = [];
    };
    for (; j < y; j++) {
      const item = after[j] as T;
      let found = i;
      while (
        found < x &&
        !(pairable(before[found] as T, item) && alike(said(before[found] as T), said(item)) >= SAME_BLOCK)
      ) {
        found++;
      }
      if (found === x) added.push({ kind: "added", item });
      else {
        flush(found);
        steps.push({ kind: "changed", item, old: before[i++] as T });
      }
    }
    flush(x);
    if (y < b.length) steps.push({ kind: "same", item: after[y] as T });
    i = x + 1;
    j = y + 1;
  }
  return steps;
}

/** The new inline nodes with inserted words wrapped, and the words that went put back where they were. */
function markWords(before: Inline[], after: Inline[]): Inline[] {
  const old = words(before);
  const now = words(after);
  const cut = new Map<number, string>();
  const kept = new Set<number>();
  let i = 0;
  let j = 0;
  for (const [x, y] of [...common(old, now), [old.length, now.length] as [number, number]]) {
    if (x > i) cut.set(j, old.slice(i, x).join(" "));
    if (y < now.length) kept.add(y);
    i = x + 1;
    j = y + 1;
  }
  let at = 0;
  const gone = (out: Inline[]) => {
    const text = cut.get(at);
    if (text !== undefined) out.push({ t: "cut", text }, { t: "text", text: " " });
    cut.delete(at);
  };
  const walk = (nodes: Inline[]): Inline[] => {
    const out: Inline[] = [];
    for (const n of nodes) {
      if (n.t === "text") {
        for (const part of n.text.split(/(\s+)/)) {
          if (part === "") continue;
          if (/^\s+$/.test(part)) out.push({ t: "text", text: part });
          else {
            gone(out);
            out.push(kept.has(at++) ? { t: "text", text: part } : { t: "ins", c: [{ t: "text", text: part }] });
          }
        }
      } else if (n.t === "code" || n.t === "image") {
        const count = words([n]).length;
        gone(out);
        let fresh = false;
        for (let k = 0; k < count; k++) fresh = !kept.has(at++) || fresh;
        out.push(fresh ? { t: "ins", c: [n] } : n);
      } else if (n.t === "em" || n.t === "strong" || n.t === "del" || n.t === "link") {
        out.push({ ...n, c: walk(n.c) });
      } else out.push(n);
    }
    return out;
  };
  const marked = walk(after);
  const last = cut.get(at);
  if (last !== undefined) marked.push({ t: "text", text: " " }, { t: "cut", text: last });
  return marked;
}

/** One changed block, marked inside; `null` when its kind can only be shown as the old one and the new one. */
function changed(old: Block, now: Block): Block | null {
  if (old.t === "paragraph" && now.t === "paragraph") return { ...now, c: markWords(old.c, now.c) };
  if (old.t === "heading" && now.t === "heading") return { ...now, c: markWords(old.c, now.c) };
  if (old.t === "quote" && now.t === "quote") return { ...now, c: diffBlocks(old.c, now.c) };
  if (old.t === "list" && now.t === "list") return { ...now, items: diffItems(old.items, now.items) };
  if (old.t === "table" && now.t === "table" && cellsKey(old.head) === cellsKey(now.head)) {
    const rows: TableCell[][] = [];
    const marks: ("added" | "removed" | null)[] = [];
    for (const step of align(old.rows, now.rows, cellsKey, rowWords, () => true)) {
      if (step.kind === "changed") {
        rows.push(step.item.map((c, k) => ({ ...c, c: markWords(step.old[k]?.c ?? [], c.c) })));
        marks.push(null);
      } else {
        rows.push(step.item);
        marks.push(step.kind === "same" ? null : step.kind);
      }
    }
    return { ...now, rows, marks };
  }
  return null;
}

function diffItems(before: ListItem[], after: ListItem[]): ListItem[] {
  return align(before, after, itemKey, itemWords, () => true).map((step) => {
    if (step.kind === "same") return step.item;
    if (step.kind === "changed") return { ...step.item, c: diffBlocks(step.old.c, step.item.c) };
    return { ...step.item, mark: step.kind };
  });
}

function diffBlocks(before: Block[], after: Block[]): Block[] {
  const out: Block[] = [];
  const whole = (t: "added" | "removed", block: Block) => {
    const last = out.at(-1);
    if (last?.t === t) last.c.push(block);
    else out.push({ t, c: [block] });
  };
  for (const step of align(before, after, blockKey, blockWords, (a, b) => a.t === b.t)) {
    if (step.kind === "same") out.push(step.item);
    else if (step.kind !== "changed") whole(step.kind, step.item);
    else {
      const marked = changed(step.old, step.item);
      if (marked) out.push(marked);
      else {
        whole("removed", step.old);
        whole("added", step.item);
      }
    }
  }
  return out;
}

/** The new version's document with the differences from the old one marked. */
export function markChanges(oldSource: string, newSource: string): MarkdownDocument {
  return { blocks: diffBlocks(parseMarkdown(oldSource).blocks, parseMarkdown(newSource).blocks) };
}
