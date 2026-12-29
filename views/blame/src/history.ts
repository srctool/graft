// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The file history page's state: the commits that changed one file, newest first. No DOM here. */

import type { FileCommit } from "@srctool/graft-protocol";
import { type FileTarget, pathRef, type Sidecar } from "@srctool/graft-shared";

export const PAGE = 500;

export interface HistoryState {
  phase: "loading" | "ready" | "failed";
  commits: FileCommit[];
  /** How many were asked for: with as many back, there may be more. */
  asked: number;
  problem: string | null;
}

export class HistoryStore {
  readonly #sidecar: Sidecar;
  readonly target: FileTarget;
  readonly #listeners = new Set<(state: HistoryState) => void>();
  #reads = 0;
  #state: HistoryState = { phase: "loading", commits: [], asked: PAGE, problem: null };

  constructor(sidecar: Sidecar, target: FileTarget) {
    this.#sidecar = sidecar;
    this.target = target;
  }

  get state(): HistoryState {
    return this.#state;
  }

  subscribe(listener: (state: HistoryState) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  #set(patch: Partial<HistoryState>): void {
    this.#state = { ...this.#state, ...patch };
    for (const listener of this.#listeners) listener(this.#state);
  }

  async load(asked = this.#state.asked): Promise<void> {
    const mine = ++this.#reads;
    const { root, rev } = this.target;
    try {
      const { commits } = await this.#sidecar.call("graft.fileHistory", {
        root,
        ...pathRef(this.target),
        ...(rev === "HEAD" ? {} : { rev }),
        limit: asked,
      });
      if (mine !== this.#reads) return;
      const same =
        this.#state.phase === "ready" &&
        asked === this.#state.asked &&
        JSON.stringify(commits) === JSON.stringify(this.#state.commits);
      if (!same) this.#set({ phase: "ready", commits, asked, problem: null });
    } catch (error) {
      if (mine !== this.#reads) return;
      const problem = error instanceof Error ? error.message : String(error);
      this.#set({ phase: "failed", commits: [], problem });
    }
  }

  more(): Promise<void> {
    return this.load(this.#state.asked + PAGE);
  }

  /** From `HEAD` a new commit shows; from a commit nothing changes. */
  refresh(): Promise<void> {
    return this.target.rev === "HEAD" ? this.load() : Promise.resolve();
  }

  /** Nothing here depends on the hosting account. */
  accountChanged(): void {}
}
