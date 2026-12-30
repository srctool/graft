// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * Every ref name of one row, over its Branch / tag cell while the pointer is there, for the names the cell has
 * no room for. For the eyes only: a row's label already reads them all.
 */

import { el } from "@srctool/graft-shared";
import { PALETTE } from "./draw.ts";
import type { Chip } from "./format.ts";

export interface RefList {
  node: HTMLElement;
  /** Shows `chips` for row `index`, its cell's top at `top` within a view `height` tall. */
  show(index: number, chips: Chip[], lane: number, top: number, height: number): void;
  hide(): void;
  /** The row on show, or null. */
  row(): number | null;
}

export function refList(): RefList {
  const node = el("div", { class: "ref-list", attrs: { "aria-hidden": "true", hidden: "" } });
  let row: number | null = null;
  return {
    node,
    show(index, chips, lane, top, height) {
      if (row === index) return;
      row = index;
      const color = PALETTE[Math.abs(lane) % PALETTE.length] ?? "#61afef";
      node.replaceChildren(
        ...chips.map((c) => {
          const name = el("span", {
            class: `ref-name ${c.kind}${c.current ? " current" : ""}`,
            text: c.kind === "tag" ? `◆ ${c.text}` : c.text,
          });
          name.style.setProperty("--ref-color", color);
          return name;
        }),
      );
      node.hidden = false;
      // Moved up when it would run past the bottom of the view.
      node.style.top = `${Math.max(0, Math.min(top, height - node.offsetHeight))}px`;
    },
    hide() {
      row = null;
      node.hidden = true;
    },
    row: () => row,
  };
}
