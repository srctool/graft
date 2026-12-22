// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The cells of one diff row, drawn the same way wherever a diff is shown. Styled by `diff.css`. */

import type { DiffLine } from "@srctool/graft-protocol";
import type { DiffRow, Mode } from "./diff-rows.ts";
import { el } from "./dom.ts";

function cell(line: DiffLine | null, side: "old" | "new" | "both"): HTMLElement {
  if (!line) return el("div", { class: "cell empty", attrs: { "aria-hidden": "true" } });
  const no = side === "old" ? line.oldNo : side === "new" ? line.newNo : (line.newNo ?? line.oldNo);
  const sign = line.kind === "added" ? "+" : line.kind === "removed" ? "−" : " ";
  const children = [
    el("span", { class: "no", text: no === null ? "" : String(no) }),
    el("span", { class: "sign", text: sign }),
    el("span", { class: "text", text: line.text }),
  ];
  if (line.noNewline) children.push(el("span", { class: "eof", text: "No newline at end of file" }));
  return el("div", { class: `cell ${line.kind}` }, children);
}

export function lineCells(row: Extract<DiffRow, { kind: "line" }>, mode: Mode): HTMLElement[] {
  return mode === "split"
    ? [
        cell(row.left, row.left === row.right ? "both" : "old"),
        cell(row.right, row.left === row.right ? "both" : "new"),
      ]
    : [cell(row.left, "both")];
}
