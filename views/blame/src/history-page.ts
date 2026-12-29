// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import {
  blameUri,
  button,
  diffUri,
  el,
  type FileTarget,
  ListPanel,
  opening,
  relativeTime,
  type Sidecar,
  type ViewHost,
} from "@srctool/graft-shared";
import { type HistoryState, HistoryStore } from "./history.ts";

const STATUS: Record<string, string> = {
  A: "added",
  M: "changed",
  D: "deleted",
  R: "renamed",
  C: "copied",
  T: "type changed",
};

export function mountFileHistory(host: HTMLElement, store: HistoryStore, open: (uri: string) => void): () => void {
  const { root, path } = store.target;
  const bar = el("div", { class: "bar" }, [el("h1", { class: "title", text: `History: ${path}` })]);
  const list = el("ul", { class: "list", attrs: { "aria-label": "Commits that changed the file" } });
  const note = el("div", { class: "history-note" });
  const more = button("Load more", "Load more", () => void store.more());
  host.replaceChildren(bar, el("div", { class: "blame-body" }, [note, list, more]));

  function render(state: HistoryState): void {
    const empty = state.phase === "ready" && state.commits.length === 0;
    note.replaceChildren(
      ...(state.phase === "loading" ? [el("p", { class: "empty", text: "Reading…" })] : []),
      ...(empty ? [el("p", { class: "empty", text: "No commit has this file yet." })] : []),
      ...(state.problem ? [el("p", { class: "problem", text: state.problem, attrs: { role: "alert" } })] : []),
    );
    more.hidden = state.commits.length < state.asked;
    list.replaceChildren(
      ...state.commits.map((c) => {
        const what = c.previousPath ? `${STATUS[c.status]} from ${c.previousPath}` : (STATUS[c.status] ?? c.status);
        const age = relativeTime(new Date(c.time * 1000).toISOString());
        const pick = el("button", { class: "entry", attrs: { type: "button" } }, [
          el("span", { class: "name", text: c.subject || "(no message)" }),
          el("span", { class: "meta", text: `${c.hash.slice(0, 7)} · ${c.author} · ${age} · ${what}` }),
        ]);
        pick.addEventListener("click", () => open(diffUri(root, c, { commit: c.hash })));
        const blame = button("Blame", `Blame at ${c.hash.slice(0, 7)}`, () => open(blameUri(root, c, c.hash)));
        // A commit that deleted the file has nothing to blame.
        blame.hidden = c.status === "D";
        return el("li", { class: "change" }, [pick, blame]);
      }),
    );
  }

  render(store.state);
  return store.subscribe(render);
}

export function fileHistoryPage(
  host: ViewHost,
  sidecar: Sidecar,
  target: FileTarget,
  open: (uri: string) => void,
): ListPanel<HistoryStore> {
  const store = new HistoryStore(opening(sidecar, target.root), target);
  return new ListPanel(host, target.root, store, (element, s) => mountFileHistory(element, s, open));
}
