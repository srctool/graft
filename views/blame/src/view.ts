// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The blame page's DOM: the file's lines, each run of them under the commit that wrote it. */

import type { BlameCommit } from "@srctool/graft-protocol";
import { button, el, relativeTime } from "@srctool/graft-shared";
import { type BlameStore, type Group, groups, type State, uncommitted } from "./store.ts";

export interface Hooks {
  /** Selects a commit in the history. */
  reveal(hash: string): void;
  /** Blames the version before a commit. */
  before(hash: string, path: string, pathB64: string | undefined): void;
}

const full = (time: number) => new Date(time * 1000).toLocaleString(undefined, { dateStyle: "medium" });

export function mountBlame(host: HTMLElement, store: BlameStore, hooks: Hooks): () => void {
  const { path, rev } = store.target;
  const bar = el("div", { class: "bar" }, [
    el("h1", { class: "title", text: `Blame: ${path}` }),
    el("span", { class: "meta", text: rev === "worktree" ? "Working tree" : `At ${rev.slice(0, 7)}` }),
  ]);
  const body = el("div", { class: "blame-body" });
  host.replaceChildren(bar, body);

  function heading(group: Group, commit: BlameCommit): HTMLElement {
    if (uncommitted(commit.hash)) {
      return el("div", { class: "who" }, [el("span", { class: "meta", text: "Not committed yet" })]);
    }
    const age = relativeTime(new Date(commit.time * 1000).toISOString());
    const label = `${commit.hash.slice(0, 7)} by ${commit.author}, ${full(commit.time)}: ${commit.subject}`;
    const pick = button("", label, () => hooks.reveal(commit.hash));
    pick.className = "commit";
    pick.title = label;
    pick.append(
      el("code", { text: commit.hash.slice(0, 7) }),
      el("span", { class: "author", text: commit.author }),
      el("span", { class: "meta", text: age }),
      el("span", { class: "subject", text: commit.subject }),
    );
    const previous = group.lines[0]?.previous;
    const earlier = previous
      ? [
          button("↶", `Blame before ${commit.hash.slice(0, 7)}`, () =>
            hooks.before(previous.hash, previous.path, previous.pathB64),
          ),
        ]
      : [];
    return el("div", { class: "who" }, [pick, ...earlier]);
  }

  function render(state: State): void {
    if (state.phase === "loading") {
      body.replaceChildren(el("p", { class: "empty", text: "Reading…" }));
      return;
    }
    if (!state.blame) {
      body.replaceChildren(el("p", { class: "problem", text: state.problem ?? "", attrs: { role: "alert" } }));
      return;
    }
    const { commits, lines } = state.blame;
    if (lines.length === 0) {
      body.replaceChildren(el("p", { class: "empty", text: "The file is empty." }));
      return;
    }
    const top = body.scrollTop;
    body.replaceChildren(
      ...groups(state.blame).map((group) => {
        const commit = commits[group.commit] as BlameCommit;
        const rows = group.lines.map((line) =>
          el("div", { class: "line" }, [
            el("span", { class: "number", text: String(line.finalLine), attrs: { "aria-hidden": "true" } }),
            el("span", { class: "code", text: line.text }),
          ]),
        );
        const section = el("section", { class: "run" }, [heading(group, commit), el("div", {}, rows)]);
        // Lines off screen are not laid out, so a long file still scrolls smoothly.
        section.style.containIntrinsicSize = `auto ${group.lines.length * 1.6}em`;
        return section;
      }),
    );
    body.scrollTop = top;
  }

  render(store.state);
  return store.subscribe(render);
}
