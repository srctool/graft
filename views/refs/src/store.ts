// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * The left panel's branches and tags (S2b-4): which rows there are for a filter and the open sections, and the
 * checkout of one, with the branch popup's refusals and words.
 */

import type { BranchesResult, TagsResult } from "@srctool/graft-protocol";
import { RpcFailure, type Sidecar } from "@srctool/graft-shared";

export type Section = "local" | "remote" | "tags";

export const SECTIONS: ReadonlyArray<[Section, string]> = [
  ["local", "Local"],
  ["remote", "Remote"],
  ["tags", "Tags"],
];

export interface Ref {
  section: Section;
  name: string;
  fullRef: string;
  /** The commit it names. */
  hash: string;
  current: boolean;
  /** A short line after the name: `↑1 ↓2`, "gone", the worktree. */
  detail: string;
}

export type Row =
  { kind: "section"; id: Section; label: string; count: number; open: boolean } | { kind: "ref"; id: string; ref: Ref };

export interface Problem {
  message: string;
  code: string;
  detail: string | null;
}

export type Open = Record<Section, boolean>;

export interface State {
  phase: "loading" | "ready" | "failed";
  refs: Ref[];
  filter: string;
  open: Open;
  /** The section or full ref the cursor is on. */
  selected: string;
  /** A checkout is running. */
  busy: boolean;
  notice: string | null;
  problem: Problem | null;
  /** A tag waiting for "yes, detach HEAD". */
  confirm: Ref | null;
}

export function problemOf(error: unknown): Problem {
  if (error instanceof RpcFailure) {
    const detail = error.data?.detail;
    return {
      message: error.message,
      code: error.code,
      detail: detail === undefined ? null : typeof detail === "string" ? detail : JSON.stringify(detail, null, 2),
    };
  }
  return {
    message: error instanceof Error ? error.message : String(error),
    code: "GRAFT-V-REFS-UNKNOWN",
    detail: null,
  };
}

export function refsOf(branches: BranchesResult, tags: TagsResult): Ref[] {
  const branch = (section: "local" | "remote") => (b: BranchesResult["local"][number]) => ({
    section,
    name: b.name,
    fullRef: b.fullRef,
    hash: b.id,
    current: b.current,
    detail:
      section === "remote"
        ? ""
        : b.worktree && !b.current
          ? "in another worktree"
          : b.upstreamGone
            ? "upstream gone"
            : [b.ahead > 0 ? `↑${b.ahead}` : "", b.behind > 0 ? `↓${b.behind}` : ""].filter(Boolean).join(" "),
  });
  return [
    ...branches.local.map(branch("local")),
    // `origin/HEAD` is a pointer, not a branch.
    ...branches.remote.filter((b) => !b.name.endsWith("/HEAD")).map(branch("remote")),
    ...tags.tags.map((t) => ({
      section: "tags" as const,
      name: t.name,
      fullRef: `refs/tags/${t.name}`,
      hash: t.commit,
      current: false,
      detail: "",
    })),
  ];
}

/** The rows on screen. A filter opens every section and counts its matches. */
export function rowsOf(refs: Ref[], filter: string, open: Open): Row[] {
  const needle = filter.trim().toLowerCase();
  const rows: Row[] = [];
  for (const [id, label] of SECTIONS) {
    const found = refs.filter((r) => r.section === id && (needle === "" || r.name.toLowerCase().includes(needle)));
    const shown = needle === "" ? open[id] : found.length > 0;
    rows.push({ kind: "section", id, label, count: found.length, open: shown });
    if (shown) for (const ref of found) rows.push({ kind: "ref", id: ref.fullRef, ref });
  }
  return rows;
}

export class RefsStore {
  readonly #sidecar: Sidecar;
  readonly #root: string;
  readonly #listeners = new Set<(state: State) => void>();
  #loads = 0;
  #state: State = {
    phase: "loading",
    refs: [],
    filter: "",
    open: { local: true, remote: true, tags: false },
    selected: "local",
    busy: false,
    notice: null,
    problem: null,
    confirm: null,
  };

  constructor(sidecar: Sidecar, root: string) {
    this.#sidecar = sidecar;
    this.#root = root;
  }

  get state(): State {
    return this.#state;
  }

  subscribe(listener: (state: State) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  #set(patch: Partial<State>): void {
    this.#state = { ...this.#state, ...patch };
    for (const listener of this.#listeners) listener(this.#state);
  }

  async load(): Promise<void> {
    const mine = ++this.#loads;
    try {
      const [branches, tags] = await Promise.all([
        this.#sidecar.call("graft.branches", { root: this.#root }),
        this.#sidecar.call("graft.tags", { root: this.#root }),
      ]);
      if (mine !== this.#loads) return;
      const refs = refsOf(branches, tags);
      // What did not change is not drawn again: a list of thousands would lose its place for nothing.
      if (this.#state.phase === "ready" && JSON.stringify(refs) === JSON.stringify(this.#state.refs)) return;
      this.#set({ phase: "ready", refs, problem: this.#state.phase === "failed" ? null : this.#state.problem });
    } catch (error) {
      if (mine === this.#loads) this.#set({ phase: "failed", problem: problemOf(error) });
    }
  }

  setFilter(filter: string): void {
    this.#set({ filter });
  }

  select(selected: string): void {
    if (selected !== this.#state.selected) this.#set({ selected });
  }

  toggle(section: Section, open = !this.#state.open[section]): void {
    this.#set({ open: { ...this.#state.open, [section]: open } });
  }

  restoreOpen(open: Partial<Open> | undefined): void {
    if (open) this.#set({ open: { ...this.#state.open, ...open } });
  }

  /** Double click or `Enter`. A tag detaches `HEAD`, so it is asked about first. */
  async choose(ref: Ref): Promise<void> {
    if (this.#state.busy) return;
    if (ref.section === "tags") {
      this.#set({ confirm: ref, problem: null, notice: null });
      return;
    }
    // A remote branch with a local twin is reached through that one, as in the branch popup.
    let name = ref.name;
    let target = ref;
    if (ref.section === "remote") {
      const short = ref.name.slice(ref.name.indexOf("/") + 1);
      const twin = this.#state.refs.find((r) => r.section === "local" && r.name === short);
      if (twin) {
        name = twin.name;
        target = twin;
      }
    }
    if (target.current) {
      this.#set({ problem: null, notice: "This is the current branch." });
      return;
    }
    await this.#checkout(async () => {
      const { snapshot } = await this.#sidecar.call("graft.checkout", { root: this.#root, ref: name });
      return `Switched to ${snapshot.branch ?? "a detached HEAD"}.`;
    });
  }

  async checkoutTag(): Promise<void> {
    const tag = this.#state.confirm;
    if (!tag || this.#state.busy) return;
    await this.#checkout(async () => {
      await this.#sidecar.call("graft.tag.checkout", { root: this.#root, name: tag.name });
      return `Checked out ${tag.name}. HEAD is detached.`;
    });
  }

  cancel(): void {
    this.#set({ confirm: null });
  }

  dismissProblem(): void {
    this.#set({ problem: null });
  }

  async #checkout(run: () => Promise<string>): Promise<void> {
    this.#set({ busy: true, problem: null, notice: null, confirm: null });
    try {
      this.#set({ notice: await run() });
    } catch (error) {
      this.#set({ problem: problemOf(error) });
    } finally {
      this.#set({ busy: false });
    }
    await this.load();
  }
}
