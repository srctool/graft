// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The Bisect page's state: the bisect that is running, if one is. No DOM here. */

import type { Bisect, BisectState } from "@srctool/graft-protocol";
import { RpcFailure, type Sidecar } from "@srctool/graft-shared";

export interface State {
  phase: "loading" | "ready" | "failed";
  bisect: Bisect | null;
  busy: boolean;
  notice: string | null;
  problem: string | null;
}

export interface Starting {
  bad: string;
  good: string;
  termOld: string;
  termNew: string;
  firstParent: boolean;
  here: boolean;
}

const message = (error: unknown) =>
  error instanceof RpcFailure
    ? `${error.message} (${error.code})`
    : error instanceof Error
      ? error.message
      : `${error}`;

export class BisectStore {
  readonly #sidecar: Sidecar;
  readonly #root: string;
  readonly #listeners = new Set<(state: State) => void>();
  #runs = 0;
  #state: State = { phase: "loading", bisect: null, busy: false, notice: null, problem: null };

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
    // An action in flight answers with the newer state.
    if (this.#state.busy) return;
    const mine = ++this.#runs;
    try {
      const { bisect } = await this.#sidecar.call("graft.bisect.state", { root: this.#root });
      if (mine === this.#runs) this.#set({ phase: "ready", bisect, problem: null });
    } catch (error) {
      if (mine !== this.#runs) return;
      this.#set({ phase: this.#state.phase === "ready" ? "ready" : "failed", problem: message(error) });
    }
  }

  refresh(): Promise<void> {
    return this.load();
  }

  accountChanged(): void {}

  async #send(run: () => Promise<BisectState>, done: string | null = null): Promise<boolean> {
    if (this.#state.busy) return false;
    this.#runs += 1;
    this.#set({ busy: true, notice: null, problem: null });
    try {
      const { bisect } = await run();
      this.#set({ phase: "ready", busy: false, bisect, notice: done });
      return true;
    } catch (error) {
      this.#set({ busy: false, problem: message(error) });
      return false;
    }
  }

  start(how: Starting): Promise<boolean> {
    const { termOld, termNew, ...rest } = how;
    return this.#send(() =>
      this.#sidecar.call("graft.bisect.start", {
        root: this.#root,
        ...rest,
        ...(termOld ? { termOld } : {}),
        ...(termNew ? { termNew } : {}),
      }),
    );
  }

  mark(mark: "good" | "bad" | "skip"): Promise<boolean> {
    return this.#send(() => this.#sidecar.call("graft.bisect.mark", { root: this.#root, mark }));
  }

  reset(): Promise<boolean> {
    return this.#send(() => this.#sidecar.call("graft.bisect.reset", { root: this.#root }), "The bisect is over.");
  }

  replay(log: string, here: boolean): Promise<boolean> {
    return this.#send(() => this.#sidecar.call("graft.bisect.replay", { root: this.#root, log, here }));
  }

  async revert(id: string): Promise<void> {
    if (this.#state.busy) return;
    this.#set({ busy: true, notice: null, problem: null });
    try {
      const { result } = await this.#sidecar.call("graft.revert", { root: this.#root, commits: [id] });
      this.#set({
        busy: false,
        notice: result === "conflicts" ? "Reverting hit conflicts: resolve them in Changes." : "Reverted.",
      });
    } catch (error) {
      this.#set({ busy: false, problem: message(error) });
    }
  }
}
