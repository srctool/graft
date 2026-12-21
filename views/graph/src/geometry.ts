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
