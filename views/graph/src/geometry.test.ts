// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import assert from "node:assert/strict";
import { test } from "node:test";
import {
  CHUNK,
  chunksFor,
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
