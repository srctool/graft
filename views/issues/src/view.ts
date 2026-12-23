// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The issue list: the shared hosted list with an issue's row. */

import type { Issue } from "@srctool/graft-protocol";
import {
  el,
  issueRowLabel,
  issueStateLabel,
  type ListRow,
  labelChips,
  mountList,
  relativeTime,
} from "@srctool/graft-shared";
import type { IssuesStore } from "./store.ts";

export interface IssuesHooks {
  /** The user opened an issue. */
  open(issue: Issue): void;
}

export function mountIssues(app: HTMLElement, store: IssuesStore, hooks: IssuesHooks): () => void {
  return mountList(app, store, {
    heading: "Issues",
    noun: "issues",
    scopes: [
      ["all", "All issues"],
      ["author", "Created by me"],
      ["assigned", "Assigned to me"],
    ],
    row,
    open: hooks.open,
  });
}

function row(issue: Issue): ListRow {
  const dot = el("span", {
    class: `dot ${issue.state === "open" ? "pass" : "none"}`,
    attrs: { "aria-hidden": "true", title: issueStateLabel(issue) },
  });
  const head = el("div", { class: "head" }, [
    el("span", { class: "name", text: issue.title }),
    ...labelChips(issue.labels),
  ]);
  const by = issue.author ? ` by ${issue.author.login}` : "";
  const meta = el("div", {
    class: "meta",
    text: `#${issue.number}${by} · updated ${relativeTime(issue.updatedAt)}`,
  });
  const side = el("div", { class: "side" }, [
    el("span", { class: `state ${issue.state}`, text: issueStateLabel(issue) }),
  ]);
  if (issue.assignees.length > 0) {
    side.append(el("span", { class: "assignees", text: issue.assignees.map((a) => a.login).join(", ") }));
  }
  side.append(el("span", { class: "comments", text: String(issue.comments), attrs: { title: "Comments" } }));
  return {
    classes: issue.state,
    label: issueRowLabel(issue),
    nodes: [dot, el("div", { class: "main" }, [head, meta]), side],
  };
}
