// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The canvas: for the rows in view, the ref labels, the lanes and nodes, and the text, each in its column. */

import type { GraphRow, PipelineState } from "@srctool/graft-protocol";
import { chipsOf, dayOf, type PullBadges, shortHash } from "./format.ts";
import { CHUNK, chunksFor, columnsOf, laneX, MAX_LANES, type Range, ROW_H } from "./geometry.ts";
import type { GraphStore } from "./store.ts";

/** Lane colors, picked by the color number the sidecar gives a branch (stable per branch, not per lane). */
export const PALETTE = [
  "#61afef",
  "#e06c75",
  "#98c379",
  "#e5c07b",
  "#c678dd",
  "#56b6c2",
  "#d19a66",
  "#be5046",
  "#7ec8e3",
  "#b5cea8",
  "#f78c6c",
  "#a9a1e1",
];
const color = (n: number) => PALETTE[Math.abs(n) % PALETTE.length] ?? "#61afef";

export interface Theme {
  fg: string;
  dim: string;
  active: string;
  line: string;
  focus: string;
}

/** The host's theme colors, as the page's CSS variables resolve them now. */
export function readTheme(el: Element): Theme {
  const css = getComputedStyle(el);
  const get = (name: string, fallback: string) => css.getPropertyValue(name).trim() || fallback;
  return {
    fg: get("--g-fg", "#383a42"),
    dim: get("--g-dim", "#696c77"),
    active: get("--g-active", "#e5e5e6"),
    line: get("--g-line", "#dbdbdc"),
    focus: get("--g-focus", "#4078f2"),
  };
}

export interface Frame {
  width: number;
  height: number;
  scrollTop: number;
  range: Range;
  selected: number | null;
  focused: boolean;
}

const FONT = "12px system-ui, sans-serif";
const FONT_BOLD = "600 12px system-ui, sans-serif";
/** The space at each side of a column's text. */
const PAD = 8;

/** Draws one frame. Rows whose window isn't loaded yet are drawn as grey bars. */
export function draw(ctx: CanvasRenderingContext2D, store: GraphStore, theme: Theme, frame: Frame): void {
  const { width, height, scrollTop, range } = frame;
  ctx.clearRect(0, 0, width, height);
  const y = (i: number) => i * ROW_H - scrollTop;
  const columns = columnsOf(width, store.state.widest);

  if (frame.selected !== null && frame.selected >= range.first && frame.selected <= range.last) {
    ctx.fillStyle = theme.active;
    ctx.fillRect(0, y(frame.selected), width, ROW_H);
    if (frame.focused) {
      ctx.strokeStyle = theme.focus;
      ctx.lineWidth = 2;
      ctx.strokeRect(1, y(frame.selected) + 1, width - 2, ROW_H - 2);
    }
  }

  // The graph column.
  ctx.save();
  ctx.beginPath();
  ctx.rect(columns.graph.x, 0, columns.graph.w, height);
  ctx.clip();
  ctx.translate(columns.graph.x, 0);
  ctx.lineWidth = 2;
  for (const c of chunksFor(range)) {
    for (const run of store.runs(c)) {
      if (run.lane >= MAX_LANES) continue;
      const first = Math.max(run.first, range.first, c * CHUNK);
      const last = Math.min(run.last, range.last, (c + 1) * CHUNK - 1);
      if (first > last) continue;
      ctx.strokeStyle = color(run.color);
      ctx.beginPath();
      ctx.moveTo(laneX(run.lane), y(first));
      ctx.lineTo(laneX(run.lane), y(last) + ROW_H);
      ctx.stroke();
    }
  }
  for (let i = range.first; i <= range.last; i++) {
    const row = store.row(i);
    if (!row) continue;
    const top = y(i);
    const mid = top + ROW_H / 2;
    for (const e of row.edges) {
      if (e.from >= MAX_LANES && e.to >= MAX_LANES) continue;
      ctx.strokeStyle = color(e.color);
      ctx.beginPath();
      if (e.kind === "top") {
        ctx.moveTo(laneX(e.from), top);
        ctx.lineTo(laneX(e.to), mid);
      } else {
        ctx.moveTo(laneX(e.from), mid);
        ctx.lineTo(laneX(e.to), top + ROW_H);
      }
      ctx.stroke();
    }
    if (row.lane < MAX_LANES) {
      ctx.fillStyle = color(row.color);
      ctx.beginPath();
      ctx.arc(laneX(row.lane), mid, row.parents.length > 1 ? 3.5 : 4, 0, Math.PI * 2);
      ctx.fill();
      if (i === frame.selected) {
        ctx.strokeStyle = theme.fg;
        ctx.lineWidth = 1.5;
        ctx.beginPath();
        ctx.arc(laneX(row.lane), mid, 6, 0, Math.PI * 2);
        ctx.stroke();
        ctx.lineWidth = 2;
      }
    }
  }
  ctx.restore();

  // The other columns. Each text is cut at its column's edge.
  ctx.font = FONT;
  ctx.textBaseline = "middle";
  const { refs, message, author, date, hash } = columns;
  for (let i = range.first; i <= range.last; i++) {
    const mid = y(i) + ROW_H / 2;
    const row = store.row(i);
    if (!row) {
      ctx.fillStyle = theme.line;
      ctx.fillRect(message.x + PAD, mid - 4, Math.min(120 + (i % 7) * 30, message.w - 2 * PAD), 8);
      continue;
    }
    ctx.save();
    ctx.beginPath();
    ctx.rect(refs.x, y(i), refs.w, ROW_H);
    ctx.clip();
    const x = drawCheck(ctx, store.state.checks.get(row.hash), theme, refs.x + PAD, mid);
    drawChips(ctx, row, store.state.pulls, theme, x, mid, refs.x + refs.w - 4 - x);
    ctx.restore();
    ctx.fillStyle = theme.fg;
    ctx.font = row.refs.some((r) => r.current) ? FONT_BOLD : FONT;
    clippedText(ctx, row.subject || "(no message)", message.x + PAD, mid, message.w - 2 * PAD);
    ctx.font = FONT;
    ctx.fillStyle = theme.dim;
    if (author) clippedText(ctx, row.author.name, author.x + PAD, mid, author.w - 2 * PAD);
    if (date) ctx.fillText(dayOf(row.authorTime), date.x + PAD, mid);
    if (hash) ctx.fillText(shortHash(row.hash), hash.x + PAD, mid);
  }
}

