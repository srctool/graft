// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The pull request list's DOM. Everything shown is text from GitHub put in with `textContent`: a title can hold
 * anything, and nothing here parses it. Read only: no control writes to GitHub.
 */

import type { ChangeRequest } from "@srctool/graft-protocol";
import { button, el } from "@srctool/graft-shared";
import { checksLabel, checksTone, relativeTime, resetText, reviewLabel, rowLabel, stateLabel } from "./format.ts";
import type { Listing, PullsStore, Scope, State } from "./store.ts";

export interface PullsHooks {
  /** The user opened a pull request. */
  open(pull: ChangeRequest): void;
}

const SCOPES: ReadonlyArray<readonly [Scope, string]> = [
  ["all", "All pull requests"],
  ["author", "Created by me"],
  ["reviewRequested", "Review requested from me"],
];

export function mountPulls(app: HTMLElement, store: PullsStore, hooks: PullsHooks): () => void {
  const title = el("h1", { class: "title" });
  const tabs = el("div", { class: "tabs", attrs: { role: "group", "aria-label": "State" } });
  const scope = el("select", { class: "scope", attrs: { "aria-label": "Show" } });
  for (const [value, text] of SCOPES) scope.append(el("option", { text, attrs: { value } }));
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

  function problemBox(state: State): HTMLElement {
    const problem = state.problem;
    const box = el("div", { class: "empty problem", attrs: { role: "alert" } });
    if (problem?.code === "GRAFT-S-HOSTING-RATELIMIT") {
      box.append(
        el("h2", { text: "GitHub's request limit is used up" }),
        el("p", { text: `${resetText(problem.resetsAt)} The list is read again when you press Retry.` }),
      );
    } else {
      box.append(
        el("h2", { text: "The pull requests could not be read" }),
        el("p", { text: problem?.message ?? "Something went wrong." }),
      );
    }
    if (problem) box.append(el("p", { class: "code", text: problem.code }));
    box.append(action("Retry", "Read the pull requests again", () => void store.load()));
    return box;
  }

  function signInBox(state: State): HTMLElement {
    const form = el("form", { class: "empty signin" });
    form.append(
      el("h2", { text: "Sign in to GitHub" }),
      el("p", {
        text: "Graft reads pull requests, issues and checks with a personal access token. It is kept in the system keychain and never written to a file.",
      }),
    );
    const input = el("input", {
      attrs: {
        type: "password",
        autocomplete: "off",
        spellcheck: "false",
        "aria-label": "Personal access token",
        placeholder: "Personal access token",
      },
    });
    const submit = el("button", { class: "action", text: "Sign in", attrs: { type: "submit" } });
    submit.disabled = state.signingIn;
    form.append(el("div", { class: "row" }, [input, submit]));
    form.addEventListener("submit", (event) => {
      event.preventDefault();
      const token = input.value.trim();
      input.value = "";
      if (token) void store.signIn(token);
    });
    if (state.ghAvailable) {
      const gh = button(
        "Use the GitHub CLI",
        "Sign in with the token of the GitHub CLI",
        () => void store.signInWithGh(),
      );
      gh.disabled = state.signingIn;
      form.append(gh);
    }
    if (state.signInProblem) {
      form.append(
        el("p", { class: "error", text: state.signInProblem.message, attrs: { role: "alert" } }),
        el("p", { class: "code", text: state.signInProblem.code }),
      );
    }
    return form;
  }

  function row(pull: ChangeRequest, index: number): HTMLElement {
    const li = el("li", {
      class: `row ${pull.state}${pull.draft ? " draft" : ""}`,
      attrs: {
        role: "option",
        tabindex: index === active ? "0" : "-1",
        "aria-selected": index === active ? "true" : "false",
        "aria-label": rowLabel(pull),
        "data-number": String(pull.number),
      },
    });
    const tone = checksTone(pull.checks?.state ?? null);
    const dot = el("span", {
      class: `dot ${tone}`,
      attrs: { title: checksLabel(pull.checks?.state ?? null), "aria-hidden": "true" },
    });
    const head = el("div", { class: "head" }, [el("span", { class: "name", text: pull.title })]);
    for (const label of pull.labels) {
      head.append(
        el("span", { class: "label", text: label.name, attrs: { style: `--label: #${safeColor(label.color)}` } }),
      );
    }
    const meta = el("div", { class: "meta" });
    const by = pull.author ? ` by ${pull.author.login}` : "";
    meta.textContent = `#${pull.number}${by} · ${pull.headRef} → ${pull.baseRef} · updated ${relativeTime(pull.updatedAt)}`;
    const main = el("div", { class: "main" }, [head, meta]);
    const side = el("div", { class: "side" });
    side.append(
      el("span", {
        class: `state ${pull.draft && pull.state === "open" ? "draft" : pull.state}`,
        text: stateLabel(pull),
      }),
    );
    const review = reviewLabel(pull.review);
    if (review) side.append(el("span", { class: `review ${pull.review}`, text: review }));
    side.append(el("span", { class: "comments", text: String(pull.comments), attrs: { title: "Comments" } }));
    li.append(dot, main, side);
    li.addEventListener("click", () => {
      active = index;
      hooks.open(pull);
    });
    return li;
  }

  function listBox(state: State): HTMLElement {
    if (state.items.length === 0) {
      const none = state.scope === "all" ? "" : " that match";
      return el("div", { class: "empty" }, [
        el("h2", { text: `No ${state.listing} pull requests${none}` }),
        el("p", { text: state.repo ? `${state.repo.owner}/${state.repo.name} has none to show here.` : "" }),
      ]);
    }
    if (active >= state.items.length) active = 0;
    const ul = el("ul", { class: "list", attrs: { role: "listbox", "aria-label": "Pull requests" } });
    state.items.forEach((pull, i) => {
      ul.append(row(pull, i));
    });
    ul.addEventListener("keydown", (event) => {
      const items = [...ul.children] as HTMLElement[];
      let next = active;
      if (event.key === "ArrowDown") next = Math.min(items.length - 1, active + 1);
      else if (event.key === "ArrowUp") next = Math.max(0, active - 1);
      else if (event.key === "Home") next = 0;
      else if (event.key === "End") next = items.length - 1;
      else if (event.key === "Enter" || event.key === " ") {
        const pull = state.items[active];
        if (pull) hooks.open(pull);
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

  function draw(state: State): void {
    const focused = list?.contains(document.activeElement) ?? false;
    list = null;
    title.textContent = state.repo ? `Pull requests · ${state.repo.owner}/${state.repo.name}` : "Pull requests";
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

    switch (state.phase) {
      case "loading":
        body.replaceChildren(el("div", { class: "empty", text: "Reading pull requests…", attrs: { role: "status" } }));
        break;
      case "signedOut":
        body.replaceChildren(signInBox(state));
        break;
      case "noRemote":
        body.replaceChildren(
          el("div", { class: "empty" }, [
            el("h2", { text: "No GitHub repository" }),
            el("p", { text: "This project has no remote on github.com, so there are no pull requests to show." }),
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

    foot.replaceChildren();
    foot.hidden = state.phase !== "ready" || state.items.length === 0;
    if (!foot.hidden) {
      const count = state.total !== null ? `${state.items.length} of ${state.total}` : String(state.items.length);
      foot.append(el("span", { class: "count", text: `${count} pull requests` }));
      if (state.next) {
        const more = button(
          state.loadingMore ? "Loading…" : "Load more",
          "Load more pull requests",
          () => void store.more(),
        );
        more.disabled = state.loadingMore;
        foot.append(more);
      }
    }
  }

  draw(store.state);
  return store.subscribe(draw);
}

function action(text: string, label: string, run: () => void): HTMLButtonElement {
  const b = button(text, label, run);
  // The name a screen reader says starts with the visible text.
  b.setAttribute("aria-label", `${text}: ${label}`);
  b.classList.add("action");
  return b;
}

/** Six hex digits, or a neutral gray: a label color goes into a style, so it is checked first. */
function safeColor(color: string): string {
  return /^[0-9a-fA-F]{6}$/.test(color) ? color : "888888";
}
