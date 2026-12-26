// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** Git's conflict markers in a file: finding the blocks and putting one side in place of one. */

export type Choice = "ours" | "theirs" | "both";

export interface Block {
  /** Character offsets of the whole block, markers and last newline included. */
  start: number;
  end: number;
  ours: string;
  theirs: string;
}

export function blocksOf(text: string): Block[] {
  const blocks: Block[] = [];
  let at = 0;
  let open: { start: number; ours: string; theirs: string; part: "ours" | "base" | "theirs" } | null = null;
  for (const line of text.split(/(?<=\n)/)) {
    if (/^<{7}(?=[ \r\n]|$)/.test(line)) {
      open = { start: at, ours: "", theirs: "", part: "ours" };
    } else if (open && /^\|{7}(?=[ \r\n]|$)/.test(line)) {
      // `diff3` style shows the base too; it is in neither choice.
      open.part = "base";
    } else if (open && /^={7}\r?\n?$/.test(line)) {
      open.part = "theirs";
    } else if (open && open.part === "theirs" && /^>{7}(?=[ \r\n]|$)/.test(line)) {
      blocks.push({ start: open.start, end: at + line.length, ours: open.ours, theirs: open.theirs });
      open = null;
    } else if (open && open.part !== "base") {
      open[open.part] += line;
    }
    at += line.length;
  }
  return blocks;
}

export function take(text: string, block: Block, choice: Choice): string {
  const put = choice === "both" ? block.ours + block.theirs : block[choice];
  return text.slice(0, block.start) + put + text.slice(block.end);
}
