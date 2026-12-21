// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The toolbar's state and actions: the current branch with its ahead/behind counts, the branch popup, and
 * Fetch, Pull and Push. No DOM here.
 *
 * Each action runs one RPC and shows its result as a sentence; a failure shows the sidecar's message and code, and
 * git's own output behind **Show output**. No progress bar yet: the host's `$/progress` is not wired to views (see
 * `plans/progress.md`, S1-13).
 */

import type { BranchesResult, Snapshot } from "@srctool/graft-protocol";
import type { Sidecar } from "@srctool/graft-shared";
import { type Problem, problemOf } from "./store.ts";

export type PullMode = "ffOnly" | "rebase" | "merge";

export const PULL_MODES: { mode: PullMode; label: string }[] = [
  { mode: "ffOnly", label: "Fast-forward only" },
  { mode: "rebase", label: "Rebase" },
  { mode: "merge", label: "Merge" },
];

export type Action = "fetch" | "pull" | "push" | "checkout";

export interface ToolbarState {
  snapshot: Snapshot | null;
  branches: BranchesResult | null;
  popup: boolean;
  filter: string;
  /** The action in flight: every control that would start another is disabled. */
  busy: Action | null;
  notice: string | null;
  error: Problem | null;
}

/** One line of the branch popup. */
export interface PopupItem {
  kind: "local" | "remote" | "create";
  /** What is shown. */
  label: string;
  /** What `graft.checkout` gets as `ref` (the new name for `create`). */
  ref: string;
  current: boolean;
  /** Why it can't be chosen, or null. */
  disabled: string | null;
  /** A short line after the name: `↑1 ↓2`, "gone", the worktree. */
  detail: string;
}

/** `↑2 ↓1`, `↑2`, `↓1`, or "" when the branch is level with its upstream. */
export function countsOf(ahead: number, behind: number): string {
  return [ahead > 0 ? `↑${ahead}` : "", behind > 0 ? `↓${behind}` : ""].filter(Boolean).join(" ");
}

/** Why a branch name can't be used, from what the view can tell; git's own check (`check-ref-format`) runs in the sidecar. */
export function nameProblem(name: string): string | null {
  name = name.trim();
  if (name === "") return "A branch name can't be empty.";
  if (/\s/.test(name)) return "A branch name can't contain spaces.";
  return null;
}

/** The popup's lines for `filter`: local branches (recent first), remote ones, and Create when the name is new. */
export function popupItems(branches: BranchesResult, filter: string): PopupItem[] {
  const needle = filter.trim().toLowerCase();
  const match = (name: string) => needle === "" || name.toLowerCase().includes(needle);
  const rank = (name: string) => {
    const i = branches.recent.indexOf(name);
    return i < 0 ? Number.MAX_SAFE_INTEGER : i;
  };
  const local: PopupItem[] = branches.local
    .filter((b) => match(b.name))
    .sort(
      (a, b) => Number(b.current) - Number(a.current) || rank(a.name) - rank(b.name) || a.name.localeCompare(b.name),
    )
    .map((b) => ({
      kind: "local",
      label: b.name,
      ref: b.name,
      current: b.current,
      disabled: b.current ? "This is the current branch." : b.worktree ? `Checked out in ${b.worktree}.` : null,
      detail:
        b.worktree && !b.current
          ? "in another worktree"
          : b.upstreamGone
            ? "upstream gone"
            : countsOf(b.ahead, b.behind),
    }));
  // `origin/HEAD` is a pointer, not a branch; a remote branch that already has a local twin is reached through that.
  const taken = new Set(branches.local.map((b) => b.name));
  const remote: PopupItem[] = branches.remote
    .filter((b) => !b.name.endsWith("/HEAD") && match(b.name))
    .filter((b) => !taken.has(b.name.slice(b.name.indexOf("/") + 1)))
    .sort((a, b) => a.name.localeCompare(b.name))
    .map((b) => ({ kind: "remote", label: b.name, ref: b.name, current: false, disabled: null, detail: "remote" }));
  const items = [...local, ...remote];
  const name = filter.trim();
  const exists = branches.local.some((b) => b.name === name);
  if (name !== "" && !exists) {
    items.push({
      kind: "create",
      label: `Create branch “${name}”`,
      ref: name,
      current: false,
      disabled: nameProblem(name),
      detail: "",
    });
  }
  return items;
}

