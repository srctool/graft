// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * What the diff view is asked to show, as the resource URI the host hands over (`openers.handle`):
 *
 *     croft://local/<projectId>/<path>?side=worktree|index|<commit hash>[&pathB64=<bytes>]
 *
 * `side` is `worktree` (not staged yet: the changes the Stage button takes), `index` (staged) or a commit hash.
 * `pathB64` is present when the path is not valid UTF-8; `<path>` is then only a readable stand-in. `folder` names
 * a submodule's working copy under the project root; the path is then relative to it. `untracked=1` says git doesn't
 * know the file yet: it has no diff until it is staged, and the view says so.
 */

import type { PathRef } from "@srctool/graft-protocol";

export type Side = "worktree" | "index" | { commit: string };

export interface Target {
  /** The project root, `croft://local/<projectId>/`. */
  root: string;
  /** The path relative to the root, `/`-separated. */
  path: string;
  pathB64?: string;
  side: Side;
  /** Git doesn't track the file yet, so the working tree side has no diff. */
  untracked?: boolean;
  /** The file is in conflict: it opens in the merge editor. */
  conflict?: boolean;
  /** The shelf the commit side is, so hunks and lines of it can be restored. */
  shelf?: string;
}

/** Joins a folder under the project root into a root URI, one encoded segment at a time. */
export function folderRoot(root: string, folder: string): string {
  const base = root.endsWith("/") ? root : `${root}/`;
  const parts = folder.split("/").filter((part) => part !== "");
  return parts.length === 0 ? base : `${base}${parts.map(encodeURIComponent).join("/")}`;
}

const HASH = /^[0-9a-f]{7,64}$/i;

export function sideName(side: Side): string {
  return typeof side === "string" ? side : side.commit;
}

export function pathRef(target: { path: string; pathB64?: string | undefined }): PathRef {
  return target.pathB64 ? { pathB64: target.pathB64 } : { path: target.path };
}

export function diffUri(
  root: string,
  file: { path: string; pathB64?: string | undefined },
  side: Side,
  folder = "",
  untracked = false,
): string {
  const base = root.endsWith("/") ? root : `${root}/`;
  const path = file.path.split("/").map(encodeURIComponent).join("/");
  const query = new URLSearchParams({ side: sideName(side) });
  if (file.pathB64) query.set("pathB64", file.pathB64);
  if (folder !== "") query.set("folder", folder);
  if (untracked) query.set("untracked", "1");
  return `${base}${path}?${query}`;
}

/** A conflicted file, opened in the merge editor: a worktree diff URI with `conflict=1`. */
export function conflictUri(root: string, file: { path: string; pathB64?: string | undefined }, folder = ""): string {
  return `${diffUri(root, file, "worktree", folder)}&conflict=1`;
}

/** A file of a shelf: the diff of its commit, with `shelf=<id>`. */
export function shelfUri(
  root: string,
  file: { path: string; pathB64?: string | undefined },
  commit: string,
  shelf: string,
): string {
  return `${diffUri(root, file, { commit })}&shelf=${encodeURIComponent(shelf)}`;
}

/** The target a URI names, or `null` when it is not a diff of a file in a project. */
export function parseDiffUri(uri: string): Target | null {
  let url: URL;
  try {
    url = new URL(uri);
  } catch {
    return null;
  }
  if (url.protocol !== "croft:") return null;
  const [id, ...rest] = url.pathname.split("/").filter((part) => part !== "");
  if (!id || rest.length === 0) return null;
  let path: string;
  try {
    path = rest.map(decodeURIComponent).join("/");
  } catch {
    return null;
  }
  const raw = url.searchParams.get("side") ?? "worktree";
  const side: Side | null = raw === "worktree" || raw === "index" ? raw : HASH.test(raw) ? { commit: raw } : null;
  if (!side) return null;
  const pathB64 = url.searchParams.get("pathB64");
  return {
    root: folderRoot(`${url.protocol}//${url.host}/${id}/`, url.searchParams.get("folder") ?? ""),
    path,
    ...(pathB64 ? { pathB64 } : {}),
    side,
    ...(url.searchParams.get("untracked") === "1" ? { untracked: true } : {}),
    ...(url.searchParams.get("conflict") === "1" ? { conflict: true } : {}),
    ...(url.searchParams.get("shelf") ? { shelf: url.searchParams.get("shelf") as string } : {}),
  };
}

/** A file of a project at one commit, or as it is on disk: what a blame or a history is of. */
export interface FileTarget {
  /** The project root, `croft://local/<projectId>/`. */
  root: string;
  path: string;
  pathB64?: string;
  /** A commit hash, or `worktree`. */
  rev: string;
}

/** A project root with a submodule's folder on it, as the project's own root and that folder. */
function splitRoot(root: string): [string, string] {
  const base = root.endsWith("/") ? root : `${root}/`;
  const found = /^(croft:\/\/local\/[^/]+\/)(.*)$/.exec(base);
  if (!found?.[1]) return [base, ""];
  const folder = (found[2] ?? "").split("/").filter((part) => part !== "");
  return [found[1], folder.map(decodeURIComponent).join("/")];
}

