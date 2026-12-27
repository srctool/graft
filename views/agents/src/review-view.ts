// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The review's DOM: the open file's hunks with what can be done with each, the comments, and the finishing. */

import type { Hunk, ReviewComment } from "@srctool/graft-protocol";
import { button, el } from "@srctool/graft-shared";
import { feedbackOf, type ReviewStore, type State } from "./review.ts";
import { isActive } from "./summary.ts";

type Group = "committed" | "loose" | "accepted";

const GROUPS: ReadonlyArray<[Group, string]> = [
  ["committed", "Committed by the agent"],
  ["loose", "Not reviewed"],
  ["accepted", "Accepted"],
];

export interface ReviewHooks {
  copy(text: string): Promise<void>;
}

export function mountReview(host: HTMLElement, store: ReviewStore, hooks: ReviewHooks): () => void {
  const status = el("p", { class: "review-note", attrs: { role: "status", "aria-live": "polite" } });
  const problem = el("p", { class: "problem", attrs: { role: "alert" } });
  const warning = el("p", { class: "warning", text: "The agent is writing files now: review may collide with it." });
  const hunks = el("div", { class: "hunks" });
  const comments = el("div", { class: "comments" });

  // Kept on screen through redraws, so a message being typed is not lost.
  const message = el("textarea", { attrs: { "aria-label": "Commit message", rows: "2" } });
  const finish = el("div", { class: "finish" }, [
    el("label", {}, [el("span", { text: "Commit message" }), message]),
    el("div", { class: "actions" }, [
      button("Commit accepted", "Commit accepted", () => {
        if (!message.value.trim()) return message.focus();
        void store.commit(message.value).then((done) => {
          if (done) message.value = "";
        });
      }),
      button("Merge into base", "Merge into base", () => void store.merge()),
      button("Copy feedback", "Copy feedback", () => {
        const agent = store.state.agent;
        const text = agent?.branch ? feedbackOf(store.state.comments, agent.branch) : "";
        if (!text) return store.tell("There are no open comments.");
        void hooks.copy(text).then(
          () => store.tell("Copied. Paste it to the agent."),
          () => store.tell(null, "The comments could not be copied."),
        );
      }),
    ]),
  ]);
  host.replaceChildren(status, problem, warning, hunks, comments, finish);

  /** The comment being written: under which hunk, and what. */
  let draft: { hunk: string; line: string; text: string } | null = null;
  let drawn = "";

  function commentBox(path: string, hunk: Hunk): HTMLElement {
    const line = el("input", { attrs: { type: "number", "aria-label": "Line", min: "1" } });
    const text = el("textarea", { attrs: { "aria-label": "Comment", rows: "2" } });
    line.value = draft?.line ?? "";
    text.value = draft?.text ?? "";
    line.addEventListener("input", () => {
      if (draft) draft.line = line.value;
    });
    text.addEventListener("input", () => {
      if (draft) draft.text = text.value;
    });
    return el("div", { class: "comment-box" }, [
      line,
      text,
      button("Add comment", "Add comment", () => {
        const at = Number(line.value);
        if (!Number.isInteger(at) || at < 1 || !text.value.trim()) return text.focus();
        const kept = draft;
        draft = null;
        void store.comment(path, at, text.value).then((added) => {
          if (!added) draft = kept;
          redraw();
        });
      }),
      button("Cancel", "Cancel the comment", () => {
        draft = null;
        redraw();
      }),
    ]);
  }

  function hunkCard(path: string, group: Group, hunk: Hunk): HTMLElement {
    const act = (text: string, run: () => void) => button(text, `${text} ${hunk.header}`, run);
    const id = `${group}:${hunk.id}`;
    const actions = [
      ...(group === "loose" ? [act("Accept", () => void store.accept(path, hunk.id))] : []),
      ...(group === "accepted" ? [act("Unaccept", () => void store.unaccept(path, hunk.id))] : []),
      ...(group === "accepted" ? [] : [act("Reject", () => void store.reject(path, hunk.id, group === "committed"))]),
      act("Comment", () => {
        const first = hunk.lines.find((l) => l.kind === "added") ?? hunk.lines[0];
        draft = { hunk: id, line: String(first?.newNo ?? hunk.newStart), text: "" };
        redraw();
      }),
    ];
    const sign = { context: " ", added: "+", removed: "−" };
    return el("article", { class: "hunk", attrs: { "aria-label": hunk.header } }, [
      el("header", {}, [el("code", { text: hunk.header }), ...actions]),
      el(
        "pre",
        {},
        hunk.lines.map((l) => el("span", { class: l.kind, text: `${sign[l.kind]}${l.text}\n` })),
      ),
      ...(draft?.hunk === id ? [commentBox(path, hunk)] : []),
    ]);
  }

  function hunksOf(state: State): HTMLElement[] {
    const file = state.file;
    if (!file) return [];
    const title = el("h3", { text: file.path });
    if (file.untracked) {
      return [
        title,
        el("p", { text: "A new file, not committed." }),
        el("div", { class: "actions" }, [
          button("Accept file", "Accept file", () => void store.accept(file.path, null)),
          button("Reject file", "Reject file", () => void store.rejectFile(file.path)),
        ]),
      ];
    }
    const shown = GROUPS.filter(([group]) => file[group].length > 0).flatMap(([group, label]) => [
      el("h4", { text: label }),
      ...file[group].map((hunk) => hunkCard(file.path, group, hunk)),
    ]);
    const none = file.unreadable ? "This file can't be shown in parts." : "Nothing left to review in this file.";
    return [title, ...(shown.length > 0 ? shown : [el("p", { text: none })])];
  }

  function commentRow(comment: ReviewComment): HTMLElement {
    return el("li", {}, [
      el("span", { text: `${comment.path}:${comment.line}: ${comment.text}` }),
      button("Resolve", `Resolve comment ${comment.id}`, () => void store.resolve(comment.id)),
    ]);
  }

  function redraw(): void {
    drawn = "";
    render(store.state);
  }

  function render(state: State): void {
    host.hidden = !state.agent;
    status.textContent = state.busy ? "Working…" : (state.notice ?? "");
    status.hidden = status.textContent === "";
    problem.textContent = state.problem ?? "";
    problem.hidden = problem.textContent === "";
    warning.hidden = !state.agent || !isActive(state.agent, Date.now());
    const open = state.comments.filter((c) => c.branch === state.agent?.branch && !c.resolved);
    const key = JSON.stringify([state.file, open]);
    // Drawn again only when it differs, so a click and what is being typed are not lost.
    if (key === drawn) return;
    drawn = key;
    hunks.replaceChildren(...hunksOf(state));
    comments.replaceChildren(
      ...(open.length > 0 ? [el("h3", { text: "Comments" }), el("ul", {}, open.map(commentRow))] : []),
    );
  }

  render(store.state);
  return store.subscribe(render);
}
