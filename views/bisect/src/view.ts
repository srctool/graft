// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The Bisect page's DOM: the form that starts one, or the commit under test with what is left. */

import type { Bisect, BisectCommit } from "@srctool/graft-protocol";
import { button, el } from "@srctool/graft-shared";
import type { BisectStore, State } from "./store.ts";

export interface BisectHooks {
  copy(text: string): void;
}

const field = (label: string, value = "") => {
  const input = el("input", { attrs: { type: "text", "aria-label": label, spellcheck: "false" } });
  input.value = value;
  return { input, node: el("label", {}, [el("span", { text: label }), input]) };
};

const check = (label: string) => {
  const input = el("input", { attrs: { type: "checkbox" } });
  return { input, node: el("label", { class: "check" }, [input, el("span", { text: label })]) };
};

const short = (commit: BisectCommit) => `${commit.id.slice(0, 7)} ${commit.subject}`;

export function mountBisect(host: HTMLElement, store: BisectStore, hooks: BisectHooks): () => void {
  const bad = field("Bad commit", "HEAD");
  const good = field("Good commit");
  const termOld = field("Word for good (optional)");
  const termNew = field("Word for bad (optional)");
  const firstParent = check("First parent only");
  const here = check("Run in this working tree, not a temporary one");
  const saved = el("textarea", { attrs: { "aria-label": "Saved bisect log", rows: "3", spellcheck: "false" } });
  const start = () => {
    if (!good.input.value.trim()) return good.input.focus();
    void store.start({
      bad: bad.input.value.trim() || "HEAD",
      good: good.input.value.trim(),
      termOld: termOld.input.value.trim(),
      termNew: termNew.input.value.trim(),
      firstParent: firstParent.input.checked,
      here: here.input.checked,
    });
  };
  const form = el("div", { class: "start" }, [
    el("p", { text: "Find the commit that introduced a bug, between a bad commit and a good one." }),
    bad.node,
    good.node,
    termOld.node,
    termNew.node,
    firstParent.node,
    here.node,
    button("Start", "Start the bisect", start),
    el("details", {}, [
      el("summary", { text: "Replay a saved log" }),
      saved,
      button("Replay", "Replay the saved log", () => {
        if (!saved.value.trim()) return saved.focus();
        void store.replay(saved.value.trim(), here.input.checked);
      }),
    ]),
  ]);
  const running = el("div", { class: "running" });
  const note = el("p", { class: "note", attrs: { role: "status", "aria-live": "polite" } });
  const problem = el("p", { class: "problem", attrs: { role: "alert" } });
  host.replaceChildren(el("h1", { class: "title", text: "Bisect" }), note, problem, form, running);

  let drawn = "";

  function commands(text: string): HTMLElement {
    return el("div", { class: "command" }, [
      el("code", { text }),
      button("Copy", "Copy the command", () => hooks.copy(text)),
    ]);
  }

  function draw(b: Bisect): HTMLElement[] {
    const found = b.found;
    const out: HTMLElement[] = [];
    if (found) {
      out.push(
        el("h2", { text: `The first ${b.termNew} commit` }),
        el("p", { class: "commit", text: short(found) }),
        el("div", { class: "actions" }, [
          button("Copy hash", "Copy the commit hash", () => hooks.copy(found.id)),
          button("Revert it", "Revert the commit", () => void store.revert(found.id)),
          button("Copy log", "Copy the bisect log", () => hooks.copy(b.log)),
          button("Finish", "Finish the bisect", () => void store.reset()),
        ]),
      );
    } else if (b.current) {
      out.push(
        el("h2", { text: "Try this commit" }),
        el("p", { class: "commit", text: short(b.current) }),
        el("p", {
          text: `${b.left} left after this one, about ${b.steps} ${b.steps === 1 ? "step" : "steps"}.`,
        }),
        el("p", {
          class: "hint",
          text: b.temporary ? `Its files are in ${b.folder}` : "Its files are checked out here.",
        }),
        el("div", { class: "actions" }, [
          button(b.termOld, `This commit is ${b.termOld}`, () => void store.mark("good")),
          button(b.termNew, `This commit is ${b.termNew}`, () => void store.mark("bad")),
          button("Skip", "Skip this commit", () => void store.mark("skip")),
          button("Abort", "Abort the bisect", () => void store.reset()),
        ]),
        el("p", { class: "hint", text: "To let a command decide, run it in a terminal (exit 0 is good, 125 skips):" }),
        commands(`git -C "${b.folder}" bisect run <command>`),
        button("Refresh", "Read the bisect again", () => void store.load()),
      );
    }
    if (b.range.length > 0 && !found) {
      out.push(
        el("h2", { text: "Still in range" }),
        el(
          "ul",
          { attrs: { "aria-label": "Commits still in range" } },
          b.range.map((c) => el("li", { text: short(c) })),
        ),
      );
    }
    return out;
  }

  function render(state: State): void {
    note.textContent = state.busy ? "Working…" : (state.notice ?? (state.phase === "loading" ? "Reading…" : ""));
    note.hidden = note.textContent === "";
    problem.textContent = state.problem ?? "";
    problem.hidden = problem.textContent === "";
    form.hidden = state.phase !== "ready" || state.bisect !== null;
    const key = JSON.stringify(state.bisect);
    if (key === drawn) return;
    drawn = key;
    running.replaceChildren(...(state.bisect ? draw(state.bisect) : []));
  }

  render(store.state);
  return store.subscribe(render);
}
