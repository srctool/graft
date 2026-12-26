// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** What the Branches and tags dialog lists, and what can be done with each. */

import type { BranchesResult, TagsResult } from "@srctool/graft-protocol";

export interface Picked {
  kind: "local" | "remote" | "tag";
  name: string;
  /** The full ref, so a branch and a tag of one name are told apart. */
  ref: string;
  label: string;
  /** The commit it names. */
  id: string;
  current: boolean;
  upstream: string | null;
  worktree: string | null;
}

export function pickable(branches: BranchesResult, tags: TagsResult): Picked[] {
  const names = new Set(tags.tags.map((t) => t.name));
  const branch = (kind: "local" | "remote") => (b: BranchesResult["local"][number]) => ({
    kind,
    name: b.name,
    ref: b.fullRef,
    // A name that is also a tag is shown in full.
    label: names.has(b.name) ? b.fullRef : b.current ? `${b.name} (current)` : b.name,
    id: b.id,
    current: b.current,
    upstream: b.upstream ?? null,
    worktree: b.worktree ?? null,
  });
  return [
    ...branches.local.map(branch("local")),
    ...branches.remote.map(branch("remote")),
    ...tags.tags.map((t) => ({
      kind: "tag" as const,
      name: t.name,
      ref: `refs/tags/${t.name}`,
      label: t.name,
      id: t.commit,
      current: false,
      upstream: null,
      worktree: null,
    })),
  ];
}

/**
 * For a remote branch, its remote. For a local one, the remote whose branch of the same name it follows: only that
 * one is renamed with it. Empty otherwise.
 */
export function remoteOf(ref: Picked, remotes: string[]): string {
  if (ref.kind === "remote") return remotes.find((r) => ref.name.startsWith(`${r}/`)) ?? "";
  return remotes.find((r) => ref.upstream === `${r}/${ref.name}`) ?? "";
}

/** `[action, button label]`, in the order shown. */
export function actionsFor(ref: Picked, remotes: string[]): [string, string][] {
  const from: [string, string][] = [
    ["newBranch", "New branch here…"],
    ["newTag", "New tag here…"],
  ];
  // What the current branch can take from another one.
  const into: [string, string][] = ref.current
    ? []
    : [
        ["merge", "Merge into current…"],
        ["rebase", "Rebase current onto…"],
        ["reset", "Reset current here…"],
      ];
  if (ref.kind === "local") {
    const own: [string, string][] = [
      ["rename", "Rename…"],
      ["upstream", "Upstream…"],
    ];
    // Git refuses to delete a branch that any working tree has checked out.
    if (!ref.current && !ref.worktree) own.push(["delete", "Delete…"]);
    return [...into, ...own, ...from];
  }
  if (ref.kind === "remote") {
    const gone: [string, string][] = remoteOf(ref, remotes) ? [["deleteRemote", "Delete on remote…"]] : [];
    return [...into, ...gone, ...from];
  }
  const push: [string, string][] = remotes.length
    ? [
        ["pushTag", "Push…"],
        ["deleteRemoteTag", "Delete on remote…"],
      ]
    : [];
  return [...into, ["checkoutTag", "Check out…"], ["deleteTag", "Delete…"], ...push, ...from];
}
