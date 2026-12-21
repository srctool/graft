// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The diff view's DOM. It draws the store's state and sends keys and clicks back as store calls. */

import type { DiffLine } from "@srctool/graft-protocol";
import { button, el, sideName } from "@srctool/graft-shared";
import { type DiffRow, describe, hunkIds, rowIds } from "./rows.ts";
import { actionOf, type DiffStore, type Problem, type State } from "./store.ts";

const PAGE = 10;
const rowId = (index: number) => `diff-row-${index}`;

const SIDE_LABEL: Record<string, string> = { worktree: "Unstaged changes", index: "Staged changes" };

/** Draws the store into `host` and keeps drawing as it changes. Returns a function that stops it. */
export function mountDiff(host: HTMLElement, store: DiffStore): () => void {
  const title = el("span", { class: "title" });
  const sideChip = el("span", { class: "chip" });
  const unified = button("Unified", "Unified view", () => store.setMode("unified"));
  const split = button("Side by side", "Side by side view", () => store.setMode("split"));
  const modes = el("div", { class: "modes", attrs: { role: "group", "aria-label": "Layout" } }, [unified, split]);
  const act = button("Stage", "Stage", () => void store.apply());
  const clear = button("Clear selection", "Clear selection", () => store.clearSelection());
  const bar = el("div", { class: "diffbar", attrs: { role: "toolbar", "aria-label": "Diff" } }, [
    title,
    sideChip,
    modes,
    act,
    clear,
  ]);
  const problem = el("div", { class: "problem-slot" });
  const list = el("div", {
    class: "list",
    attrs: {
      role: "listbox",
      tabindex: "0",
      "aria-label": "Changes in the file",
      "aria-multiselectable": "true",
    },
  });
  const status = el("div", { class: "status", attrs: { role: "status", "aria-live": "polite" } });
  host.replaceChildren(bar, problem, list, status);

  list.addEventListener("keydown", (event) => {
    const mod = event.metaKey || event.ctrlKey;
    if (mod && event.altKey && event.key.toLowerCase() === "d") {
      store.setMode(store.state.mode === "unified" ? "split" : "unified");
      event.preventDefault();
      return;
    }
    if (mod || event.altKey) return;
    let handled = true;
    switch (event.key) {
      case "ArrowDown":
        store.move("next");
        break;
      case "ArrowUp":
        store.move("previous");
        break;
      case "PageDown":
        store.move("next", PAGE);
        break;
      case "PageUp":
        store.move("previous", PAGE);
        break;
      case "Home":
        store.move("first");
        break;
      case "End":
        store.move("last");
        break;
      case "F7":
        store.moveHunk(event.shiftKey ? -1 : 1);
        break;
      case " ":
        store.toggleSelect();
        break;
      case "Enter":
        void store.apply();
        break;
      case "Escape":
        store.clearSelection();
        break;
      default:
        handled = false;
    }
    if (handled) event.preventDefault();
  });

  function showProblem(p: Problem, retry: (() => void) | null, dismiss: (() => void) | null): HTMLElement {
    const output = el("pre", { class: "output", text: p.detail ?? "", attrs: { hidden: "" } });
    const actions = el("div", { class: "actions" });
    if (retry) actions.append(button("Retry", "Retry", retry));
    if (p.detail) {
      const show = button("Show output", "Show output", () => {
        const hidden = output.toggleAttribute("hidden");
        show.textContent = hidden ? "Show output" : "Hide output";
      });
      actions.append(show);
    }
    if (dismiss) actions.append(button("Dismiss", "Dismiss", dismiss));
    return el("div", { class: "problem", attrs: { role: "alert" } }, [
      el("p", { text: p.message }),
      el("p", { class: "code", text: p.code }),
      actions,
      output,
    ]);
  }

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

  function rowNode(row: DiffRow, index: number, state: State): HTMLElement {
    const ids = rowIds(row);
    const picked = ids.length > 0 && ids.every((id) => state.selected.has(id));
    const attrs: Record<string, string> = {
      id: rowId(index),
      role: "option",
      "aria-selected": String(picked),
      "aria-label": describe(row),
    };
    const classes = ["row", row.kind, index === state.cursor ? "active" : "", picked ? "picked" : ""];
    if (row.kind === "hunk") {
      const action = actionOf(state.target);
      const header = el("div", { class: classes.filter(Boolean).join(" "), attrs }, [
        el("span", { class: "head", text: row.hunk.header }),
      ]);
      if (action && hunkIds(row.hunk).length > 0) {
        // Mouse only: Enter on the hunk does the same.
        const b = el("button", {
          class: "hunk-act",
          text: `${action.verb} hunk`,
          attrs: { type: "button", tabindex: "-1", "aria-hidden": "true" },
        });
        b.addEventListener("click", (event) => {
          event.stopPropagation();
          void store.applyHunk(row.hunk);
        });
        header.append(b);
      }
      header.addEventListener("click", () => {
        store.setCursor(index);
        list.focus();
      });
      return header;
    }
    const body =
      state.mode === "split"
        ? [
            cell(row.left, row.left === row.right ? "both" : "old"),
            cell(row.right, row.left === row.right ? "both" : "new"),
          ]
        : [cell(row.left, "both")];
    const node = el("div", { class: classes.filter(Boolean).join(" "), attrs }, body);
    node.addEventListener("click", () => {
      store.setCursor(index);
      store.toggleSelect(index);
      list.focus();
    });
    return node;
  }

  let drawn: { phase: string; rows: unknown; cursor: number; selected: unknown; failure: unknown } | null = null;
  let shownError: unknown = null;

  function render(state: State): void {
    const action = actionOf(state.target);
    title.textContent = state.target ? state.target.path : "";
    const sideText = state.target
      ? (SIDE_LABEL[sideName(state.target.side)] ?? `Commit ${sideName(state.target.side).slice(0, 7)}`)
      : "";
    sideChip.textContent = sideText;
    unified.setAttribute("aria-pressed", String(state.mode === "unified"));
    split.setAttribute("aria-pressed", String(state.mode === "split"));
    const count = state.selected.size;
    act.hidden = action === null || state.rows.length === 0;
    clear.hidden = count === 0;
    act.disabled = state.busy || state.rows.length === 0;
    if (action) {
      const text = count > 0 ? `${action.verb} ${count} ${count === 1 ? "line" : "lines"}` : `${action.verb} hunk`;
      act.textContent = text;
      act.setAttribute("aria-label", text);
    }
    if (shownError !== state.actionError) {
      shownError = state.actionError;
      problem.replaceChildren(
        ...(state.actionError ? [showProblem(state.actionError, null, () => store.dismissActionError())] : []),
      );
    }
    list.setAttribute("aria-busy", String(state.busy || state.phase === "loading"));
    status.textContent = state.notice ?? "";

    if (
      drawn &&
      drawn.phase === state.phase &&
      drawn.rows === state.rows &&
      drawn.cursor === state.cursor &&
      drawn.selected === state.selected &&
      drawn.failure === state.failure
    ) {
      return;
    }
    drawn = {
      phase: state.phase,
      rows: state.rows,
      cursor: state.cursor,
      selected: state.selected,
      failure: state.failure,
    };
    list.removeAttribute("aria-activedescendant");
    list.classList.toggle("split", state.mode === "split");

    if (state.phase === "idle") {
      list.replaceChildren(el("p", { class: "empty", text: "No file is open. Pick a changed file to see its diff." }));
    } else if (state.phase === "loading") {
      list.replaceChildren(
        ...Array.from({ length: 6 }, () =>
          el("div", { class: "row skeleton", attrs: { "aria-hidden": "true" } }, [el("span", { class: "bar" })]),
        ),
      );
    } else if (state.phase === "failed" && state.failure) {
      list.replaceChildren(showProblem(state.failure, () => void store.reload(), null));
    } else if (state.result?.binary) {
      list.replaceChildren(
        el("p", { class: "empty", text: "This is a binary file, so there is no text diff to show." }),
      );
    } else if (state.result?.tooLarge) {
      list.replaceChildren(
        el("p", { class: "empty", text: "This diff is over 20,000 lines, so it isn't shown here." }),
      );
    } else if (state.rows.length === 0 && state.target?.untracked && state.target.side === "worktree") {
      list.replaceChildren(
        el("p", {
          class: "empty",
          text: "Git doesn't track this file yet, so there is no diff. Stage it to add it, then review it under Staged changes.",
        }),
        button("Stage file", "Stage file", () => void store.stageFile()),
      );
    } else if (state.rows.length === 0) {
      list.replaceChildren(el("p", { class: "empty", text: "No differences on this side of the file." }));
    } else {
      list.replaceChildren(...state.rows.map((row, i) => rowNode(row, i, state)));
      list.setAttribute("aria-activedescendant", rowId(state.cursor));
      document.getElementById(rowId(state.cursor))?.scrollIntoView({ block: "nearest" });
    }
  }

  render(store.state);
  return store.subscribe(render);
}
