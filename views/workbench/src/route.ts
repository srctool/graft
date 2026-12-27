// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** What a resource URI handed to the workbench (`openers.handle`) asks for. The URI forms are in `target.ts`. */

import {
  parseDiffUri,
  parseIssueUri,
  parseListUri,
  parsePullUri,
  parseReviewUri,
  type Target,
} from "@srctool/graft-shared";

export type Page =
  | { kind: "graph" }
  | { kind: "diff"; target: Target }
  | { kind: "pull" | "issue"; number: number }
  | { kind: "pulls" | "issues" | "history" | "reflog" | "compare" | "work" };

/**
 * `root` is the project's root even for a file in a submodule, whose target has the submodule's folder: pages are
 * kept per project. `null` when the URI is not Graft's, so the opener leaves it to the next one.
 */
export function routeOf(uri: string): { root: string; page: Page } | { root: string; review: string[] } | null {
  const id = /^croft:\/\/local\/([^/?#]+)\//.exec(uri)?.[1];
  if (!id) return null;
  const root = `croft://local/${id}/`;
  const review = parseReviewUri(uri);
  if (review) return { root, review: review.paths };
  const pull = parsePullUri(uri);
  if (pull) return { root, page: { kind: "pull", number: pull.number } };
  const issue = parseIssueUri(uri);
  if (issue) return { root, page: { kind: "issue", number: issue.number } };
  const list = parseListUri(uri);
  if (list) return { root, page: { kind: list } };
  const target = parseDiffUri(uri);
  return target ? { root, page: { kind: "diff", target } } : null;
}
