// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The left panel's tree, made for the side area's narrowest width (160 px). A click reveals a ref in the history,
 * double click or `Enter` checks it out, and typing filters. A pull request's click shows its summary; `Enter` opens
 * its page. A ref's menu (right click, `Shift+F10`, or its `⋯`) has Solo, Hide and Pin.
 */

import { button, el } from "@srctool/graft-shared";
import { type Item, type Ref, type RefsStore, type Row, rowsOf, type State } from "./store.ts";

export interface Hooks {
  /** Show a commit in the history. */
  reveal(ref: string, hash: string): void;
  /** A pull request's summary in the right panel. */
  summary(pull: number): void;
  /** A page: `?pull=3`, `?issue=4`, `?pulls=open`. */
  page(query: string): void;
  /** The refs the history shows alone, and leaves out. */
  filter(solo: string[], hidden: string[]): void;
}

export function mountRefs(app: HTMLElement, store: RefsStore, hooks: Hooks): () => void {
  const filter = el("input", {
    class: "filter",
    attrs: { type: "text", "aria-label": "Filter the left panel", placeholder: "Filter", spellcheck: "false" },
  });
  const tree = el("div", { class: "tree", attrs: { role: "tree", "aria-label": "Repository" } });
  const note = el("p", { class: "note" });
  const confirm = el("div", { class: "confirm" });
  const problem = el("div", {});
  const status = el("div", { class: "status", attrs: { role: "status", "aria-live": "polite" } });
  const menu = el("div", { class: "menu", attrs: { role: "menu" } });
  menu.hidden = true;
  app.replaceChildren(filter, problem, confirm, note, tree, status, menu);

  let rows: Row[] = [];
  let drawn = "";
  let shownProblem: State["problem"] | undefined;
  let shownConfirm: State["confirm"] | undefined;

  const rowNodes = () => [...tree.querySelectorAll<HTMLElement>("[data-id]")];
  const nodeOf = (id: string) => rowNodes().find((n) => n.dataset.id === id) as HTMLElement;

  const focusRow = (row: Row) => {
    store.select(row.id);
    nodeOf(row.id)?.focus();
  };

  /** `open` is `Enter` or a double click; a plain click only differs for a pull request. */
  const pick = ({ action }: Item, open: boolean) => {
    switch (action.kind) {
      case "reveal":
        hooks.reveal(action.ref, action.hash);
        break;
      case "pull":
        if (open) hooks.page(`?pull=${action.number}`);
        else hooks.summary(action.number);
        break;
      case "issue":
        hooks.page(`?issue=${action.number}`);
        break;
      case "agent":
        hooks.page(`?agents=open&${action.path === null ? "new=1" : `agent=${encodeURIComponent(action.path)}`}`);
        break;
      case "stacks":
        hooks.page("?stacks=open");
        break;
      case "bisect":
        hooks.page("?bisect=open");
        break;
      case "ci":
        hooks.page("?pipelines=open");
        break;
      case "list":
        hooks.page(`?${action.list}=open`);
        break;
      case "retry":
        store.retry(action.list);
        break;
    }
  };

  const closeMenu = () => {
    menu.hidden = true;
    menu.replaceChildren();
  };

  const openMenu = (ref: Ref, x: number, y: number) => {
    const { solo, hidden, pinned } = store.state;
    const entry = (text: string, on: boolean | null, run: () => void) => {
      const node = el("button", {
        text: `${on ? "✓ " : ""}${text}`,
        attrs: { type: "button", role: on === null ? "menuitem" : "menuitemcheckbox" },
      });
      if (on !== null) node.setAttribute("aria-checked", String(on));
      node.addEventListener("click", () => {
        closeMenu();
        run();
        nodeOf(ref.fullRef)?.focus();
      });
      return node;
    };
    const toggle = (list: "solo" | "hidden") => () => {
      const next = store.toggleRefFilter(list, ref.fullRef);
      hooks.filter(next.solo, next.hidden);
    };
    menu.setAttribute("aria-label", ref.name);
    menu.replaceChildren(
      entry("Solo", solo.includes(ref.fullRef), toggle("solo")),
      entry("Hide", hidden.includes(ref.fullRef), toggle("hidden")),
      entry("Pin", pinned.includes(ref.fullRef), () => store.togglePin(ref.fullRef)),
      ...(solo.length + hidden.length > 0
        ? [
            entry("Show every branch", null, () => {
              store.setRefFilters([], []);
              hooks.filter([], []);
            }),
          ]
        : []),
    );
    menu.hidden = false;
    menu.style.left = `${Math.max(0, Math.min(x, app.clientWidth - menu.offsetWidth))}px`;
    menu.style.top = `${Math.max(0, Math.min(y, window.innerHeight - menu.offsetHeight))}px`;
    (menu.firstElementChild as HTMLElement).focus();
  };

  const menuBelow = (ref: Ref) => {
    const at = nodeOf(ref.fullRef).getBoundingClientRect();
    openMenu(ref, at.left + 18, at.bottom);
  };

  menu.addEventListener("keydown", (event) => {
    const entries = [...menu.children] as HTMLElement[];
    const at = entries.indexOf(document.activeElement as HTMLElement);
    if (event.key === "ArrowDown") entries[(at + 1) % entries.length]?.focus();
    else if (event.key === "ArrowUp") entries[(at + entries.length - 1) % entries.length]?.focus();
    else if (event.key === "Escape") {
      closeMenu();
      (tree.querySelector('[tabindex="0"]') as HTMLElement | null)?.focus();
    } else return;
    event.preventDefault();
  });
  menu.addEventListener("focusout", (event) => {
    if (!menu.contains(event.relatedTarget as Node | null)) closeMenu();
  });
  // WebKit gives a clicked button no focus, so a press in the menu must not take it from the menu either.
  menu.addEventListener("mousedown", (event) => event.preventDefault());

  const item = (row: Row): HTMLElement => {
    if (row.kind === "section") {
      const node = el("div", {
        class: "section",
        text: `${row.open ? "▾" : "▸"} ${row.label}${row.count === null ? "" : ` (${row.count})`}`,
        attrs: { role: "treeitem", "aria-level": "1", "aria-expanded": String(row.open) },
      });
      node.dataset.id = row.id;
      node.addEventListener("click", () => {
        store.select(row.id);
        store.toggle(row.id);
      });
      return node;
    }
    if (row.kind === "item") {
      const { item: entry } = row;
      const node = el("div", { class: "ref", attrs: { role: "treeitem", "aria-level": "2", title: entry.title } }, [
        ...(entry.tone ? [el("span", { class: `dot ${entry.tone}`, attrs: { "aria-hidden": "true" } })] : []),
        el("span", { class: "name", text: entry.name }),
        el("span", { class: "detail", text: entry.detail }),
      ]);
      node.dataset.id = row.id;
      node.addEventListener("click", () => {
        focusRow(row);
        pick(entry, false);
      });
      // A pull request's page; the others did their work at the first click.
      if (entry.action.kind === "pull") node.addEventListener("dblclick", () => pick(entry, true));
      return node;
    }
    const { ref } = row;
    const { solo, hidden, pinned } = store.state;
    const marks = [
      solo.includes(ref.fullRef) ? "solo" : "",
      hidden.includes(ref.fullRef) ? "hidden" : "",
      pinned.includes(ref.fullRef) ? "pinned" : "",
    ].filter(Boolean);
    const more = el("button", {
      class: "more",
      text: "⋯",
      // The keyboard has `Shift+F10`; a button inside a tree item is for the pointer.
      attrs: { type: "button", tabindex: "-1", "aria-hidden": "true", title: "Solo, hide or pin" },
    });
    more.addEventListener("click", (event) => {
      event.stopPropagation();
      store.select(ref.fullRef);
      menuBelow(ref);
    });
    more.addEventListener("dblclick", (event) => event.stopPropagation());
    const node = el(
      "div",
      {
        class: `ref${ref.current ? " current" : ""}${hidden.includes(ref.fullRef) ? " left-out" : ""}`,
        attrs: { role: "treeitem", "aria-level": "2", title: ref.name },
      },
      [
        el("span", { class: "name", text: ref.name }),
        el("span", { class: "detail", text: [...marks, ref.detail].filter(Boolean).join(" ") }),
        more,
      ],
    );
    node.addEventListener("contextmenu", (event) => {
      event.preventDefault();
      store.select(ref.fullRef);
      openMenu(ref, event.clientX, event.clientY);
    });
    if (ref.current) node.setAttribute("aria-current", "true");
    node.dataset.id = row.id;
    node.addEventListener("click", () => {
      focusRow(row);
      hooks.reveal(ref.fullRef, ref.hash);
    });
    node.addEventListener("dblclick", () => void store.choose(ref));
    return node;
  };

  /** Each header with its rows under it in a box of their own, which scrolls when the panel has no room for all. */
  function sections(all: Row[]): HTMLElement[] {
    const groups: Array<{ head: Row; body: Row[] }> = [];
    for (const row of all) {
      if (row.kind === "section") groups.push({ head: row, body: [] });
      else groups.at(-1)?.body.push(row);
    }
    return groups.map(({ head, body }) => {
      const group = el("div", { class: "group", attrs: { role: "none" } }, [item(head)]);
      if (body.length > 0) {
        const rowsBox = el("div", { class: "group-rows", attrs: { role: "group" } }, body.map(item));
        rowsBox.dataset.section = head.id;
        // A short section keeps all its rows, a long one at least four, before they are shared out.
        group.style.minHeight = `${(Math.min(body.length, 4) + 1) * 24 + 1}px`;
        group.append(rowsBox);
        group.classList.add("open");
      }
      return group;
    });
  }

  function render(state: State): void {
    rows = rowsOf(state);
    if (filter.value !== state.filter) filter.value = state.filter;
    // Drawn again only when a row differs: a click must not lose the row it started on.
    const key = JSON.stringify([
      state.phase,
      state.filter,
      version(state.refs),
      state.solo,
      state.hidden,
      state.pinned,
      rows.filter((r) => r.kind !== "ref"),
    ]);
    const hadFocus = tree.contains(document.activeElement);
    if (drawn !== key) {
      drawn = key;
      // Each section keeps its place through a redraw.
      const scrolled = new Map(
        [...tree.querySelectorAll<HTMLElement>(".group-rows")].map((n) => [n.dataset.section, n.scrollTop]),
      );
      tree.replaceChildren(...(state.phase === "ready" ? sections(rows) : []));
      for (const n of tree.querySelectorAll<HTMLElement>(".group-rows")) {
        n.scrollTop = scrolled.get(n.dataset.section) ?? 0;
      }
    }
    const current = rows.some((r) => r.id === state.selected) ? state.selected : rows[0]?.id;
    for (const node of rowNodes()) {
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
  const versions = new WeakMap<State["refs"], number>();
  let lists = 0;
  function version(refs: State["refs"]): number {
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
    if (event.key === "ContextMenu" || (event.key === "F10" && event.shiftKey)) {
      const on = rows.find((r) => nodeOf(r.id) === event.target);
      if (on?.kind !== "ref") return;
      event.preventDefault();
      menuBelow(on.ref);
      return;
    }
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
        else if (row.kind === "item") pick(row.item, true);
        else void store.choose(row.ref);
        break;
      case " ":
        if (row.kind === "section") store.toggle(row.id);
        else if (row.kind === "item") pick(row.item, false);
        else hooks.reveal(row.ref.fullRef, row.ref.hash);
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
      const first = rows.find((r) => r.kind !== "section") ?? rows[0];
      if (first) focusRow(first);
    } else return;
    event.preventDefault();
  });

  render(store.state);
  return store.subscribe(render);
}
