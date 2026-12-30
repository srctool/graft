// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** Where things go on the canvas, and which rows a scroll position shows. Pure, so the arithmetic is tested. */

/** Row height in CSS pixels. One height for every row: a row's place is `index * ROW_H`. */
export const ROW_H = 24;
/** Width of one lane. */
export const LANE_W = 12;
/** Lanes drawn; a wider graph is cut here (its rows still list and select). */
export const MAX_LANES = 40;
/** Rows per `graft.graph` window. */
export const CHUNK = 200;
/** Windows kept in memory (24,000 rows); the ones farthest from the view go first. */
export const MAX_CHUNKS = 120;

export interface Range {
  first: number;
  last: number;
}

/** The rows a scroll position shows, whole or in part; null when there are none. */
export function visibleRange(scrollTop: number, height: number, total: number): Range | null {
  if (total <= 0 || height <= 0) return null;
  const first = Math.max(0, Math.floor(scrollTop / ROW_H));
  const last = Math.min(total - 1, Math.ceil((scrollTop + height) / ROW_H) - 1);
  return first > last ? null : { first, last };
}

/** The row under a y position inside the scroller, or null below the last row. */
export function rowAtY(y: number, scrollTop: number, total: number): number | null {
  const index = Math.floor((y + scrollTop) / ROW_H);
  return index >= 0 && index < total ? index : null;
}

export function chunkOf(index: number): number {
  return Math.floor(index / CHUNK);
}

/** The windows that cover rows `first..=last`. */
export function chunksFor(range: Range): number[] {
  const out: number[] = [];
  for (let c = chunkOf(range.first); c <= chunkOf(range.last); c++) out.push(c);
  return out;
}

/** The x of the middle of a lane. */
export function laneX(lane: number): number {
  return 8 + lane * LANE_W + LANE_W / 2;
}

/** The width of the graph column for a graph `lanes` wide. */
export function graphWidth(lanes: number): number {
  return 16 + Math.min(Math.max(lanes, 1), MAX_LANES) * LANE_W;
}

/** The scroll position that brings row `index` into a view `height` tall, leaving `top` as it is when it already shows. */
export function scrollToShow(index: number, top: number, height: number): number {
  const y = index * ROW_H;
  if (y < top) return y;
  if (y + ROW_H > top + height) return y + ROW_H - height;
  return top;
}

export interface Span {
  x: number;
  w: number;
}

/** Where each column of the history starts and how wide it is. A column there is no room for is null. */
export interface Columns {
  refs: Span;
  graph: Span;
  message: Span;
  author: Span | null;
  date: Span | null;
  hash: Span | null;
}

/** A column the user can size; the message takes what the others leave. */
export type Sized = "refs" | "graph" | "author" | "date" | "hash";
export type Sizes = Partial<Record<Sized, number>>;
/** The widths the user dragged the columns to, the same for every project; empty means the widths follow the list. */
export const columnSizes: Sizes = {};
/** The narrowest a dragged column gets, and what dragging leaves the message. */
export const COLUMN_MIN = 48;
const MESSAGE_SIZED_MIN = 120;

const AUTHOR_W = 118;
const DATE_W = 82;
const HASH_W = 70;
const GRAPH_MIN = 48;
/** The message keeps this much before another column is added beside it. */
const MESSAGE_MIN = 240;

/**
 * The columns of a list `width` wide with a graph `lanes` wide. The graph is cut off rather than let push the
 * message to the right, and the columns after the message come in one by one as there is room.
 */
export function columnsOf(width: number, lanes: number, sizes: Sizes = columnSizes): Columns {
  const within = (w: number, taken: number) => Math.max(COLUMN_MIN, Math.min(w, width - taken - MESSAGE_SIZED_MIN));
  const refsW = sizes.refs ? within(sizes.refs, GRAPH_MIN) : Math.min(220, Math.max(90, Math.round(width * 0.2)));
  const refs = { x: 0, w: refsW };
  // Never so narrow that the column's heading is cut.
  const graph = {
    x: refs.w,
    w: sizes.graph
      ? within(sizes.graph, refs.w)
      : Math.min(Math.max(GRAPH_MIN, graphWidth(lanes)), Math.max(64, Math.round(width * 0.18))),
  };
  const rest = width - refs.w - graph.w;
  const authorW = sizes.author ?? AUTHOR_W;
  const dateW = sizes.date ?? DATE_W;
  const hashW = sizes.hash ?? HASH_W;
  // A widened column takes from the message before it pushes another column out.
  const floor = Object.keys(sizes).length > 0 ? MESSAGE_SIZED_MIN : MESSAGE_MIN;
  const hasDate = rest - dateW >= floor;
  const hasAuthor = hasDate && rest - dateW - authorW >= floor;
  const hasHash = hasAuthor && rest - dateW - authorW - hashW >= floor;
  const message = {
    x: graph.x + graph.w,
    w: rest - (hasDate ? dateW : 0) - (hasAuthor ? authorW : 0) - (hasHash ? hashW : 0),
  };
  let x = message.x + message.w;
  const next = (has: boolean, w: number): Span | null => {
    if (!has) return null;
    const span = { x, w };
    x += w;
    return span;
  };
  const author = next(hasAuthor, authorW);
  const date = next(hasDate, dateW);
  const hash = next(hasHash, hashW);
  return { refs, graph, message, author, date, hash };
}
