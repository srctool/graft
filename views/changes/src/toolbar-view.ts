// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The toolbar's DOM: the branch button and its popup, then Pull, Push and Fetch. */

import { button, el } from "@srctool/graft-shared";
import { countsOf, type PopupItem, PULL_MODES, popupItems, type ToolbarState, type ToolbarStore } from "./toolbar.ts";

export function mountToolbar(host: HTMLElement, store: ToolbarStore): () => void {
  const branch = el("button", {
    class: "branch-button",
    attrs: { type: "button", "aria-haspopup": "listbox", "aria-expanded": "false", "aria-label": "Branch" },
  });
  const counts = el("span", { class: "counts", attrs: { "aria-label": "Ahead and behind" } });
  /** A button with a mark before its word; the word is what it is called and what changes while it runs. */
  const marked = (mark: string, word: string) => {
    const label = el("span", { text: word });
    const node = el("button", { class: "marked", attrs: { type: "button" } }, [
      el("span", { class: "mark", text: mark, attrs: { "aria-hidden": "true" } }),
      label,
    ]);
    return { node, label };
  };
  const { node: pull, label: pullLabel } = marked("↓", "Pull");
  const pullMore = el("button", {
    class: "more",
    attrs: { type: "button", "aria-haspopup": "menu", "aria-expanded": "false", "aria-label": "Pull options" },
    text: "▾",
  });
  const { node: push, label: pushLabel } = marked("↑", "Push");
  const { node: fetchButton, label: fetchLabel } = marked("⇣", "Fetch");
  const pullMenu = el("div", { class: "menu", attrs: { role: "menu", "aria-label": "Pull with" } });
  pullMenu.hidden = true;
  for (const { mode, label } of PULL_MODES) {
    const item = button(label, `Pull: ${label}`, () => {
      setMenu(false);
      void store.pull(mode);
    });
    item.setAttribute("role", "menuitem");
    pullMenu.append(item);
  }

  const filter = el("input", {
    class: "filter",
    attrs: {
      type: "text",
      role: "combobox",
      "aria-label": "Filter branches",
      "aria-controls": "branch-list",
      "aria-expanded": "true",
      placeholder: "Find or create a branch",
      autocomplete: "off",
    },
  });
  const list = el("ul", {
    class: "branch-list",
    attrs: { id: "branch-list", role: "listbox", "aria-label": "Branches" },
  });
  const popup = el("div", { class: "popup" }, [filter, list]);
  popup.hidden = true;
  const status = el("div", { class: "toolbar-status", attrs: { role: "status", "aria-live": "polite" } });
  const problem = el("div", { class: "toolbar-problem" });

  host.replaceChildren(
    el("div", { class: "toolbar-row" }, [
      branch,
      counts,
      el("span", { class: "grow" }),
      pull,
      pullMore,
      push,
      fetchButton,
    ]),
    pullMenu,
    popup,
    problem,
    status,
  );

  let active = 0;
  let items: PopupItem[] = [];

  function setMenu(open: boolean): void {
    pullMenu.hidden = !open;
    pullMore.setAttribute("aria-expanded", String(open));
  }

  function choose(item: PopupItem | undefined): void {
    if (!item || item.disabled) return;
    if (item.kind === "create") void store.createBranch(item.ref);
    else void store.checkout(item.ref);
  }

  function drawItems(state: ToolbarState): void {
    items = state.branches ? popupItems(state.branches, state.filter) : [];
    active = Math.min(active, Math.max(items.length - 1, 0));
    list.replaceChildren(
      ...items.map((item, i) => {
        const li = el(
          "li",
          {
            class: `option${item.current ? " current" : ""}${item.disabled && !item.current ? " disabled" : ""}${i === active ? " active" : ""}`,
            attrs: {
              role: "option",
              id: `branch-${i}`,
              "aria-selected": String(i === active),
              "aria-disabled": String(item.disabled !== null),
            },
          },
          [
            el("span", { class: "name", text: item.label }),
            el("span", { class: "detail", text: item.current ? "current" : item.detail }),
          ],
        );
        li.addEventListener("mousedown", (event) => event.preventDefault());
        li.addEventListener("click", () => choose(item));
        return li;
      }),
    );
    filter.setAttribute("aria-activedescendant", items.length > 0 ? `branch-${active}` : "");
    if (state.branches && items.length === 0) list.append(el("li", { class: "empty", text: "No branch matches." }));
  }

  branch.addEventListener("click", () => {
    if (store.state.popup) store.closePopup();
    else void store.openPopup().then(() => filter.focus());
  });
  filter.addEventListener("input", () => {
    active = 0;
    store.setFilter(filter.value);
  });
  filter.addEventListener("keydown", (event) => {
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const step = event.key === "ArrowDown" ? 1 : -1;
      if (items.length > 0) active = (active + step + items.length) % items.length;
      drawItems(store.state);
    } else if (event.key === "Enter") {
      event.preventDefault();
      choose(items[active]);
    } else if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      store.closePopup();
      branch.focus();
    }
  });
  pull.addEventListener("click", () => void store.pull());
  pullMore.addEventListener("click", () => setMenu(pullMenu.hidden === true));
  push.addEventListener("click", () => void store.push());
  fetchButton.addEventListener("click", () => void store.fetch());
  host.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && !pullMenu.hidden) {
      setMenu(false);
      pullMore.focus();
    }
  });

  let drawn: unknown[] = [];
  let errorDrawn: unknown = null;

  function render(s: ToolbarState): void {
    const snap = s.snapshot;
    const name = snap ? (snap.branch ?? (snap.head ? "Detached HEAD" : "No commits yet")) : "…";
    branch.textContent = `${name} ▾`;
    branch.setAttribute("aria-expanded", String(s.popup));
    counts.textContent = snap ? (snap.upstreamGone ? "upstream gone" : countsOf(snap.ahead, snap.behind)) : "";
    const idle = s.busy === null;
    pull.disabled = !idle || !snap?.branch || !snap.upstream;
    pullMore.disabled = pull.disabled;
    push.disabled = !idle || !snap?.branch;
    fetchButton.disabled = !idle;
    pull.title = snap?.branch && !snap.upstream ? "This branch has no upstream to pull from." : "";
    pushLabel.textContent = snap?.branch && !snap.upstream ? "Publish" : "Push";
    pullLabel.textContent = s.busy === "pull" ? "Pulling…" : "Pull";
    if (s.busy === "push") pushLabel.textContent = "Pushing…";
    fetchLabel.textContent = s.busy === "fetch" ? "Fetching…" : "Fetch";

    popup.hidden = !s.popup;
    if (s.popup) {
      if (filter.value !== s.filter) filter.value = s.filter;
      const key = [s.branches, s.filter, active];
      if (key.some((v, i) => v !== drawn[i])) {
        drawn = key;
        drawItems(s);
      }
    } else {
      drawn = [];
    }
    if (errorDrawn !== s.error) {
      errorDrawn = s.error;
      problem.replaceChildren(
        ...(s.error
          ? [
              el("div", { class: "problem", attrs: { role: "alert" } }, [
                el("p", { text: s.error.message }),
                el("p", { class: "code", text: s.error.code }),
                ...(s.error.detail
                  ? [el("details", {}, [el("summary", { text: "Show output" }), el("pre", { text: s.error.detail })])]
                  : []),
                button("Dismiss", "Dismiss the error", () => store.dismissError()),
              ]),
            ]
          : []),
      );
    }
    status.textContent = s.notice ?? "";
  }

  render(store.state);
  return store.subscribe(render);
}
