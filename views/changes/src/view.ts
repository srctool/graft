// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The changes view's DOM. It draws the store's state and sends keys and clicks back as store calls. */

import { button, el } from "@srctool/graft-shared";
import type { Group, Row } from "./model.ts";
import type { ChangesStore, Problem, State } from "./store.ts";

const rowId = (index: number) => `change-row-${index}`;

const PAGE = 10;

/** A file with changes that are not staged. A conflict is resolved, and a submodule is not a file. */
const canDiscard = (row: Row) => row.section === "unstaged" && row.canToggle && !row.file.submodule;

/** Draws the store into `host` and keeps drawing as it changes. Returns a function that stops it. */
export function mountChanges(
  host: HTMLElement,
  store: ChangesStore,
  open: (row: Row) => void = () => {},
  history: () => void = () => {},
): () => void {
  const status = el("div", { class: "status", attrs: { role: "status", "aria-live": "polite" } });
  const toolbar = el("div", { class: "toolbar", attrs: { role: "toolbar", "aria-label": "Changes" } });
  const problem = el("div", { class: "problem-slot" });
  const review = el("div", { class: "review-slot" });
  const list = el("div", {
    class: "list",
    attrs: { role: "listbox", tabindex: "0", "aria-label": "Changed files", "aria-orientation": "vertical" },
  });
  const confirm = el("div", { class: "confirm-slot" });
  host.replaceChildren(toolbar, review, problem, confirm, list, status);

  // The toolbar's buttons are made once and only enabled or disabled: a click that lands while the list reloads
  // (the window gaining focus triggers one) would be lost if the button under the pointer were replaced.
  const refresh = button("Refresh", "Refresh changes", () => void store.load());
  const stageAll = button("Stage all", "Stage all changes", () => void store.all("unstaged"));
  const unstageAll = button("Unstage all", "Unstage all changes", () => void store.all("staged"));
  toolbar.append(refresh, stageAll, unstageAll, button("Local history", "Local history", history));
  /** The row "Discard" asks about. */
  let asking: string | null = null;
  const ask = (row: Row | null) => {
    asking = row?.key ?? null;
    if (!row) {
      confirm.replaceChildren();
      return;
    }
    const what = row.letter === "?" ? "Delete" : "Discard the changes to";
    confirm.replaceChildren(
      el("div", { class: "review", attrs: { role: "alertdialog", "aria-label": "Discard changes" } }, [
        el("span", { text: `${what} ${row.name}? A copy is kept in Local history.` }),
        button("Discard", `Discard ${row.name}`, () => {
          ask(null);
          list.focus();
          void store.discard(row.key);
        }),
        button("Cancel", "Cancel", () => {
          ask(null);
          list.focus();
        }),
      ]),
    );
  };
  let drawn: { phase: string; groups: unknown; cursor: string | null; failure: unknown } | null = null;
  let shownError: unknown = null;

  list.addEventListener("keydown", (event) => {
    if (event.altKey || event.metaKey || event.ctrlKey) return;
    const handled = ((): boolean => {
      switch (event.key) {
        case "ArrowDown":
          store.move("next");
          return true;
        case "ArrowUp":
          store.move("previous");
          return true;
        case "PageDown":
          store.move("next", PAGE);
          return true;
        case "PageUp":
          store.move("previous", PAGE);
          return true;
        case "Home":
          store.move("first");
          return true;
        case "End":
          store.move("last");
          return true;
        case "Delete":
        case "Backspace": {
          const row = store.state.rows.find((r) => r.key === store.state.cursor);
          if (row && canDiscard(row)) ask(row);
          return true;
        }
        case " ":
          void store.toggle();
          return true;
        case "Enter": {
          const row = store.state.rows.find((r) => r.key === store.state.cursor);
          if (row) open(row);
          return true;
        }
        default:
          return false;
      }
    })();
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

  function rowNode(row: Row, index: number, active: boolean): HTMLElement {
    const verb = row.section === "staged" ? "Unstage" : "Stage";
    const node = el(
      "div",
      {
        class: `row${active ? " active" : ""}`,
        attrs: {
          id: rowId(index),
          role: "option",
          "aria-selected": String(active),
          "aria-label": `${row.name}, ${row.label}`,
          "data-path": row.file.path,
          "data-section": row.section,
        },
      },
      [
        el("span", {
          class: `letter letter-${row.letter === "?" ? "q" : row.letter}`,
          text: row.letter,
          attrs: { title: row.label, "aria-hidden": "true" },
        }),
        el("span", { class: "name", text: row.name, attrs: { "aria-hidden": "true" } }),
        el("span", { class: "dir", text: row.dir, attrs: { "aria-hidden": "true" } }),
      ],
    );
    if (row.canToggle) {
      // Mouse only: the keyboard path is Space on the row, so the button is not another stop for a screen reader.
      const act = el("button", {
        class: "act",
        text: row.section === "staged" ? "−" : "+",
        attrs: { type: "button", tabindex: "-1", "aria-hidden": "true", title: `${verb} ${row.name}` },
      });
      act.addEventListener("click", (event) => {
        event.stopPropagation();
        void store.toggle(row.key);
      });
      node.append(act);
    }
    if (canDiscard(row)) {
      // Mouse only, like the button above: Delete on the row is the keyboard path.
      const undo = el("button", {
        class: "act",
        text: "↶",
        attrs: { type: "button", tabindex: "-1", "aria-hidden": "true", title: `Discard ${row.name}` },
      });
      undo.addEventListener("click", (event) => {
        event.stopPropagation();
        ask(row);
      });
      node.append(undo);
    }
    node.addEventListener("click", () => {
      store.setCursor(row.key);
      list.focus();
    });
    node.addEventListener("dblclick", () => open(row));
    return node;
  }

  function section(title: string, id: string, rows: Row[], all: Row[], active: string | null): HTMLElement {
    const heading = el("div", { class: "section-head", text: `${title} ${rows.length}`, attrs: { id } });
    const children = rows.map((row) => rowNode(row, all.indexOf(row), row.key === active));
    return el(
      "div",
      { class: "section", attrs: { role: "group", "aria-labelledby": id, "data-section": title.toLowerCase() } },
      [heading, ...children],
    );
  }

  function groupNode(group: Group, index: number, many: boolean, state: State): HTMLElement[] {
    const nodes: HTMLElement[] = [];
    if (many)
      nodes.push(
        el("div", {
          class: "group-head",
          text: group.root === "" ? "Repository" : group.root,
          attrs: { role: "presentation" },
        }),
      );
    if (group.staged.length > 0)
      nodes.push(section("Staged", `staged-${index}`, group.staged, state.rows, state.cursor));
    if (group.unstaged.length > 0)
      nodes.push(section("Unstaged", `unstaged-${index}`, group.unstaged, state.rows, state.cursor));
    return nodes;
  }

  function render(state: State): void {
    const hasStaged = state.groups.some((g) => g.staged.length > 0);
    const hasUnstaged = state.groups.some((g) => g.unstaged.some((r) => r.canToggle));
    refresh.disabled = state.busy;
    stageAll.disabled = state.busy || !hasUnstaged;
    unstageAll.disabled = state.busy || !hasStaged;

    if (shownError !== state.actionError) {
      shownError = state.actionError;
      problem.replaceChildren(
        ...(state.actionError ? [showProblem(state.actionError, null, () => store.dismissActionError())] : []),
      );
    }
    const reviewKey = state.review ? `${state.review.asked}/${state.review.shown}` : "";
    if (review.dataset.key !== reviewKey) {
      review.dataset.key = reviewKey;
      const r = state.review;
      review.replaceChildren(
        ...(r
          ? [
              el("div", { class: "review", attrs: { role: "status" } }, [
                el("span", {
                  text:
                    r.shown === r.asked
                      ? `Reviewing ${r.asked} ${r.asked === 1 ? "file" : "files"} from a chat.`
                      : `Reviewing ${r.asked} files from a chat: ${r.shown} still ${r.shown === 1 ? "has" : "have"} changes.`,
                }),
                button("Show all changes", "Show all changes", () => void store.review(null)),
              ]),
            ]
          : []),
      );
    }
    list.setAttribute("aria-busy", String(state.busy || state.phase === "loading"));
    status.textContent = state.notice ?? "";

    // Draw the list only when what it shows changed.
    if (
      drawn &&
      drawn.phase === state.phase &&
      drawn.groups === state.groups &&
      drawn.cursor === state.cursor &&
      drawn.failure === state.failure
    )
      return;
    drawn = { phase: state.phase, groups: state.groups, cursor: state.cursor, failure: state.failure };
    if (asking && !state.rows.some((r) => r.key === asking)) ask(null);
    list.removeAttribute("aria-activedescendant");

    if (state.phase === "loading") {
      list.replaceChildren(
        ...Array.from({ length: 6 }, () =>
          el("div", { class: "row skeleton", attrs: { "aria-hidden": "true" } }, [el("span", { class: "bar" })]),
        ),
      );
    } else if (state.phase === "failed" && state.failure) {
      list.replaceChildren(showProblem(state.failure, () => void store.load(), null));
    } else if (state.phase === "notRepo") {
      list.replaceChildren(
        el("p", { class: "empty", text: "This folder isn't a Git repository, so there are no changes to show." }),
      );
    } else if (state.rows.length === 0) {
      list.replaceChildren(
        el("p", { class: "empty", text: "No changes in the working tree. Edit a file and it shows up here." }),
      );
    } else {
      const many = state.groups.length > 1;
      list.replaceChildren(...state.groups.flatMap((g, i) => groupNode(g, i, many, state)));
      const at = state.rows.findIndex((r) => r.key === state.cursor);
      if (at >= 0) {
        list.setAttribute("aria-activedescendant", rowId(at));
        document.getElementById(rowId(at))?.scrollIntoView({ block: "nearest" });
      }
    }
  }

  render(store.state);
  return store.subscribe(render);
}
