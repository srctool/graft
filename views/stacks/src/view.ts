// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The stacks page's DOM: a list per stack, the trunk last as in a history, and what can be done with each. */

import type { PipelineState, Stack, StackBranch } from "@srctool/graft-protocol";
import { button, el } from "@srctool/graft-shared";
import type { StacksStore, State } from "./store.ts";

export interface StacksHooks {
  openPull(number: number): void;
}

const CHECKS: Partial<Record<PipelineState, string>> = {
  success: "checks passed",
  failure: "checks failed",
  running: "checks running",
};

const UPSTREAM: Record<StackBranch["upstream"], string> = {
  none: "not pushed",
  same: "",
  ahead: "to push",
  behind: "behind its upstream",
  diverged: "rewritten, to push",
};

const field = (label: string) =>
  el("input", { attrs: { type: "text", "aria-label": label, placeholder: label, spellcheck: "false" } });

export function mountStacks(host: HTMLElement, store: StacksStore, hooks: StacksHooks): () => void {
  const name = field("New branch name");
  const create = () => {
    if (!name.value.trim()) return name.focus();
    void store.create(name.value.trim()).then(() => {
      if (!store.state.problem) name.value = "";
    });
  };
  name.addEventListener("keydown", (event) => {
    if (event.key === "Enter") create();
  });
  const branch = field("Branch");
  const parent = field("Parent");
  const adopt = button("Set parent", "Set a branch's parent", () => {
    if (!branch.value.trim()) return branch.focus();
    void store.setParent(branch.value.trim(), parent.value.trim() || null);
  });
  const note = el("p", { class: "note", attrs: { role: "status", "aria-live": "polite" } });
  const problem = el("p", { class: "problem", attrs: { role: "alert" } });
  const stacks = el("div", { class: "list" });
  host.replaceChildren(
    el("div", { class: "bar" }, [
      el("h1", { class: "title", text: "Stacks" }),
      name,
      button("New branch on top", "Create a branch on the current one", create),
    ]),
    el("div", { class: "bar" }, [branch, parent, adopt]),
    note,
    problem,
    stacks,
  );

  let drawn = "";

  function row(state: State, b: StackBranch): HTMLElement {
    const pull = state.pulls[b.name];
    const about = [
      `${b.commits} ${b.commits === 1 ? "commit" : "commits"} on ${b.parent}`,
      UPSTREAM[b.upstream],
      CHECKS[state.checks[b.head] ?? "queued"] ?? "",
      b.elsewhere ? `in ${b.elsewhere}` : "",
    ];
    return el("li", { attrs: { "aria-label": b.name } }, [
      el("span", { class: "name", text: b.name }),
      ...(state.list?.current === b.name ? [el("span", { class: "badge", text: "current" })] : []),
      ...(b.needsRestack ? [el("span", { class: "badge warn", text: "needs restack" })] : []),
      ...(pull
        ? [button(`#${pull.number} ${pull.state}`, `Pull request ${pull.number}`, () => hooks.openPull(pull.number))]
        : []),
      el("span", { class: "about", text: about.filter(Boolean).join(" · ") }),
      ...(pull?.state === "merged"
        ? [
            button("Delete merged branch", `Delete the merged branch ${b.name}`, () => {
              void store.act("remove", b.name);
            }),
          ]
        : []),
    ]);
  }

  function stack(state: State, s: Stack): HTMLElement {
    const bottom = s.branches[0]?.name ?? s.trunk;
    return el("section", { attrs: { "aria-label": `Stack on ${s.trunk}` } }, [
      el("h2", { text: `On ${s.trunk}` }),
      el(
        "ul",
        {},
        [...s.branches].reverse().map((b) => row(state, b)),
      ),
      el("div", { class: "actions" }, [
        button("Restack", `Restack the stack on ${s.trunk}`, () => void store.act("restack", bottom)),
        button("Sync", `Fetch and restack the stack on ${s.trunk}`, () => void store.act("sync", bottom)),
        button("Push", `Push the stack on ${s.trunk}`, () => void store.act("push", bottom)),
        ...(state.repo ? [button("Submit", `Submit the stack on ${s.trunk}`, () => void store.submit(bottom))] : []),
      ]),
    ]);
  }

  function render(state: State): void {
    const empty = state.list !== null && state.list.stacks.length === 0;
    note.textContent = state.busy
      ? "Working…"
      : (state.notice ?? (state.list === null ? "Reading…" : empty ? "No stacks yet." : ""));
    note.hidden = note.textContent === "";
    problem.textContent = state.problem ?? "";
    problem.hidden = problem.textContent === "";
    const key = JSON.stringify([state.list, state.repo, state.pulls, state.checks]);
    if (key === drawn) return;
    drawn = key;
    stacks.replaceChildren(...(state.list?.stacks ?? []).map((s) => stack(state, s)));
  }

  render(store.state);
  return store.subscribe(render);
}
