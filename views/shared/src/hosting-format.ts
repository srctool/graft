// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import type { ChangeRequest, CheckState, Issue } from "@srctool/graft-protocol";

const UNITS: ReadonlyArray<readonly [string, number]> = [
  ["year", 365 * 24 * 3600],
  ["month", 30 * 24 * 3600],
  ["day", 24 * 3600],
  ["hour", 3600],
  ["minute", 60],
];

/** "3 hours ago", "just now": the list's time column. A time that does not parse, or lies ahead, is "just now". */
export function relativeTime(iso: string, now: number = Date.now()): string {
  const then = Date.parse(iso);
  if (Number.isNaN(then)) return iso;
  const seconds = Math.floor((now - then) / 1000);
  if (seconds < 45) return "just now";
  for (const [unit, size] of UNITS) {
    if (seconds >= size) {
      const n = Math.floor(seconds / size);
      return `${n} ${unit}${n === 1 ? "" : "s"} ago`;
    }
  }
  return "1 minute ago";
}

/** What the checks dot says, in words. `null` is a pull request with no checks. */
export function checksLabel(state: CheckState | null): string {
  switch (state) {
    case null:
      return "No checks";
    case "success":
      return "Checks passed";
    case "failure":
      return "Checks failed";
    case "queued":
    case "running":
      return "Checks running";
    case "cancelled":
      return "Checks cancelled";
    case "actionRequired":
      return "Checks need attention";
    default:
      return "Checks finished";
  }
}

/** The dot's color class: green, red, yellow or none. */
export function checksTone(state: CheckState | null): "pass" | "fail" | "wait" | "none" {
  if (state === "success") return "pass";
  if (state === "failure" || state === "actionRequired") return "fail";
  if (state === "queued" || state === "running") return "wait";
  return "none";
}

export function reviewLabel(review: ChangeRequest["review"]): string | null {
  switch (review) {
    case "approved":
      return "Approved";
    case "changesRequested":
      return "Changes requested";
    case "reviewRequired":
      return "Review required";
    default:
      return null;
  }
}

export function stateLabel(pull: ChangeRequest): string {
  if (pull.state === "merged") return "Merged";
  if (pull.state === "closed") return "Closed";
  return pull.draft ? "Draft" : "Open";
}

/** What a screen reader says for a row: number, title, state, who, the branches, checks, review, comments, when. */
export function rowLabel(pull: ChangeRequest, now: number = Date.now()): string {
  const parts = [`#${pull.number} ${pull.title}`, stateLabel(pull)];
  if (pull.author) parts.push(`by ${pull.author.login}`);
  parts.push(`${pull.headRef} into ${pull.baseRef}`);
  parts.push(checksLabel(pull.checks?.state ?? null));
  const review = reviewLabel(pull.review);
  if (review) parts.push(review);
  parts.push(`${pull.comments} ${pull.comments === 1 ? "comment" : "comments"}`);
  parts.push(`updated ${relativeTime(pull.updatedAt, now)}`);
  return parts.join(", ");
}

/** "resets in 12 minutes" for a rate limit, from the second it renews at. */
export function resetText(resetsAt: number | null, now: number = Date.now()): string {
  if (resetsAt === null) return "It renews within the hour.";
  const seconds = Math.max(0, Math.ceil(resetsAt - now / 1000));
  if (seconds < 90) return "It renews in a minute.";
  return `It renews in ${Math.ceil(seconds / 60)} minutes.`;
}

export function issueStateLabel(issue: Issue): string {
  return issue.state === "closed" ? "Closed" : "Open";
}

/** What a screen reader says for an issue's row. */
export function issueRowLabel(issue: Issue, now: number = Date.now()): string {
  const parts = [`#${issue.number} ${issue.title}`, issueStateLabel(issue)];
  if (issue.author) parts.push(`by ${issue.author.login}`);
  if (issue.labels.length > 0) parts.push(`labels ${issue.labels.map((l) => l.name).join(", ")}`);
  if (issue.assignees.length > 0) parts.push(`assigned to ${issue.assignees.map((a) => a.login).join(", ")}`);
  parts.push(`${issue.comments} ${issue.comments === 1 ? "comment" : "comments"}`);
  parts.push(`updated ${relativeTime(issue.updatedAt, now)}`);
  return parts.join(", ");
}

/** How long a check took: "45 s", "3 min 5 s", "1 h 2 min". Empty until it has started and finished. */
export function durationLabel(startedAt: string | null, completedAt: string | null): string {
  const seconds = Math.round((Date.parse(completedAt ?? "") - Date.parse(startedAt ?? "")) / 1000);
  if (Number.isNaN(seconds) || seconds < 0) return "";
  if (seconds < 60) return `${seconds} s`;
  if (seconds < 3600) return seconds % 60 ? `${Math.floor(seconds / 60)} min ${seconds % 60} s` : `${seconds / 60} min`;
  return `${Math.floor(seconds / 3600)} h ${Math.floor((seconds % 3600) / 60)} min`;
}
