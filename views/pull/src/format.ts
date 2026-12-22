// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The words of the pull request page. */

import type { ChangedFile, ChangeRequest, PullDetailResult, TimelineItem } from "@srctool/graft-protocol";

export function plural(n: number, one: string, many = `${one}s`): string {
  return `${n} ${n === 1 ? one : many}`;
}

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

export function reviewVerdict(verdict: Extract<TimelineItem, { kind: "review" }>["verdict"]): string {
  switch (verdict) {
    case "approved":
      return "approved these changes";
    case "changesRequested":
      return "requested changes";
    case "dismissed":
      return "had their review dismissed";
    case "pending":
      return "has a review pending";
    default:
      return "reviewed";
  }
}

export function eventText(item: Extract<TimelineItem, { kind: "event" }>): string {
  const actor = who(item.actor);
  switch (item.event) {
    case "closed":
      return `${actor} closed this`;
    case "merged":
      return `${actor} merged this`;
    case "reopened":
      return `${actor} reopened this`;
    case "readyForReview":
      return `${actor} marked this ready for review`;
    case "convertedToDraft":
      return `${actor} converted this to a draft`;
    case "labeled":
      return `${actor} added the label ${item.detail ?? ""}`.trim();
    case "unlabeled":
      return `${actor} removed the label ${item.detail ?? ""}`.trim();
  }
}

/** A, M, D, R or C, as git writes them. */
export function statusLetter(status: ChangedFile["status"]): string {
  return { added: "A", modified: "M", removed: "D", renamed: "R", copied: "C" }[status];
}

/** Only a github.com page may be opened from a URL that came with the data. */
export function isGithubUrl(url: string): boolean {
  return url.startsWith("https://github.com/");
}
