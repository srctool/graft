// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The blame page's state: one file, at one commit or on disk. No DOM here. */

import type { BlameLine, BlameResult } from "@srctool/graft-protocol";
import { type FileTarget, pathRef, type Sidecar } from "@srctool/graft-shared";

export interface State {
  phase: "loading" | "ready" | "failed";
  blame: BlameResult | null;
  problem: string | null;
}

/** Lines next to each other that one commit wrote: its name stands once, above the first. */
export interface Group {
  commit: number;
  lines: BlameLine[];
}

export function groups(blame: BlameResult): Group[] {
  const all: Group[] = [];
  for (const line of blame.lines) {
    const last = all.at(-1);
    // Two runs of one commit that came from different versions of the file lead to different places before it.
    if (last && last.commit === line.commit && last.lines[0]?.previous?.hash === line.previous?.hash) {
      last.lines.push(line);
    } else all.push({ commit: line.commit, lines: [line] });
  }
  return all;
}

export const uncommitted = (hash: string) => /^0+$/.test(hash);

export class BlameStore {
  readonly #sidecar: Sidecar;
  readonly target: FileTarget;
  readonly #listeners = new Set<(state: State) => void>();
  #reads = 0;
  #state: State = { phase: "loading", blame: null, problem: null };

  constructor(sidecar: Sidecar, target: FileTarget) {
    this.#sidecar = sidecar;
    this.target = target;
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
    const mine = ++this.#reads;
    const { root, rev } = this.target;
    try {
      const blame = await this.#sidecar.call("graft.blame", {
        root,
        ...pathRef(this.target),
        ...(rev === "worktree" ? {} : { rev }),
      });
      if (mine !== this.#reads) return;
      // The same again is not drawn anew, so the page stays where it was scrolled to.
      const same = this.#state.phase === "ready" && JSON.stringify(blame) === JSON.stringify(this.#state.blame);
      if (!same) this.#set({ phase: "ready", blame, problem: null });
    } catch (error) {
      if (mine !== this.#reads) return;
      const problem = error instanceof Error ? error.message : String(error);
      this.#set({ phase: "failed", blame: null, problem });
    }
  }

  /** A commit's lines never change; the file on disk does. */
  refresh(): Promise<void> {
    return this.target.rev === "worktree" ? this.load() : Promise.resolve();
  }

  /** Nothing here depends on the hosting account. */
  accountChanged(): void {}
}
