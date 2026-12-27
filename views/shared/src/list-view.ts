// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * A hosted list's DOM (pull requests, issues). Everything shown is text from GitHub put in with `textContent`: a
 * title can hold anything, and nothing here parses it. Read only: no control writes to GitHub.
 */

import { button, el } from "./dom.ts";
import { signInForm } from "./hosting.ts";
import { resetText } from "./hosting-format.ts";
import type { Listing, ListState, ListStore, Scope } from "./list-store.ts";

export interface ListRow {
  classes: string;
  /** What a screen reader says for the row. */
  label: string;
  nodes: Node[];
}

export interface ListViewOptions<T> {
  /** "Pull requests" and "pull requests". */
  heading: string;
  noun: string;
  scopes: ReadonlyArray<readonly [Scope, string]>;
  row(item: T): ListRow;
  /** The user opened one. */
  open(item: T): void;
}

export function mountList<T>(app: HTMLElement, store: ListStore<T>, options: ListViewOptions<T>): () => void {
  const { noun, heading } = options;
  const title = el("h1", { class: "title" });
  const tabs = el("div", { class: "tabs", attrs: { role: "group", "aria-label": "State" } });
  const scope = el("select", { class: "scope", attrs: { "aria-label": "Show" } });
  for (const [value, text] of options.scopes) scope.append(el("option", { text, attrs: { value } }));
  scope.addEventListener("change", () => void store.setScope(scope.value as Scope));
  const refresh = button("Refresh", "Refresh the list", () => void store.refresh());
  refresh.classList.add("action");
  const bar = el("header", { class: "bar" }, [title, tabs, scope, refresh]);
  const notice = el("div", { class: "notice", attrs: { role: "status" } });
  const body = el("div", { class: "body" });
  const foot = el("footer", { class: "foot" });
  app.replaceChildren(bar, notice, body, foot);

  const tabButtons = new Map<Listing, HTMLButtonElement>();
  for (const [value, text] of [
    ["open", "Open"],
    ["closed", "Closed"],
  ] as const) {
    const b = el("button", { class: "tab", text, attrs: { type: "button", "aria-pressed": "false" } });
    b.addEventListener("click", () => void store.setListing(value));
    tabButtons.set(value, b);
    tabs.append(b);
  }

  let list: HTMLElement | null = null;
  let active = 0;
  /**
   * What the body and the foot were drawn from. A click on an unfocused panel reads the list again, and drawing the
   * same rows anew between the press and the release of that click would lose it.
   */
  let bodyKey = "";
  let footKey = "";

  function problemBox(state: ListState<T>): HTMLElement {
    const problem = state.problem;
    const box = el("div", { class: "empty problem", attrs: { role: "alert" } });
    if (problem?.code === "GRAFT-S-HOSTING-RATELIMIT") {
      box.append(
        el("h2", { text: "GitHub's request limit is used up" }),
        el("p", { text: `${resetText(problem.resetsAt)} The list is read again when you press Retry.` }),
      );
    } else {
      box.append(
        el("h2", { text: `The ${noun} could not be read` }),
        el("p", { text: problem?.message ?? "Something went wrong." }),
      );
    }
    if (problem) box.append(el("p", { class: "code", text: problem.code }));
    box.append(action("Retry", `Read the ${noun} again`, () => void store.load()));
    return box;
  }

  function row(item: T, index: number): HTMLElement {
    const content = options.row(item);
    const li = el("li", {
      class: `row ${content.classes}`,
      attrs: {
        role: "option",
        tabindex: index === active ? "0" : "-1",
        "aria-selected": index === active ? "true" : "false",
        "aria-label": content.label,
      },
    });
    li.append(...content.nodes);
    li.addEventListener("click", () => {
      active = index;
      options.open(item);
    });
    return li;
  }

  function listBox(state: ListState<T>): HTMLElement {
    if (state.items.length === 0) {
      const none = state.scope === "all" ? "" : " that match";
      return el("div", { class: "empty" }, [
        el("h2", { text: `No ${state.listing} ${noun}${none}` }),
        el("p", { text: state.repo ? `${state.repo.owner}/${state.repo.name} has none to show here.` : "" }),
      ]);
    }
    if (active >= state.items.length) active = 0;
    const ul = el("ul", { class: "list", attrs: { role: "listbox", "aria-label": heading } });
    state.items.forEach((item, i) => {
      ul.append(row(item, i));
    });
    ul.addEventListener("keydown", (event) => {
      const items = [...ul.children] as HTMLElement[];
      let next = active;
      if (event.key === "ArrowDown") next = Math.min(items.length - 1, active + 1);
      else if (event.key === "ArrowUp") next = Math.max(0, active - 1);
      else if (event.key === "Home") next = 0;
      else if (event.key === "End") next = items.length - 1;
      else if (event.key === "Enter" || event.key === " ") {
        const item = state.items[active];
        if (item) options.open(item);
        event.preventDefault();
        return;
      } else return;
      event.preventDefault();
      items[active]?.setAttribute("tabindex", "-1");
      items[active]?.setAttribute("aria-selected", "false");
      active = next;
      const target = items[active];
      target?.setAttribute("tabindex", "0");
      target?.setAttribute("aria-selected", "true");
      target?.focus();
    });
    list = ul;
    return ul;
  }

  function drawBody(state: ListState<T>): void {
    const focused = list?.contains(document.activeElement) ?? false;
    // The minute: the rows say how long ago things happened.
    const key = JSON.stringify([
      state.phase,
      state.phase === "ready" ? [state.listing, state.scope, state.repo, state.items, minute()] : null,
      state.phase === "signedOut" ? [state.ghAvailable, state.signingIn, state.signInProblem] : null,
      state.phase === "failed" ? state.problem : null,
    ]);
    if (key === bodyKey) return;
    bodyKey = key;
    list = null;
    switch (state.phase) {
      case "loading":
        body.replaceChildren(el("div", { class: "empty", text: `Reading ${noun}…`, attrs: { role: "status" } }));
        break;
      case "signedOut":
        body.replaceChildren(
          signInForm({
            ghAvailable: state.ghAvailable,
            signingIn: state.signingIn,
            problem: state.signInProblem,
            onToken: (token) => void store.signIn(token),
            onGh: () => void store.signInWithGh(),
          }),
        );
        break;
      case "noRemote":
        body.replaceChildren(
          el("div", { class: "empty" }, [
            el("h2", { text: "No GitHub repository" }),
            el("p", { text: `This project has no remote on github.com, so there are no ${noun} to show.` }),
          ]),
        );
        break;
      case "failed":
        body.replaceChildren(problemBox(state));
        break;
      case "ready": {
        body.replaceChildren(listBox(state));
        // The keyboard stays where it was when the list is drawn again (a refresh).
        if (focused) ((list as HTMLElement | null)?.children[active] as HTMLElement | undefined)?.focus();
        break;
      }
    }
  }

  function draw(state: ListState<T>): void {
    title.textContent = state.repo ? `${heading} · ${state.repo.owner}/${state.repo.name}` : heading;
    for (const [value, b] of tabButtons) b.setAttribute("aria-pressed", String(state.listing === value));
    scope.value = state.scope;
    const usable = state.phase === "ready" || (state.phase === "failed" && state.repo !== null);
    tabs.hidden = scope.hidden = refresh.hidden = !usable;
    refresh.disabled = state.refreshing;
    refresh.textContent = state.refreshing ? "Refreshing…" : "Refresh";

    notice.hidden = true;
    notice.textContent = "";
    if (state.phase === "ready" && state.problem) {
      notice.hidden = false;
      notice.textContent =
        state.problem.code === "GRAFT-S-HOSTING-RATELIMIT"
          ? `GitHub's request limit is used up. ${resetText(state.problem.resetsAt)} This list may be out of date.`
          : `The list could not be refreshed (${state.problem.code}). It may be out of date.`;
    } else if (state.rateLimit && state.rateLimit.remaining * 10 < state.rateLimit.limit) {
      notice.hidden = false;
      notice.textContent = `${state.rateLimit.remaining} of ${state.rateLimit.limit} GitHub requests left this hour.`;
    }

    drawBody(state);

    const key = JSON.stringify([state.phase, state.items.length, state.total, state.next, state.loadingMore]);
    if (key === footKey) return;
    footKey = key;
    foot.replaceChildren();
    foot.hidden = state.phase !== "ready" || state.items.length === 0;
    if (!foot.hidden) {
      const count = state.total !== null ? `${state.items.length} of ${state.total}` : String(state.items.length);
      foot.append(el("span", { class: "count", text: `${count} ${noun}` }));
      if (state.next) {
        const more = button(state.loadingMore ? "Loading…" : "Load more", `Load more ${noun}`, () => void store.more());
        more.disabled = state.loadingMore;
        foot.append(more);
      }
    }
  }

  draw(store.state);
  return store.subscribe(draw);
}

const minute = () => Math.floor(Date.now() / 60_000);

function action(text: string, label: string, run: () => void): HTMLButtonElement {
  const b = button(text, label, run);
  // The name a screen reader says starts with the visible text.
  b.setAttribute("aria-label", `${text}: ${label}`);
  b.classList.add("action");
  return b;
}
