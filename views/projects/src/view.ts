// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** A project board: its columns by status, each card opening its issue or pull request. Read only. */

import type { BoardCard, HostedRepo } from "@srctool/graft-protocol";
import { button, el } from "@srctool/graft-shared";
import type { ProjectsStore, State } from "./store.ts";

export interface ProjectsHooks {
  /** The user opened a card of this repository. */
  open(kind: "issue" | "pull", number: number): void;
}

const here = (card: BoardCard, repo: HostedRepo) =>
  card.repo?.toLowerCase() === `${repo.owner}/${repo.name}`.toLowerCase();

function cardNode(card: BoardCard, repo: HostedRepo, hooks: ProjectsHooks): HTMLElement {
  const where = card.kind === "draft" ? "Draft" : `${here(card, repo) ? "" : card.repo}#${card.number}`;
  const meta = el("span", { class: "meta", text: card.state ? `${where} · ${card.state}` : where });
  const { kind, number } = card;
  if (kind === "draft" || number === null || !here(card, repo)) {
    return el("li", {}, [el("span", { class: "name", text: card.title }), meta]);
  }
  const open = button(card.title, `Open ${kind === "pull" ? "pull request" : "issue"} ${number}: ${card.title}`, () =>
    hooks.open(kind, number),
  );
  return el("li", {}, [open, meta]);
}

export function mountProjects(app: HTMLElement, store: ProjectsStore, hooks: ProjectsHooks): () => void {
  const select = el("select", { attrs: { "aria-label": "Project" } });
  select.addEventListener("change", () => void store.choose(select.value));
  const refresh = button("Refresh", "Read the projects again", () => void store.load());
  const status = el("p", { class: "hint", attrs: { role: "status", "aria-live": "polite" } });
  const problem = el("p", { class: "problem", attrs: { role: "alert" } });
  const board = el("div", { class: "board" });
  app.replaceChildren(
    el("h1", { text: "Project boards" }),
    el("div", { class: "bar" }, [select, refresh]),
    problem,
    status,
    board,
  );

  const said = (state: State): string => {
    if (state.phase === "loading" || state.reading) return "Loading…";
    if (state.phase === "signedOut") return "Sign in to GitHub from Pull Requests or Issues to see project boards.";
    if (state.phase === "noRemote") return "No remote of this repository is on github.com.";
    if (state.phase === "ready" && state.projects.length === 0)
      return "No project boards for this repository or its owner.";
    const notes = [];
    if (state.board?.truncated) notes.push("Only the first 300 items are shown.");
    if (state.board?.hidden) notes.push(`${state.board.hidden} items are not visible to this account.`);
    return notes.join(" ");
  };

  const draw = (state: State) => {
    select.hidden = state.projects.length === 0;
    select.replaceChildren(
      ...state.projects.map((p) =>
        el("option", { text: `${p.title} #${p.number}${p.closed ? " (closed)" : ""}`, attrs: { value: p.id } }),
      ),
    );
    select.value = state.chosen ?? "";
    status.textContent = said(state);
    problem.textContent = state.problem ?? "";
    problem.hidden = !state.problem;
    const { repo } = state;
    board.replaceChildren(
      ...(repo ? (state.board?.columns ?? []) : []).map((column) =>
        el("section", { attrs: { "aria-label": column.name } }, [
          el("h2", { text: `${column.name} · ${column.cards.length}` }),
          el(
            "ul",
            {},
            column.cards.map((c) => cardNode(c, repo as HostedRepo, hooks)),
          ),
        ]),
      ),
    );
  };
  draw(store.state);
  const stop = store.subscribe(draw);
  return () => {
    stop();
    app.replaceChildren();
  };
}
