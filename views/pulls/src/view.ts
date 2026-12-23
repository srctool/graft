// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The pull request list: the shared hosted list with a pull request's row. */

import type { ChangeRequest } from "@srctool/graft-protocol";
import {
  checksLabel,
  checksTone,
  el,
  type ListRow,
  mountList,
  relativeTime,
  reviewLabel,
  rowLabel,
  safeColor,
  stateLabel,
} from "@srctool/graft-shared";
import type { PullsStore } from "./store.ts";

export interface PullsHooks {
  /** The user opened a pull request. */
  open(pull: ChangeRequest): void;
}

export function mountPulls(app: HTMLElement, store: PullsStore, hooks: PullsHooks): () => void {
  return mountList(app, store, {
    heading: "Pull requests",
    noun: "pull requests",
    scopes: [
      ["all", "All pull requests"],
      ["author", "Created by me"],
      ["reviewRequested", "Review requested from me"],
    ],
    row,
    open: hooks.open,
  });
}

function row(pull: ChangeRequest): ListRow {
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
  return {
    classes: `${pull.state}${pull.draft ? " draft" : ""}`,
    label: rowLabel(pull),
    nodes: [dot, main, side],
  };
}
