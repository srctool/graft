// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/** The project boards' state: the projects there are, and the one that is shown. No DOM here. */

import type { Board, HostedRepo, Project } from "@srctool/graft-protocol";
import { RpcFailure, type Sidecar } from "@srctool/graft-shared";

export interface State {
  phase: "loading" | "signedOut" | "noRemote" | "ready" | "failed";
  repo: HostedRepo | null;
  projects: Project[];
  chosen: string | null;
  board: Board | null;
  reading: boolean;
  problem: string | null;
}

const message = (error: unknown) =>
  error instanceof RpcFailure
    ? `${error.message} (${error.code})`
    : error instanceof Error
      ? error.message
      : `${error}`;

export class ProjectsStore {
  readonly #sidecar: Sidecar;
  readonly #root: string;
  readonly #listeners = new Set<(state: State) => void>();
  /** Answers of an older read are dropped. */
  #runs = 0;
  #state: State = {
    phase: "loading",
    repo: null,
    projects: [],
    chosen: null,
    board: null,
    reading: false,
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
      const account = await this.#sidecar.call("graft.hosting.account", { root: this.#root });
      if (mine !== this.#runs) return;
      if (!account.signedIn) return this.#set({ phase: "signedOut", board: null });
      const { target } = await this.#sidecar.call("graft.hosting.repo", { root: this.#root });
      if (mine !== this.#runs) return;
      if (!target) return this.#set({ phase: "noRemote", board: null });
      const { projects } = await this.#sidecar.call("graft.projects.list", { repo: target });
      if (mine !== this.#runs) return;
      const kept = projects.find((p) => p.id === this.#state.chosen) ?? projects.find((p) => !p.closed);
      this.#set({ phase: "ready", repo: target, projects, chosen: kept?.id ?? null, problem: null });
      if (kept) await this.#read(kept.id, mine);
      else this.#set({ board: null });
    } catch (error) {
      if (mine !== this.#runs) return;
      this.#set({ phase: this.#state.phase === "ready" ? "ready" : "failed", reading: false, problem: message(error) });
    }
  }

  async #read(id: string, mine: number): Promise<void> {
    const repo = this.#state.repo;
    if (!repo) return;
    this.#set({ reading: true });
    try {
      const board = await this.#sidecar.call("graft.projects.board", { repo, id });
      if (mine === this.#runs) this.#set({ board, reading: false, problem: null });
    } catch (error) {
      if (mine === this.#runs) this.#set({ reading: false, problem: message(error) });
    }
  }

  choose(id: string): Promise<void> {
    this.#set({ chosen: id, board: null, problem: null });
    return this.#read(id, ++this.#runs);
  }

  /** A board costs requests: only Refresh reads it again once it is shown. */
  async refresh(): Promise<void> {
    if (this.#state.phase !== "ready") await this.load();
  }

  accountChanged(): void {
    this.#set({ phase: "loading", projects: [], board: null, problem: null });
    void this.load();
  }
}
