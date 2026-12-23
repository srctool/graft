// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The words of the pull request page. */

import type { ChangedFile, ChangeRequest, PullDetailResult } from "@srctool/graft-protocol";
import { plural } from "@srctool/graft-shared";

export { eventText, isGithubUrl, plural, reviewVerdict } from "@srctool/graft-shared";

const who = (person: { login: string } | null) => person?.login ?? "Someone";

/** The head branch, with its repository's owner in front when it is a fork. */
export function headLabel(request: ChangeRequest): string {
  return request.headRepo ? `${request.headRepo.owner}:${request.headRef}` : request.headRef;
}

/** "wiki wants to merge 3 commits from feat/x into main". */
export function headline(detail: PullDetailResult): string {
  const { request, commits } = detail;
  const verb =
    request.state === "merged" ? "merged" : request.state === "closed" ? "wanted to merge" : "wants to merge";
  return `${who(request.author)} ${verb} ${plural(commits, "commit")} from ${headLabel(request)} into ${request.baseRef}`;
}

export function mergeText(detail: PullDetailResult): string {
  const { request, mergeable } = detail;
  if (request.state === "merged") return "This pull request is merged.";
  if (request.state === "closed") return "This pull request is closed.";
  if (request.draft) return "This is still a draft.";
  if (mergeable === "conflicting") return "This branch has conflicts that must be resolved.";
  if (mergeable === "mergeable") return "No conflicts with the base branch.";
  return "GitHub is still checking whether it can be merged.";
}

/** A, M, D, R or C, as git writes them. */
export function statusLetter(status: ChangedFile["status"]): string {
  return { added: "A", modified: "M", removed: "D", renamed: "R", copied: "C" }[status];
}
