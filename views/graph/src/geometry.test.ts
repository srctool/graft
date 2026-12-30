// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import {
  CHUNK,
  chunksFor,
  columnsOf,
  graphWidth,
  LANE_W,
  MAX_LANES,
  ROW_H,
  rowAtY,
  scrollToShow,
  visibleRange,
} from "./geometry.ts";

test("the visible rows include a partly shown one at each end", () => {
  assert.deepEqual(visibleRange(0, 100, 1000), { first: 0, last: 4 });
  assert.deepEqual(visibleRange(ROW_H * 10 + 5, 100, 1000), { first: 10, last: 14 });
  assert.deepEqual(visibleRange(ROW_H * 998, 500, 1000), { first: 998, last: 999 }, "the end is cut at the last row");
  assert.equal(visibleRange(0, 100, 0), null);
  assert.equal(visibleRange(0, 0, 10), null);
});

test("a click maps to a row, and below the last row to nothing", () => {
  assert.equal(rowAtY(0, 0, 10), 0);
  assert.equal(rowAtY(ROW_H + 1, 0, 10), 1);
  assert.equal(rowAtY(5, ROW_H * 4, 10), 4);
  assert.equal(rowAtY(ROW_H * 10, 0, 10), null);
  assert.equal(rowAtY(-1, 0, 10), null);
});

test("rows map to the windows that hold them", () => {
  assert.deepEqual(chunksFor({ first: 0, last: CHUNK - 1 }), [0]);
  assert.deepEqual(chunksFor({ first: CHUNK - 1, last: CHUNK }), [0, 1]);
});

test("the graph column grows with the lanes up to a limit", () => {
  assert.equal(graphWidth(1), 16 + LANE_W);
  assert.equal(graphWidth(0), 16 + LANE_W);
  assert.equal(graphWidth(1000), 16 + MAX_LANES * LANE_W);
});

test("scrolling to a row moves only when it is out of view", () => {
  assert.equal(scrollToShow(2, 0, 240), 0);
  assert.equal(scrollToShow(12, 0, 240), 12 * ROW_H + ROW_H - 240);
  assert.equal(scrollToShow(1, 5 * ROW_H, 240), ROW_H);
});

test("branches, graph, message, author, date and hash each have their own column, left to right", () => {
  const c = columnsOf(900, 3);
  assert.deepEqual(c.refs, { x: 0, w: 180 });
  assert.deepEqual(c.graph, { x: 180, w: graphWidth(3) });
  assert.equal(c.message.x, c.graph.x + c.graph.w);
  assert.ok(c.author && c.date && c.hash);
  assert.equal(c.message.x + c.message.w, c.author.x);
  assert.equal(c.author.x + c.author.w, c.date.x);
  assert.equal(c.date.x + c.date.w, c.hash.x);
  assert.equal(c.hash.x + c.hash.w, 900);
});

test("a graph with many lanes is cut off, so the message doesn't move far to the right", () => {
  assert.equal(columnsOf(900, 40).graph.w, 162);
  assert.equal(columnsOf(300, 40).graph.w, 64);
});

test("a narrow list drops the hash, then the author, then the date, and keeps room for the message", () => {
  const has = (width: number) => {
    const c = columnsOf(width, 3);
    return [c.date !== null, c.author !== null, c.hash !== null];
  };
  assert.deepEqual(has(900), [true, true, true]);
  assert.deepEqual(has(640), [true, true, false]);
  assert.deepEqual(has(520), [true, false, false]);
  assert.deepEqual(has(360), [false, false, false]);
  assert.equal(columnsOf(360, 3).refs.w, 90, "the branch column keeps a readable width");
  assert.equal(columnsOf(2000, 3).refs.w, 220);
});

test("a graph of one lane is still wide enough for its column's heading", () => {
  assert.equal(columnsOf(900, 1).graph.w, 48);
});

test("a dragged column keeps its width, the message gives way, and it keeps a floor", () => {
  const sized = columnsOf(900, 2, { refs: 300, author: 180 });
  assert.equal(sized.refs.w, 300);
  assert.equal(sized.author?.w, 180);
  assert.equal(sized.message.x, 300 + sized.graph.w);
  assert.equal(columnsOf(400, 2, { refs: 1000 }).message.w, 120);
  assert.equal(columnsOf(900, 2, { graph: 1 }).graph.w, 48);
});
