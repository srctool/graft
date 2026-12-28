// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

import type { CommitFile, DetailsResult, GraphRow, PipelineState, RefLabel, Signature } from "@srctool/graft-protocol";

const pad = (n: number) => String(n).padStart(2, "0");

/** `2026-12-21`, in UTC: the list's date column. */
export function dayOf(time: number): string {
  const d = new Date(time * 1000);
  return `${d.getUTCFullYear()}-${pad(d.getUTCMonth() + 1)}-${pad(d.getUTCDate())}`;
}

/** `2026-12-21 10:30 +07:00`: the commit's own time in the zone it was made in. */
export function timeOf(time: number, offsetMinutes: number): string {
  const d = new Date((time + offsetMinutes * 60) * 1000);
  const sign = offsetMinutes < 0 ? "-" : "+";
  const abs = Math.abs(offsetMinutes);
  return `${dayOf(time + offsetMinutes * 60)} ${pad(d.getUTCHours())}:${pad(d.getUTCMinutes())} ${sign}${pad(Math.floor(abs / 60))}:${pad(abs % 60)}`;
}

export function shortHash(hash: string): string {
  return hash.slice(0, 8);
}

/** What a screen reader says for a row: the subject first, then who, when, which refs, and the short hash. */
const CHECK_WORDS: Partial<Record<PipelineState, string>> = {
  success: "checks passed",
  failure: "checks failed",
  running: "checks running",
};

export function rowLabel(row: GraphRow, pulls: PullBadges = NO_PULLS, check?: PipelineState): string {
  const refs = row.refs.map((r) =>
    r.kind === "tag" ? `tag ${r.name}` : r.current ? `${r.name}, checked out` : r.name,
  );
  const parts = [row.subject || "(no message)", row.author.name, dayOf(row.authorTime)];
  if (row.author.type === "aiAssisted") parts.push("AI assisted");
  if (row.author.type === "bot") parts.push("bot");
  if (row.parents.length > 1) parts.push(`merge of ${row.parents.length} parents`);
  if (refs.length > 0) parts.push(refs.join(", "));
  for (const number of new Set(chipsOf(row.refs, pulls).flatMap((c) => c.pull ?? []))) {
    parts.push(`pull request ${number}`);
  }
  if (check && CHECK_WORDS[check]) parts.push(CHECK_WORDS[check]);
  parts.push(shortHash(row.hash));
  return parts.join(", ");
}

export function signatureText(status: DetailsResult["signature"]): string | null {
  switch (status) {
    case "none":
      return null;
    case "good":
      return "Good signature";
    case "goodUnknownValidity":
      return "Good signature, key not trusted";
    case "expiredSignature":
      return "Signature expired";
    case "expiredKey":
      return "Good signature, key expired";
    case "revokedKey":
      return "Good signature, key revoked";
    case "bad":
      return "Bad signature";
    case "cannotCheck":
      return "Signature can't be checked";
  }
}

export function personText(s: Signature): string {
  return `${s.name} <${s.email}>`;
}

const LETTERS: Record<CommitFile["status"], string> = {
  added: "A",
  copied: "C",
  deleted: "D",
  modified: "M",
  renamed: "R",
  typeChanged: "T",
  unmerged: "U",
  unknown: "?",
};
const WORDS: Record<CommitFile["status"], string> = {
  added: "Added",
  copied: "Copied",
  deleted: "Deleted",
  modified: "Modified",
  renamed: "Renamed",
  typeChanged: "Type changed",
  unmerged: "Unmerged",
  unknown: "Changed",
};

export function statusLetter(s: CommitFile["status"]): string {
  return LETTERS[s];
}

/** `+3 −1`, "binary", or "" when git gave no counts. */
export function countsText(f: CommitFile): string {
  if (f.binary) return "binary";
  if (f.additions === null || f.deletions === null) return "";
  return `+${f.additions} −${f.deletions}`;
}

/** The accessible name of a file line: `src/a.rs, Modified, +3 −1`. */
export function fileLabel(f: CommitFile): string {
  const from = f.oldPath ? ` (from ${f.oldPath})` : "";
  return [`${f.path}${from}`, WORDS[f.status], countsText(f)].filter(Boolean).join(", ");
}

/** A label on the graph: a local branch with the remote branch of the same name merged into it (`main ⇄ origin/main`). */
export interface Chip {
  text: string;
  kind: RefLabel["kind"];
  current: boolean;
  /** Both a local branch and its remote counterpart point here. */
  paired: boolean;
  /** The open pull request this branch is the head of. */
  pull?: number;
}

/** Open pull requests by their head branch's name. */
export type PullBadges = ReadonlyMap<string, number>;
export const NO_PULLS: PullBadges = new Map();

export function chipsOf(refs: RefLabel[], pulls: PullBadges = NO_PULLS): Chip[] {
  const remotes = refs.filter((r) => r.kind === "remote");
  const used = new Set<RefLabel>();
  const chips: Chip[] = [];
  for (const ref of refs.filter((r) => r.kind === "local")) {
    const twin = remotes.find((r) => !used.has(r) && r.name.slice(r.name.indexOf("/") + 1) === ref.name);
    if (twin) used.add(twin);
    chips.push({
      text: twin ? `${ref.name} ⇄ ${twin.name}` : ref.name,
      kind: "local",
      current: ref.current,
      paired: !!twin,
    });
  }
  for (const ref of remotes) {
    if (!used.has(ref)) chips.push({ text: ref.name, kind: "remote", current: false, paired: false });
  }
  for (const ref of refs.filter((r) => r.kind === "tag")) {
    chips.push({ text: ref.name, kind: "tag", current: false, paired: false });
  }
  for (const ref of refs.filter((r) => r.kind === "stash" || r.kind === "shelf")) {
    chips.push({ text: ref.name, kind: ref.kind as "stash" | "shelf", current: false, paired: false });
  }
  for (const chip of chips) {
    if (chip.kind !== "local" && chip.kind !== "remote") continue;
    const name = chip.text.split(" ⇄ ")[0] ?? "";
    const pull = pulls.get(chip.kind === "local" ? name : name.slice(name.indexOf("/") + 1));
    if (pull === undefined) continue;
    chip.pull = pull;
    chip.text = `${chip.text} #${pull}`;
  }
  // The checked-out branch first.
  return chips.sort((a, b) => Number(b.current) - Number(a.current));
}
