// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import type { ReposRow } from "@srctool/graft-protocol";
import { button, el } from "@srctool/graft-shared";
import type { Repo, ReposStore, ReposViewState } from "./store.ts";

const OUTCOMES = {
  fetched: "Fetched",
  pulled: "Pulled",
  upToDate: "Up to date",
  skipped: "Skipped",
  failed: "Failed",
} as const;

/** Where the branch is, in words: "main · 2 behind · 1 changed". */
export function describe(row: ReposRow | null): string {
  if (!row) return "";
  if (!row.isRepo) return "Not a Git repository";
  const state = row.state;
  if (!state) return "";
  const parts = [state.branch ?? "Detached"];
  if (!state.upstream) parts.push("no upstream");
  else if (state.upstreamGone) parts.push("upstream gone");
  if (state.ahead) parts.push(`${state.ahead} ahead`);
  if (state.behind) parts.push(`${state.behind} behind`);
  if (state.changes) parts.push(`${state.changes} changed`);
  if (state.operation) parts.push(`${state.operation} under way`);
  return parts.join(" · ");
}

export function mountRepos(host: HTMLElement, store: ReposStore): () => void {
  const fetch = button("Fetch all", "Fetch all", () => void store.all("fetch"));
  const pull = button("Pull all", "Pull all", () => void store.all("pull"));
  const again = button("Refresh", "Refresh", () => void store.refresh());
  const bar = el("div", { class: "bar" }, [el("h1", { class: "title", text: "Repositories" }), fetch, pull, again]);
  const status = el("p", { class: "repos-status", attrs: { role: "status", "aria-live": "polite" } });
  const list = el("ul", { class: "list repos-list", attrs: { "aria-label": "Repositories" } });
  host.replaceChildren(el("div", { class: "repos" }, [bar, status, list]));

  const item = ({ name, row }: Repo) => {
    const outcome = row?.outcome ? `${OUTCOMES[row.outcome]}${row.reason ? `: ${row.reason}` : ""}` : "";
    return el("li", { attrs: { "aria-label": name } }, [
      el("span", { class: "name", text: name }),
      el("span", { class: "meta", text: describe(row) }),
      el("span", { class: row?.outcome === "failed" ? "outcome failed" : "outcome", text: outcome }),
    ]);
  };

  const draw = (state: ReposViewState) => {
    fetch.disabled = pull.disabled = again.disabled = state.busy !== null || state.phase !== "ready";
    again.disabled = state.busy !== null;
    if (state.busy) {
      const what = state.busy === "fetch" ? "Fetching" : "Pulling";
      status.textContent = `${what} ${state.repos.length} repositories… Croft's job list shows how far it is.`;
    } else if (state.problem) status.textContent = state.problem.message;
    else if (state.phase === "loading") status.textContent = "Reading your projects…";
    else status.textContent = state.repos.length ? "" : "No project is open.";
    list.replaceChildren(...state.repos.map(item));
  };
  draw(store.state);
  return store.subscribe(draw);
}