export class ToolbarStore {
  readonly #sidecar: Sidecar;
  readonly #root: string;
  readonly #changed: () => Promise<void>;
  readonly #listeners = new Set<(state: ToolbarState) => void>();
  #state: ToolbarState = {
    snapshot: null,
    branches: null,
    popup: false,
    filter: "",
    busy: null,
    notice: null,
    error: null,
  };

  /** `changed` reloads the changes list after a checkout, pull or push moved things. */
  constructor(sidecar: Sidecar, root: string, changed: () => Promise<void>) {
    this.#sidecar = sidecar;
    this.#root = root;
    this.#changed = changed;
  }

  get state(): ToolbarState {
    return this.#state;
  }

  subscribe(listener: (state: ToolbarState) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  #set(patch: Partial<ToolbarState>): void {
    this.#state = { ...this.#state, ...patch };
    for (const listener of this.#listeners) listener(this.#state);
  }

  /** Reads the current branch and counts; with the popup open, the branch list too. */
  async refresh(): Promise<void> {
    try {
      const snapshot = await this.#sidecar.call("graft.snapshot", { root: this.#root });
      this.#set({ snapshot });
      if (this.#state.popup) this.#set({ branches: await this.#sidecar.call("graft.branches", { root: this.#root }) });
    } catch (error) {
      this.#set({ error: problemOf(error) });
    }
  }

  async openPopup(): Promise<void> {
    this.#set({ popup: true, filter: "", error: null });
    await this.refresh();
  }

  closePopup(): void {
    this.#set({ popup: false, filter: "" });
  }

  setFilter(filter: string): void {
    this.#set({ filter });
  }

  dismissError(): void {
    this.#set({ error: null });
  }

  /** Runs one action: busy while it runs, a sentence or a problem after, then the counts and the list look again. */
  async #act(action: Action, run: () => Promise<string>): Promise<boolean> {
    if (this.#state.busy) return false;
    this.#set({ busy: action, error: null, notice: null });
    let ok = false;
    try {
      this.#set({ notice: await run() });
      ok = true;
    } catch (error) {
      this.#set({ error: problemOf(error) });
    } finally {
      this.#set({ busy: null });
    }
    await this.refresh();
    await this.#changed();
    return ok;
  }

  async checkout(ref: string): Promise<void> {
    const ok = await this.#act("checkout", async () => {
      const { snapshot } = await this.#sidecar.call("graft.checkout", { root: this.#root, ref });
      return `Switched to ${snapshot.branch ?? "a detached HEAD"}.`;
    });
    if (ok) this.closePopup();
  }

  /** A new branch at the current commit, switched to. */
  async createBranch(name: string): Promise<void> {
    const problem = nameProblem(name);
    if (problem) {
      this.#set({ error: { message: problem, code: "GRAFT-V-BRANCH-NAME", detail: null } });
      return;
    }
    const ok = await this.#act("checkout", async () => {
      const from = this.#state.snapshot?.branch ?? this.#state.snapshot?.head;
      if (!from) throw new Error("There is no commit to start the branch from.");
      const { snapshot } = await this.#sidecar.call("graft.checkout", {
        root: this.#root,
        ref: name.trim(),
        createFrom: from,
      });
      return `Created and switched to ${snapshot.branch ?? name.trim()}.`;
    });
    if (ok) this.closePopup();
  }

  async fetch(): Promise<void> {
    await this.#act("fetch", async () => {
      const { updated } = await this.#sidecar.call("graft.fetch", { root: this.#root });
      return updated.length === 0
        ? "Fetched: nothing new."
        : `Fetched: ${updated.length} ${updated.length === 1 ? "ref" : "refs"} updated.`;
    });
  }

  async pull(mode: PullMode = "ffOnly"): Promise<void> {
    await this.#act("pull", async () => {
      const { result } = await this.#sidecar.call("graft.pull", { root: this.#root, mode });
      return {
        upToDate: "Already up to date.",
        fastForward: "Pulled: fast-forwarded.",
        merged: "Pulled: merged.",
        rebased: "Pulled: rebased.",
        conflicts: "Pull stopped on conflicts: resolve them to continue.",
      }[result];
    });
  }

  /** Pushes the current branch; the first push of a branch sets its upstream. */
  async push(): Promise<void> {
    await this.#act("push", async () => {
      const snapshot = this.#state.snapshot;
      const branch = snapshot?.branch;
      if (!branch) throw new Error("There is no branch to push: switch to one first.");
      // The branch is named explicitly, as the sidecar does too when none is given with `-u`.
      const { remote } = await this.#sidecar.call("graft.push", {
        root: this.#root,
        branch,
        setUpstream: snapshot.upstream == null,
      });
      return `Pushed ${branch} to ${remote}.`;
    });
  }
}
