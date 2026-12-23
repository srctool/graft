// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** What the changes view shows, worked out from `graft.status`: pure functions, no DOM and no RPC. */

import type { ChangeKind, FileChange, PathRef, StatusGroup, StatusResult } from "@srctool/graft-protocol";

export type Section = "staged" | "unstaged";

export interface Row {
  /** Stable across refreshes: section, working copy and path. */
  key: string;
  section: Section;
  groupKey: string;
  file: FileChange;
  /** One letter: M, A, D, R, C, T, U (conflict) or ? (untracked). */
  letter: string;
  /** What the letter means, for the tooltip and the screen reader. */
  label: string;
  name: string;
  /** The folder part of the path, with a trailing `/`, or empty. */
  dir: string;
  /** False for a conflicted file: it is resolved in the merge tool (S3), not staged blind. */
  canToggle: boolean;
}

export interface Group {
  key: string;
  /** The working copy's folder under the project root: empty for the repository, else a submodule. */
  root: string;
  rootRef: PathRef;
  /** `rootB64` was present, so the folder can't be joined into a root URI. */
  rootIsBytes: boolean;
  staged: Row[];
  unstaged: Row[];
}

const LETTERS: Record<ChangeKind, [string, string]> = {
  modified: ["M", "Modified"],
  typeChanged: ["T", "Type changed"],
  added: ["A", "Added"],
  deleted: ["D", "Deleted"],
  renamed: ["R", "Renamed"],
  copied: ["C", "Copied"],
};

const CONFLICTS: Record<string, string> = {
  bothModified: "Conflict: both modified",
  bothAdded: "Conflict: both added",
  bothDeleted: "Conflict: both deleted",
  addedByUs: "Conflict: added by us",
  addedByThem: "Conflict: added by them",
  deletedByUs: "Conflict: deleted by us",
  deletedByThem: "Conflict: deleted by them",
};

export function fileRef(file: { path: string; pathB64?: string | undefined }): PathRef {
  return file.pathB64 ? { pathB64: file.pathB64 } : { path: file.path };
}

function splitPath(path: string): { name: string; dir: string } {
  const slash = path.lastIndexOf("/");
  return slash < 0 ? { name: path, dir: "" } : { name: path.slice(slash + 1), dir: path.slice(0, slash + 1) };
}

function submoduleLabel(file: FileChange): string {
  const s = file.submodule;
  if (!s) return "";
  const parts = [
    s.commitChanged && "new commits",
    s.trackedModified && "modified content",
    s.untracked && "untracked content",
  ];
  return `Submodule: ${parts.filter(Boolean).join(", ") || "changed"}`;
}

function row(group: string, section: Section, file: FileChange, kind: ChangeKind | null): Row {
  let letter: string;
  let label: string;
  if (section === "unstaged" && file.conflict) {
    letter = "U";
    label = CONFLICTS[file.conflict] ?? "Conflict";
  } else if (section === "unstaged" && file.untracked) {
    letter = "?";
    label = "Untracked";
  } else {
    [letter, label] = LETTERS[kind ?? "modified"];
  }
  if (file.submodule) label = submoduleLabel(file);
  const { name, dir } = splitPath(file.path);
  return {
    key: `${section}\0${group}\0${file.pathB64 ?? file.path}`,
    section,
    groupKey: group,
    file,
    letter,
    label,
    name,
    dir,
    canToggle: !(section === "unstaged" && file.conflict),
  };
}

/** One group per working copy; a file with staged and unstaged changes is in both of its lists. */
export function groupsOf(status: StatusResult): Group[] {
  return status.groups.map((g: StatusGroup) => {
    const key = g.rootB64 ?? g.root;
    const staged: Row[] = [];
    const unstaged: Row[] = [];
    for (const file of g.files) {
      if (file.index && !file.conflict) staged.push(row(key, "staged", file, file.index));
      if (file.worktree || file.untracked || file.conflict) unstaged.push(row(key, "unstaged", file, file.worktree));
    }
    return {
      key,
      root: g.root,
      rootRef: g.rootB64 ? { pathB64: g.rootB64 } : { path: g.root },
      rootIsBytes: g.rootB64 !== undefined,
      staged,
      unstaged,
    };
  });
}

/** The rows in the order the keyboard walks them: per working copy, staged first. */
export function flatten(groups: readonly Group[]): Row[] {
  return groups.flatMap((g) => [...g.staged, ...g.unstaged]);
}

const SCHEME = /^[a-z][a-z0-9+.-]*:\/\//i;

/** The root of a submodule's working copy: the project root with the folder added. */
export function childRoot(root: string, folder: string): string {
  if (folder === "") return root;
  const base = root.endsWith("/") ? root : `${root}/`;
  const parts = folder.split("/").filter((part) => part !== "");
  return base + (SCHEME.test(root) ? parts.map(encodeURIComponent).join("/") : parts.join("/"));
}

/** Where the cursor goes when its row leaves the list: the next row of its section, else the one before. */
export function successor(rows: readonly Row[], key: string): string | null {
  const at = rows.findIndex((r) => r.key === key);
  const current = rows[at];
  if (!current) return null;
  const same = (r: Row | undefined) =>
    r !== undefined && r.section === current.section && r.groupKey === current.groupKey;
  if (same(rows[at + 1])) return rows[at + 1]?.key ?? null;
  if (same(rows[at - 1])) return rows[at - 1]?.key ?? null;
  return null;
}
