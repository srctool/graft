// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The tree of branches and tags, made for the side area's narrowest width (160 px). A click reveals the ref in the
 * history, double click or `Enter` checks it out, and typing filters.
 */

import { button, el } from "@srctool/graft-shared";
import { type Ref, type RefsStore, type Row, rowsOf, type State } from "./store.ts";

export function mountRefs(app: HTMLElement, store: RefsStore, reveal: (ref: Ref) => void): () => void {
  const filter = el("input", {
    class: "filter",
    attrs: { type: "text", "aria-label": "Filter branches and tags", placeholder: "Filter", spellcheck: "false" },
  });
  const tree = el("div", { class: "tree", attrs: { role: "tree", "aria-label": "Branches and tags" } });
  const note = el("p", { class: "note" });
  const confirm = el("div", { class: "confirm" });
  const problem = el("div", {});
  const status = el("div", { class: "status", attrs: { role: "status", "aria-live": "polite" } });
  app.replaceChildren(filter, problem, confirm, note, tree, status);

  let rows: Row[] = [];
  let drawn = "";
  let shownProblem: State["problem"] | undefined;
  let shownConfirm: State["confirm"] | undefined;

  const nodeOf = (id: string) => [...tree.children].find((n) => (n as HTMLElement).dataset.id === id) as HTMLElement;

  const focusRow = (row: Row) => {
    store.select(row.id);
    nodeOf(row.id)?.focus();
  };

  const item = (row: Row): HTMLElement => {
    if (row.kind === "section") {
      const node = el("div", {
        class: "section",
        text: `${row.open ? "▾" : "▸"} ${row.label} (${row.count})`,
        attrs: { role: "treeitem", "aria-level": "1", "aria-expanded": String(row.open) },
      });
      node.dataset.id = row.id;
      node.addEventListener("click", () => {
        store.select(row.id);
        store.toggle(row.id);
      });
      return node;
    }
    const { ref } = row;
    const node = el(
      "div",
      {
        class: ref.current ? "ref current" : "ref",
        attrs: { role: "treeitem", "aria-level": "2", title: ref.name },
      },
      [el("span", { class: "name", text: ref.name }), el("span", { class: "detail", text: ref.detail })],
    );
    if (ref.current) node.setAttribute("aria-current", "true");
    node.dataset.id = row.id;
    node.addEventListener("click", () => {
      focusRow(row);
      reveal(ref);
    });
    node.addEventListener("dblclick", () => void store.choose(ref));
    return node;
  };

  function render(state: State): void {
    rows = rowsOf(state.refs, state.filter, state.open);
    if (filter.value !== state.filter) filter.value = state.filter;
    const key = JSON.stringify([state.phase, state.filter, state.open]);
    const hadFocus = tree.contains(document.activeElement);
    if (drawn !== key + state.refs.length || tree.dataset.version !== String(version(state.refs))) {
      drawn = key + state.refs.length;
      tree.dataset.version = String(version(state.refs));
      tree.replaceChildren(...(state.phase === "ready" ? rows.map(item) : []));
    }
    const current = rows.some((r) => r.id === state.selected) ? state.selected : rows[0]?.id;
    for (const node of tree.children as HTMLCollectionOf<HTMLElement>) {
      const on = node.dataset.id === current;
      node.tabIndex = on ? 0 : -1;
      node.setAttribute("aria-selected", String(on));
    }
    if (hadFocus && current) nodeOf(current)?.focus();
    note.textContent =
      state.phase === "loading"
        ? "Reading…"
        : state.phase === "ready" && state.refs.length === 0
          ? "No branches or tags yet. Make the first commit."
          : "";
    note.hidden = note.textContent === "";
    if (shownProblem !== state.problem) {
      shownProblem = state.problem;
      problem.replaceChildren(...(state.problem ? [problemBox(state)] : []));
    }
    if (shownConfirm !== state.confirm) {
      shownConfirm = state.confirm;
      const tag = state.confirm;
      if (tag) {
        const go = button("Check out", `Check out ${tag.name}`, () => void store.checkoutTag());
        confirm.replaceChildren(
          el("p", { text: `Check out ${tag.name}? HEAD will be detached: it is on no branch.` }),
          go,
          button("Cancel", "Cancel", () => store.cancel()),
        );
        go.focus();
      } else confirm.replaceChildren();
    }
    status.textContent = state.busy ? "Working…" : (state.notice ?? "");
  }

  /** A number that changes when the list of refs does. */
  const versions = new WeakMap<Ref[], number>();
  let lists = 0;
  function version(refs: Ref[]): number {
    let v = versions.get(refs);
    if (v === undefined) {
      v = ++lists;
      versions.set(refs, v);
    }
    return v;
  }

  function problemBox(state: State): HTMLElement {
    const p = state.problem;
    if (!p) return el("div", {});
    return el("div", { class: "problem", attrs: { role: "alert" } }, [
      el("p", { text: p.message }),
      el("p", { class: "code", text: p.code }),
      ...(p.detail ? [el("details", {}, [el("summary", { text: "Show output" }), el("pre", { text: p.detail })])] : []),
      ...(state.phase === "failed" ? [button("Retry", "Retry", () => void store.load())] : []),
      button("Dismiss", "Dismiss the error", () => store.dismissProblem()),
    ]);
  }

  tree.addEventListener("keydown", (event) => {
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    const at = rows.findIndex((r) => nodeOf(r.id) === event.target);
    const row = rows[at];
    if (!row) return;
    const move = (to: number) => {
      const next = rows[Math.max(0, Math.min(rows.length - 1, to))];
      if (next) focusRow(next);
    };
    switch (event.key) {
      case "ArrowDown":
        move(at + 1);
        break;
      case "ArrowUp":
        move(at - 1);
        break;
      case "Home":
        move(0);
        break;
      case "End":
        move(rows.length - 1);
        break;
      case "ArrowRight":
        if (row.kind === "section" && !row.open) store.toggle(row.id, true);
        else move(at + 1);
        break;
      case "ArrowLeft":
        if (row.kind === "section") store.toggle(row.id, false);
        else {
          const header = rows
            .slice(0, at)
            .reverse()
            .find((r) => r.kind === "section");
          if (header) focusRow(header);
        }
        break;
      case "Enter":
        if (row.kind === "section") store.toggle(row.id);
        else void store.choose(row.ref);
        break;
      case " ":
        if (row.kind === "section") store.toggle(row.id);
        else reveal(row.ref);
        break;
      default:
        // Speed search: what is typed on the tree goes to the filter.
        if (event.key.length === 1) {
          filter.focus();
          return;
        }
        if (event.key === "Escape") store.setFilter("");
        return;
    }
    event.preventDefault();
  });

  filter.addEventListener("input", () => store.setFilter(filter.value));
  filter.addEventListener("keydown", (event) => {
    if (event.key === "Escape") store.setFilter("");
    else if (event.key === "ArrowDown" || event.key === "Enter") {
      // To the first match, or the first header when nothing matches.
      const first = rows.find((r) => r.kind === "ref") ?? rows[0];
      if (first) focusRow(first);
    } else return;
    event.preventDefault();
  });

  render(store.state);
  return store.subscribe(render);
}
