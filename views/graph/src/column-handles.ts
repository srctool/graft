// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The borders between the history's headings, dragged to size a column. The message column has none of its own:
 * it takes what the others leave. The arrow keys move a border too, and a double click gives the width back.
 */

import { el } from "@srctool/graft-shared";
import { COLUMN_MIN, type Columns, columnSizes, type Sized } from "./geometry.ts";

/** The columns before the message are sized by their right border, the ones after it by their left. */
const BORDERS: ReadonlyArray<[Sized, string, 1 | -1]> = [
  ["refs", "Branch / tag", 1],
  ["graph", "Graph", 1],
  ["author", "Author", -1],
  ["date", "Date", -1],
  ["hash", "SHA", -1],
];

const STEP = 10;

export interface ColumnHandles {
  nodes: HTMLElement[];
  place(columns: Columns): void;
}

export function columnHandles(changed: () => void): ColumnHandles {
  let last: Columns | null = null;
  const handles = BORDERS.map(([key, name, sign]) => {
    const node = el("div", {
      class: `col-size size-${key}`,
      attrs: { role: "separator", tabindex: "0", "aria-orientation": "vertical", "aria-label": `${name} column width` },
    });
    const set = (width: number) => {
      columnSizes[key] = Math.max(COLUMN_MIN, Math.round(width));
      changed();
    };
    node.addEventListener("pointerdown", (event) => {
      const from = last?.[key]?.w;
      if (from === undefined || event.button !== 0) return;
      event.preventDefault();
      const start = event.clientX;
      const move = (e: PointerEvent) => set(from + sign * (e.clientX - start));
      const stop = () => {
        node.removeEventListener("pointermove", move);
        node.removeEventListener("lostpointercapture", stop);
      };
      node.addEventListener("pointermove", move);
      node.addEventListener("lostpointercapture", stop);
      node.setPointerCapture(event.pointerId);
    });
    node.addEventListener("keydown", (event) => {
      const by = event.key === "ArrowRight" ? STEP : event.key === "ArrowLeft" ? -STEP : 0;
      const from = last?.[key]?.w;
      if (!by || from === undefined) return;
      event.preventDefault();
      set(from + sign * by);
    });
    node.addEventListener("dblclick", () => {
      delete columnSizes[key];
      changed();
    });
    return { key, sign, node };
  });
  return {
    nodes: handles.map((h) => h.node),
    place(columns) {
      last = columns;
      for (const { key, sign, node } of handles) {
        const span = columns[key];
        node.hidden = span === null;
        if (!span) continue;
        node.style.left = `${sign === 1 ? span.x + span.w : span.x}px`;
        node.setAttribute("aria-valuenow", String(span.w));
      }
    },
  };
}
