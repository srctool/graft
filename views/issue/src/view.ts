// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The issue's page, laid out like github.com's in Graft's style: header, the description and comments, and a
 * sidebar. Read only: nothing here writes to GitHub.
 */

import type { IssueDetailResult } from "@srctool/graft-protocol";
import {
  actionButton,
  card,
  el,
  isGithubUrl,
  issueStateLabel,
  labelChips,
  linkAsker,
  peopleLines,
  relativeTime,
  resetText,
  sideSection,
  signInForm,
  timelineItem,
} from "@srctool/graft-shared";
import { mountActions } from "./actions.ts";
import type { IssueStore, State } from "./store.ts";

export interface IssueHooks {
  /** Opens a web link in the system browser. The view has already asked the user for a link from a description. */
  openExternal(url: string): void;
}

export function mountIssue(app: HTMLElement, store: IssueStore, hooks: IssueHooks): () => void {
  const header = el("header", { class: "header" });
  const notice = el("div", { class: "notice", attrs: { role: "status" } });
  const linkAsk = el("div", { class: "link-ask" });
  const main = el("div", { class: "panel" });
  const side = el("aside", { class: "sidebar", attrs: { "aria-label": "Details" } });
  const body = el("div", { class: "columns" }, [main, side]);
  const state = el("div", { class: "state-body" });
  app.replaceChildren(header, notice, linkAsk, body, state);

  const openLink = linkAsker(linkAsk, hooks.openExternal);
  const actions = mountActions(store);

  function headerNodes(detail: IssueDetailResult): Node[] {
    const { issue } = detail;
    const open = actionButton("Open on GitHub", "Open on github.com", () => hooks.openExternal(issue.url));
    open.hidden = !isGithubUrl(issue.url);
    return [
      el("h1", { class: "title" }, [
        el("span", { text: issue.title }),
        el("span", { class: "number", text: ` #${issue.number}` }),
      ]),
      el("div", { class: "sub" }, [
        el("span", { class: `chip state ${issue.state}`, text: issueStateLabel(issue) }),
        el("span", {
          class: "who",
          text: `${issue.author?.login ?? "Someone"} opened this ${relativeTime(issue.createdAt)}`,
        }),
        actionButton("Refresh", "Read the issue again", () => void store.refresh()),
        open,
      ]),
    ];
  }

  function conversation(detail: IssueDetailResult): Node[] {
    const { issue } = detail;
    const out: Node[] = [
      card(issue.author, "opened this", issue.createdAt, detail.body, openLink, "No description provided."),
      ...detail.timeline.map((item) => timelineItem(item, openLink)),
    ];
    if (detail.timelineTruncated) {
      out.push(el("p", { class: "none", text: "Only the first 100 entries of the conversation are shown." }));
    }
    return out;
  }

  const sidebar = ({ issue, milestone }: IssueDetailResult): Node[] => [
    sideSection("Assignees", peopleLines(issue.assignees), "No one assigned"),
    sideSection("Labels", labelChips(issue.labels), "None yet"),
    sideSection("Milestone", milestone ? [el("p", { text: milestone })] : [], "No milestone"),
  ];

  function problemNode(s: State): Node {
    switch (s.phase) {
      case "signedOut":
        return signInForm({
          ghAvailable: s.ghAvailable,
          signingIn: s.signingIn,
          problem: s.signInProblem,
          onToken: (token) => void store.signIn(token),
          onGh: () => void store.signInWithGh(),
        });
      case "noRemote":
        return el("div", { class: "empty" }, [
          el("h2", { text: "No GitHub repository" }),
          el("p", { text: "This project has no remote on github.com, so there is no issue to show." }),
        ]);
      case "failed": {
        const limited = s.problem?.code === "GRAFT-S-HOSTING-RATELIMIT";
        return el("div", { class: "empty", attrs: { role: "alert" } }, [
          el("h2", { text: limited ? "GitHub's request limit is used up" : "The issue could not be read" }),
          el("p", {
            text: limited ? resetText(s.problem?.resetsAt ?? null) : (s.problem?.message ?? "Something went wrong."),
          }),
          el("p", { class: "code", text: s.problem?.code ?? "" }),
          actionButton("Retry", "Read the issue again", () => void store.load()),
        ]);
      }
      default:
        return el("p", { class: "empty", text: "Reading the issue…", attrs: { role: "status" } });
    }
  }

  // A refresh every minute must not redraw what did not change: that would lose the focus and the reader's place.
  let drawn = "";
  function draw(s: State): void {
    const signature = JSON.stringify([s, new Date().getMinutes()], (key, value) =>
      key === "rateLimit" || key === "refreshing" ? undefined : value,
    );
    const refresh = header.querySelector<HTMLButtonElement>("button");
    if (refresh) refresh.disabled = s.refreshing;
    if (signature === drawn) return;
    drawn = signature;

    const detail = s.phase === "ready" ? s.detail : null;
    header.hidden = body.hidden = !detail;
    state.hidden = detail !== null;
    notice.hidden = !(detail && s.problem);
    notice.textContent =
      detail && s.problem ? `It could not be refreshed (${s.problem.code}). It may be out of date.` : "";
    if (!detail) {
      state.replaceChildren(problemNode(s));
      return;
    }
    header.replaceChildren(...headerNodes(detail));
    main.replaceChildren(...conversation(detail), actions(detail));
    side.replaceChildren(...sidebar(detail));
  }

  draw(store.state);
  return store.subscribe(draw);
}