/** Draws the row's ref labels from `x` within `room`; the ones that don't fit are counted as `+N`. */
function drawChips(
  ctx: CanvasRenderingContext2D,
  row: GraphRow,
  pulls: PullBadges,
  theme: Theme,
  x: number,
  mid: number,
  room: number,
): void {
  const chips = chipsOf(row.refs, pulls);
  if (chips.length === 0) return;
  // With more than one label the `+N` keeps its place.
  if (chips.length > 1) room -= 22;
  const start = x;
  let hidden = 0;
  for (const chip of chips) {
    ctx.font = chip.current ? FONT_BOLD : FONT;
    // A tag is told apart by its mark; a dashed outline is kept for what is put aside (stashes, shelves).
    const text = chip.kind === "tag" ? `◆ ${chip.text}` : chip.text;
    const w = Math.ceil(ctx.measureText(text).width) + 10;
    if (x - start + w > room && x > start) {
      hidden += 1;
      continue;
    }
    const w2 = Math.min(w, Math.max(24, room));
    ctx.strokeStyle = chip.kind !== "local" && chip.kind !== "remote" ? theme.dim : color(row.color);
    ctx.fillStyle = chip.kind === "local" ? `${color(row.color)}33` : "transparent";
    ctx.lineWidth = chip.current ? 2 : 1;
    ctx.setLineDash(chip.kind === "stash" || chip.kind === "shelf" ? [3, 2] : []);
    ctx.beginPath();
    ctx.roundRect(x + 0.5, mid - 8.5, w2 - 1, 17, 3);
    if (chip.kind === "local") ctx.fill();
    ctx.stroke();
    ctx.setLineDash([]);
    ctx.fillStyle = theme.fg;
    clippedText(ctx, text, x + 5, mid, w2 - 10);
    x += w2 + 4;
  }
  if (hidden > 0) {
    ctx.font = FONT;
    ctx.fillStyle = theme.dim;
    const more = `+${hidden}`;
    ctx.fillText(more, x, mid);
  }
}

/** Text cut with an ellipsis at `max` pixels. */
function clippedText(ctx: CanvasRenderingContext2D, text: string, x: number, y: number, max: number): void {
  if (max <= 0) return;
  if (ctx.measureText(text).width <= max) {
    ctx.fillText(text, x, y);
    return;
  }
  let end = text.length;
  while (end > 1 && ctx.measureText(`${text.slice(0, end)}…`).width > max) end -= 1;
  ctx.fillText(`${text.slice(0, end)}…`, x, y);
}

/** The mark of a branch tip's checks before its names; a shape as well as a color says which. */
function drawCheck(
  ctx: CanvasRenderingContext2D,
  check: PipelineState | undefined,
  theme: Theme,
  x: number,
  mid: number,
): number {
  if (!check) return x;
  const [sign, color] =
    check === "success" ? ["✓", "#3fa34d"] : check === "failure" ? ["✗", "#d1453b"] : ["●", theme.dim];
  ctx.font = FONT;
  ctx.fillStyle = color;
  ctx.fillText(sign, x, mid);
  return x + 14;
}
