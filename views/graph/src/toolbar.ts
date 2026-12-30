// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The bar above the history: search, the filters, and solo or hide for each branch. */

import type { BranchesResult, SearchKind } from "@srctool/graft-protocol";
import { button, el, type Sidecar } from "@srctool/graft-shared";
import type { GraphStore, Search, State } from "./store.ts";

const KINDS: [SearchKind, string][] = [
  ["message", "Message"],
  ["author", "Author"],
  ["hash", "Hash"],
  ["path", "File path"],
  ["content", "Changed text"],
  ["authorType", "Author type"],
];

const TYPES: [string, string][] = [
  ["person", "People"],
  ["aiAssisted", "AI co-authored"],
  ["bot", "Bots"],
];

export function searchText(search: Search | null): string {
  if (!search) return "";
  if (search.busy) return "Searching…";
  if (search.problem) return `${search.problem.message} (${search.problem.code})`;
  if (search.total === 0) return "No matches.";
  const more = search.total > search.indices.length ? `${search.indices.length} of ` : "";
  return `${search.at + 1} of ${more}${search.total}`;
}

const option = (value: string, text: string) => el("option", { text, attrs: { value } });

export function mountToolbar(
  host: HTMLElement,
  store: GraphStore,
  branches: () => Promise<BranchesResult>,
  compare?: () => void,
): () => void {
  const kind = el(
    "select",
    { attrs: { "aria-label": "Search in" } },
    KINDS.map(([v, t]) => option(v, t)),
  );
  const query = el("input", { attrs: { type: "search", "aria-label": "Search commits", placeholder: "Search" } });
  const type = el(
    "select",
    { attrs: { "aria-label": "Author type" } },
    TYPES.map(([v, t]) => option(v, t)),
  );
  const count = el("span", { class: "found", attrs: { role: "status", "aria-live": "polite" } });
  const run = () => {
    const chosen = kind.value as SearchKind;
    void store.find(chosen, chosen === "authorType" ? type.value : query.value);
  };
  const previous = button("‹", "Previous match", () => void store.step(-1));
  const next = button("›", "Next match", () => void store.step(1));
  const showKind = () => {
    const byType = kind.value === "authorType";
    query.hidden = byType;
    type.hidden = !byType;
  };
  kind.addEventListener("change", () => {
    showKind();
    run();
  });
  type.addEventListener("change", run);
  query.addEventListener("keydown", (event) => {
    if (event.key !== "Enter") return;
    // Enter again on the same words goes to the next match.
    if (store.state.search?.query === query.value) void store.step(event.shiftKey ? -1 : 1);
    else run();
  });
  query.addEventListener("input", () => {
    if (query.value === "") run();
  });
  showKind();

  const scope = el("select", { attrs: { "aria-label": "Branches shown" } }, [
    option("all", "All branches"),
    option("current", "Current branch"),
  ]);
  scope.addEventListener("change", () => void store.setFilters({ currentOnly: scope.value === "current" }));
  const check = (text: string, key: "hideRemotes" | "firstParent") => {
    const box = el("input", { attrs: { type: "checkbox" } });
    box.checked = store.state.filters[key];
    box.addEventListener("change", () => void store.setFilters({ [key]: box.checked }));
    return el("label", {}, [box, document.createTextNode(` ${text}`)]);
  };
  const list = el("div", { class: "branches", attrs: { role: "group", "aria-label": "Branches" } });
  list.hidden = true;
  let known: BranchesResult | null = null;

  const drawBranches = (state: State) => {
    if (list.hidden || !known) return;
    const rows = [
      ...known.local.map((b) => [b.name, `refs/heads/${b.name}`] as const),
      ...known.remote.filter((b) => !b.name.endsWith("/HEAD")).map((b) => [b.name, `refs/remotes/${b.name}`] as const),
    ].map(([name, ref]) => {
      const toggle = (which: "solo" | "hidden", text: string) => {
        const node = button(text, `${text} ${name}`, () => void store.toggleRef(which, ref));
        node.setAttribute("aria-pressed", String(state.filters[which].includes(ref)));
        return node;
      };
      return el("div", { class: "branch" }, [
        el("span", { class: "branch-name", text: name }),
        toggle("solo", "Solo"),
        toggle("hidden", "Hide"),
      ]);
    });
    const clear = button("Show everything", "Show every branch", () => void store.setFilters({ solo: [], hidden: [] }));
    clear.disabled = state.filters.solo.length + state.filters.hidden.length === 0;
    list.replaceChildren(clear, ...rows);
  };
  const open = button("Branches…", "Solo or hide branches", () => {
    list.hidden = !list.hidden;
    open.setAttribute("aria-expanded", String(!list.hidden));
    if (list.hidden) return;
    void branches()
      .then((result) => {
        known = result;
        drawBranches(store.state);
      })
      .catch(() => {
        list.replaceChildren(el("p", { class: "hint", text: "The branches couldn't be read." }));
      });
  });
  open.setAttribute("aria-expanded", "false");

  const filters = el("div", { class: "filters", attrs: { role: "group", "aria-label": "Filters" } }, [
    scope,
    check("Hide remotes", "hideRemotes"),
    check("First parent", "firstParent"),
    open,
  ]);
  filters.hidden = true;
  const filter = button("Filter", "Filter", () => {
    filters.hidden = !filters.hidden;
    if (filters.hidden) {
      list.hidden = true;
      open.setAttribute("aria-expanded", "false");
    }
    filter.setAttribute("aria-expanded", String(!filters.hidden));
  });
  filter.setAttribute("aria-expanded", "false");
  host.replaceChildren(
    el("div", { class: "find" }, [
      kind,
      query,
      type,
      previous,
      next,
      count,
      filter,
      ...(compare ? [button("Compare…", "Compare branches", compare)] : []),
    ]),
    filters,
    list,
  );

  let drawn: { filters: unknown; search: unknown } | null = null;
  const render = (state: State) => {
    if (drawn && drawn.filters === state.filters && drawn.search === state.search) return;
    drawn = { filters: state.filters, search: state.search };
    scope.value = state.filters.currentOnly ? "current" : "all";
    scope.disabled = state.filters.solo.length > 0;
    // A filter that is on shows on the button, since the row that holds it may be closed.
    const { currentOnly, hideRemotes, firstParent, solo, hidden } = state.filters;
    const on = [currentOnly, hideRemotes, firstParent, solo.length > 0, hidden.length > 0].filter(Boolean).length;
    filter.textContent = on ? `Filter (${on})` : "Filter";
    count.textContent = searchText(state.search);
    const none = !state.search || state.search.indices.length === 0;
    previous.disabled = none;
    next.disabled = none;
    drawBranches(state);
  };
  if (store.state.search) {
    kind.value = store.state.search.kind;
    if (store.state.search.kind === "authorType") type.value = store.state.search.query;
    else query.value = store.state.search.query;
    showKind();
  }
  render(store.state);
  return store.subscribe(render);
}

/** What `graft.branches` answers, for one repository. */
export const branchesOf = (sidecar: Sidecar, root: string) => () => sidecar.call("graft.branches", { root });
