// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The reflog view's state: the timeline, the lost commits, the commit picked and the ways back. No DOM here. */

import type { DetailsResult, LostCommit, ReflogEntry } from "@srctool/graft-protocol";
import type { Sidecar } from "@srctool/graft-shared";

export const PAGE = 200;

export interface Picked {
  hash: string;
  /** The branch the picked entry moved, which can be put back there; null for `HEAD` and for a lost commit. */
  branch: string | null;
}

export interface State {
  phase: "loading" | "ready" | "failed";
  /** `""` for every ref, else `HEAD` or `refs/heads/…`. */
  filter: string;
  refs: string[];
  entries: ReflogEntry[];
  total: number;
  /** Null until they are asked for: the search walks every object. */
  lost: LostCommit[] | null;
  searching: boolean;
  picked: Picked | null;
  details: DetailsResult | null;
  busy: boolean;
  problem: string | null;
  notice: string | null;
}

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

/** `refs/heads/feature/x` as `feature/x`. */
export const shortRef = (ref: string) => ref.replace(/^refs\/heads\//, "");

export class ReflogStore {
  readonly #sidecar: Sidecar;
  readonly #root: string;
  readonly #listeners = new Set<(state: State) => void>();
  #reads = 0;
  #state: State = {
    phase: "loading",
    filter: "",
    refs: [],
    entries: [],
    total: 0,
    lost: null,
    searching: false,
    picked: null,
    details: null,
    busy: false,
    problem: null,
    notice: null,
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

  /** Reads as many entries as are shown, at least a page. */
  async load(count = Math.max(PAGE, this.#state.entries.length)): Promise<void> {
    const mine = ++this.#reads;
    const ref = this.#state.filter;
    try {
      const [page, branches] = await Promise.all([
        this.#sidecar.call("graft.reflog.list", { root: this.#root, count, ...(ref ? { ref } : {}) }),
        this.#sidecar.call("graft.branches", { root: this.#root }),
      ]);
      if (mine !== this.#reads) return;
      const refs = ["HEAD", ...branches.local.map((b) => `refs/heads/${b.name}`)];
      // The same moves again (the view took focus) are not drawn anew: that would drop a name being typed, and a
      // click on its way to a button.
      const { phase, entries, total, problem } = this.#state;
      const same =
        JSON.stringify([page.entries, page.total, refs]) === JSON.stringify([entries, total, this.#state.refs]);
      if (phase === "ready" && !problem && same) return;
      this.#set({ phase: "ready", entries: page.entries, total: page.total, refs });
    } catch (error) {
      if (mine !== this.#reads) return;
      this.#set({ phase: this.#state.phase === "ready" ? "ready" : "failed", problem: message(error) });
    }
  }

  refresh(): Promise<void> {
    return this.load();
  }

  /** Nothing here depends on the hosting account. */
  accountChanged(): void {}

  show(filter: string): Promise<void> {
    this.#set({ filter, entries: [], total: 0, problem: null });
    return this.load(PAGE);
  }

  more(): Promise<void> {
    return this.load(this.#state.entries.length + PAGE);
  }

  async pick(picked: Picked): Promise<void> {
    this.#set({ picked, details: null, problem: null, notice: null });
    try {
      const details = await this.#sidecar.call("graft.commit.details", { root: this.#root, hash: picked.hash });
      // A later pick may already be on screen.
      if (this.#state.picked === picked) this.#set({ details });
    } catch (error) {
      if (this.#state.picked === picked) this.#set({ problem: message(error) });
    }
  }

  async findLost(): Promise<void> {
    if (this.#state.searching) return;
    this.#set({ searching: true, problem: null });
    try {
      const { commits } = await this.#sidecar.call("graft.reflog.lost", { root: this.#root });
      this.#set({ lost: commits });
    } catch (error) {
      this.#set({ problem: message(error) });
    }
    this.#set({ searching: false });
  }

  checkout(hash: string): Promise<void> {
    return this.#act(async () => {
      await this.#sidecar.call("graft.reflog.checkout", { root: this.#root, commit: hash });
      return `Checked out ${hash.slice(0, 7)}. No branch is checked out now.`;
    });
  }

  createBranch(name: string, hash: string): Promise<void> {
    const wanted = name.trim();
    if (!wanted) return Promise.resolve();
    return this.#act(async () => {
      await this.#sidecar.call("graft.reflog.branch", { root: this.#root, name: wanted, commit: hash });
      return `Created the branch ${wanted}.`;
    });
  }

  restore(branch: string, hash: string): Promise<void> {
    return this.#act(async () => {
      await this.#sidecar.call("graft.reflog.restore", { root: this.#root, branch, commit: hash });
      return `Put ${branch} back on ${hash.slice(0, 7)}.`;
    });
  }

  async #act(job: () => Promise<string>): Promise<void> {
    if (this.#state.busy) return;
    this.#set({ busy: true, problem: null, notice: null });
    try {
      this.#set({ notice: await job() });
    } catch (error) {
      this.#set({ problem: message(error) });
    }
    await this.refresh();
    // A new branch takes a commit off the lost list.
    if (this.#state.lost) await this.findLost();
    this.#set({ busy: false });
  }
}
