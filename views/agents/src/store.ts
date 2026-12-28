// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The agents page's state: the worktrees, the one picked, and what is done with them. No DOM here. */

import type { AgentWorktree } from "@srctool/graft-protocol";
import { RpcFailure, type Sidecar } from "@srctool/graft-shared";

export interface State {
  phase: "loading" | "ready" | "failed";
  agents: AgentWorktree[];
  /** Local branches a new task can start from. */
  bases: string[];
  current: string;
  /** The picked agent's worktree path. */
  picked: string | null;
  /** The new task form is shown. */
  adding: boolean;
  busy: boolean;
  /** The task typed for each worktree, for its launch command. Kept only while Graft is open. */
  prompts: ReadonlyMap<string, string>;
  notice: string | null;
  problem: string | null;
}

const message = (error: unknown) =>
  error instanceof RpcFailure
    ? `${error.message} (${error.code})`
    : error instanceof Error
      ? error.message
      : `${error}`;

export class AgentsStore {
  readonly #sidecar: Sidecar;
  readonly #root: string;
  readonly #listeners = new Set<(state: State) => void>();
  #runs = 0;
  #state: State = {
    phase: "loading",
    agents: [],
    bases: [],
    current: "",
    picked: null,
    adding: false,
    busy: false,
    prompts: new Map(),
    notice: null,
    problem: null,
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
    const mine = ++this.#runs;
    try {
      const root = this.#root;
      const [{ agents }, { local }] = await Promise.all([
        this.#sidecar.call("graft.agents.list", { root }),
        this.#sidecar.call("graft.branches", { root }),
      ]);
      if (mine !== this.#runs) return;
      this.#set({
        phase: "ready",
        agents,
        bases: local.map((b) => b.name),
        current: local.find((b) => b.current)?.name ?? "",
      });
    } catch (error) {
      if (mine === this.#runs) {
        this.#set({ phase: this.#state.phase === "ready" ? "ready" : "failed", problem: message(error) });
      }
    }
  }

  refresh(): Promise<void> {
    return this.load();
  }

  accountChanged(): void {}

  pick(path: string | null): void {
    this.#set({ picked: path, adding: false, notice: null, problem: null });
  }

  add(adding: boolean): void {
    this.#set({ adding, notice: null, problem: null });
  }

  setPrompt(path: string, prompt: string): void {
    // Typed into a field that already shows it: nothing to draw.
    (this.#state.prompts as Map<string, string>).set(path, prompt);
  }

  tell(notice: string | null, problem: string | null = null): void {
    this.#set({ notice, problem });
  }

  async create(base: string, branch: string, prompt: string): Promise<boolean> {
    if (this.#state.busy) return false;
    this.#set({ busy: true, problem: null, notice: null });
    try {
      const made = await this.#sidecar.call("graft.agents.new", { root: this.#root, base, branch });
      this.#runs++;
      this.setPrompt(made.path, prompt);
      this.#set({
        busy: false,
        agents: made.agents,
        adding: false,
        picked: made.path,
        notice: `Made ${branch}. Start an agent in it with the command below.`,
      });
      return true;
    } catch (error) {
      this.#set({ busy: false, problem: message(error) });
      return false;
    }
  }

  /** Removes the worktree. Its uncommitted work goes to a stash first, and its branch stays. */
  async discard(path: string): Promise<void> {
    if (this.#state.busy) return;
    this.#set({ busy: true, problem: null, notice: null });
    try {
      await this.#sidecar.call("graft.worktree.remove", { root: this.#root, path, force: true });
      this.#set({ busy: false, picked: null, notice: "Discarded. Uncommitted work is in a stash." });
    } catch (error) {
      this.#set({ busy: false, problem: message(error) });
    }
    await this.load();
  }

  agent(path: string | null): AgentWorktree | null {
    return this.#state.agents.find((a) => a.path === path) ?? null;
  }
}