function fileUri(
  root: string,
  file: { path: string; pathB64?: string | undefined },
  name: string,
  rev: string,
): string {
  const [base, folder] = splitRoot(root);
  const path = file.path.split("/").map(encodeURIComponent).join("/");
  const query = new URLSearchParams({ [name]: rev });
  if (file.pathB64) query.set("pathB64", file.pathB64);
  if (folder !== "") query.set("folder", folder);
  return `${base}${path}?${query}`;
}

function parseFileUri(uri: string, name: string, revs: RegExp): FileTarget | null {
  const rev = new RegExp(`[?&]${name}=([^&#]*)`).exec(uri)?.[1];
  if (!rev || !revs.test(rev)) return null;
  // The same shape as a diff's address, which `side` defaults in.
  const target = parseDiffUri(uri);
  if (!target) return null;
  const { root, path, pathB64 } = target;
  return { root, path, ...(pathB64 ? { pathB64 } : {}), rev };
}

/** `croft://local/<id>/<path>?blame=worktree|<hash>[&pathB64=<bytes>][&folder=<submodule>]`. */
export const blameUri = (root: string, file: { path: string; pathB64?: string | undefined }, rev: string): string =>
  fileUri(root, file, "blame", rev);
export const parseBlameUri = (uri: string): FileTarget | null =>
  parseFileUri(uri, "blame", /^(worktree|[0-9a-f]{7,64})$/i);

/** `croft://local/<id>/<path>?fileHistory=HEAD|<hash>`: the commits that changed the file, from there back. */
export const fileHistoryUri = (
  root: string,
  file: { path: string; pathB64?: string | undefined },
  rev = "HEAD",
): string => fileUri(root, file, "fileHistory", rev);
export const parseFileHistoryUri = (uri: string): FileTarget | null =>
  parseFileUri(uri, "fileHistory", /^(HEAD|[0-9a-f]{7,64})$/i);

/**
 * What "Review in Graft" hands over (S1-17): all of a chat's changes as one resource,
 *
 *     croft://local/<projectId>/?review=<path>&review=<path>…
 *
 * with each path relative to the project root (a file in a submodule includes the submodule's folder). Croft's
 * `openers.open` takes one URI, so the set travels in the query. The changes view narrows its list to these files.
 */
export interface Review {
  root: string;
  paths: string[];
}

export function reviewUri(root: string, paths: readonly string[]): string {
  const base = root.endsWith("/") ? root : `${root}/`;
  const query = new URLSearchParams();
  for (const path of paths) query.append("review", path);
  return `${base}?${query}`;
}

/** The review a URI names, or `null` when it is not one (a diff of a file has a path; this has none). */
export function parseReviewUri(uri: string): Review | null {
  let url: URL;
  try {
    url = new URL(uri);
  } catch {
    return null;
  }
  if (url.protocol !== "croft:") return null;
  const [id, ...rest] = url.pathname.split("/").filter((part) => part !== "");
  const paths = url.searchParams.getAll("review").filter((path) => path !== "");
  if (!id || rest.length > 0 || paths.length === 0) return null;
  return { root: `${url.protocol}//${url.host}/${id}/`, paths };
}

/**
 * The pull request or issue a URI names: the project's root with `?pull=<number>` or `?issue=<number>`, as the
 * lists hand it to `openers.open`. `null` for anything else, so Graft's opener leaves it to the next one.
 */
export interface PullTarget {
  root: string;
  number: number;
}
export type IssueTarget = PullTarget;

function parseNumbered(uri: string, name: "pull" | "issue"): PullTarget | null {
  let url: URL;
  try {
    url = new URL(uri);
  } catch {
    return null;
  }
  if (url.protocol !== "croft:") return null;
  const [id, ...rest] = url.pathname.split("/").filter((part) => part !== "");
  const raw = url.searchParams.get(name) ?? "";
  if (!id || rest.length > 0 || !/^[1-9][0-9]{0,9}$/.test(raw)) return null;
  return { root: `${url.protocol}//${url.host}/${id}/`, number: Number(raw) };
}

export const parsePullUri = (uri: string): PullTarget | null => parseNumbered(uri, "pull");
export const parseIssueUri = (uri: string): IssueTarget | null => parseNumbered(uri, "issue");

/** The lists that have a command and an opener of their own. */
export type ListName =
  | "pulls"
  | "issues"
  | "history"
  | "reflog"
  | "compare"
  | "work"
  | "agents"
  | "pipelines"
  | "stacks"
  | "bisect"
  | "repos"
  | "projects";

/** The list a URI asks for, `croft://local/<id>/?pulls=open`, `?issues=open`, `?history=open`, `?reflog=open`, `?compare=open` or another list; `null` when it is something else. */
export function parseListUri(uri: string): ListName | null {
  let url: URL;
  try {
    url = new URL(uri);
  } catch {
    return null;
  }
  if (url.protocol !== "croft:" || url.pathname.split("/").filter((part) => part !== "").length !== 1) return null;
  return (
    (
      [
        "pulls",
        "issues",
        "history",
        "reflog",
        "compare",
        "work",
        "agents",
        "pipelines",
        "stacks",
        "bisect",
        "repos",
        "projects",
      ] as const
    ).find((list) => url.searchParams.get(list) === "open") ?? null
  );
}
