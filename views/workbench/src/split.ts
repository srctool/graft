// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The divider of the right panel: dragged, or moved with the arrows. */

import { el } from "@srctool/graft-shared";

export const MIN = 280;
export const MAX = 560;
export const START = 320;
const STEP = 16;

export const clamp = (width: number) => Math.min(MAX, Math.max(MIN, Math.round(width)));

/** `area` holds the panel at its right edge and takes its width in `--right`. */
export function divider(area: HTMLElement): { node: HTMLElement; width(): number; set(width: number): void } {
  let width = START;
  const node = el("div", {
    class: "divider",
    attrs: {
      role: "separator",
      tabindex: "0",
      "aria-label": "Resize the right panel",
      "aria-orientation": "vertical",
      "aria-valuemin": String(MIN),
      "aria-valuemax": String(MAX),
    },
  });
  const set = (next: number) => {
    width = clamp(next);
    area.style.setProperty("--right", `${width}px`);
    node.setAttribute("aria-valuenow", String(width));
  };
  node.addEventListener("keydown", (event) => {
    if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
    event.preventDefault();
    set(width + (event.key === "ArrowLeft" ? STEP : -STEP));
  });
  node.addEventListener("pointerdown", (event) => {
    event.preventDefault();
    node.setPointerCapture(event.pointerId);
    const move = (e: PointerEvent) => set(area.getBoundingClientRect().right - e.clientX);
    node.addEventListener("pointermove", move);
    node.addEventListener("pointerup", () => node.removeEventListener("pointermove", move), { once: true });
  });
  set(START);
  return { node, width: () => width, set };
}
