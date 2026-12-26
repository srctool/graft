// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

/**
 * One issue's state: the repository and the issue with its conversation. No DOM here. Every answer carries the
 * generation it was asked in, so one that arrives late is dropped.
 */

import type { HostedRepo, HostingAccount, IssueDetailResult } from "@srctool/graft-protocol";
import { type Problem, problemOf, type Sidecar } from "@srctool/graft-shared";

export interface State {
  phase: "loading" | "signedOut" | "noRemote" | "ready" | "failed";
  repo: HostedRepo | null;
  number: number;
  detail: IssueDetailResult | null;
  refreshing: boolean;
  /** With `phase: "failed"` it is all there is; with `ready` the page is out of date. */
  problem: Problem | null;
  ghAvailable: boolean;
  signingIn: boolean;
  signInProblem: Problem | null;
}

export class IssueStore {
  readonly #sidecar: Sidecar;
  readonly #root: string;
  readonly #listeners = new Set<(state: State) => void>();
  #generation = 0;
  #state: State;

  constructor(sidecar: Sidecar, root: string, number: number) {
    this.#sidecar = sidecar;
    this.#root = root;
    this.#state = {
      phase: "loading",
      repo: null,
      number,
      detail: null,
      refreshing: false,
      problem: null,
      ghAvailable: false,
      signingIn: false,
      signInProblem: null,
    };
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

  /** Account, repository, then the issue. */
  async load(): Promise<void> {
    const generation = ++this.#generation;
    this.#set({ phase: "loading", problem: null, detail: null, refreshing: false });
    try {
      const account: HostingAccount = await this.#sidecar.call("graft.hosting.account", { root: this.#root });
      if (generation !== this.#generation) return;
      if (!account.signedIn) {
        this.#set({ phase: "signedOut", ghAvailable: account.ghAvailable });
        return;
      }
      const where = await this.#sidecar.call("graft.hosting.repo", { root: this.#root });
      if (generation !== this.#generation) return;
      if (!where.target) {
        this.#set({ phase: "noRemote", repo: null });
        return;
      }
      this.#set({ repo: where.target });
    } catch (error) {
      if (generation === this.#generation) this.#fail(error);
      return;
    }
    await this.#read(generation, false);
  }

  /** The issue again, keeping what is on screen until the new answer is there. */
  async refresh(): Promise<void> {
    const { phase, refreshing } = this.#state;
    if (phase === "loading" || refreshing) return;
    if (phase !== "ready") return void (await this.load());
    this.#set({ refreshing: true });
    await this.#read(++this.#generation, true);
  }

  async #read(generation: number, keep: boolean): Promise<void> {
    const { repo, number } = this.#state;
    if (!repo) return;
    try {
      const detail = await this.#sidecar.call("graft.issues.get", { repo, number });
      if (generation === this.#generation) this.#set({ phase: "ready", detail, problem: null, refreshing: false });
    } catch (error) {
      if (generation !== this.#generation) return;
      if (keep) this.#set({ problem: problemOf(error), refreshing: false });
      else this.#fail(error);
    }
  }

  async comment(body: string): Promise<void> {
    const { repo, number } = this.#state;
    if (!repo) return;
    await this.#sidecar.call("graft.issues.comment", { repo, number, body });
    void this.refresh();
  }

  async update(changes: { title?: string; body?: string; state?: "open" | "closed" }): Promise<void> {
    const { repo, number } = this.#state;
    if (!repo) return;
    await this.#sidecar.call("graft.issues.update", { repo, number, ...changes });
    void this.refresh();
  }

  /** A branch for the issue, checked out, with the user assigned. */
  async startWork(): Promise<{ branch: string; assigned: boolean }> {
    const { repo, number, detail } = this.#state;
    if (!repo || !detail) return { branch: "", assigned: false };
    const title = detail.issue.title;
    const made = await this.#sidecar.call("graft.issues.startWork", { root: this.#root, repo, number, title });
    void this.refresh();
    return made;
  }

  async signIn(token: string): Promise<void> {
    await this.#signingIn({ token });
  }

  async signInWithGh(): Promise<void> {
    await this.#signingIn({ source: "gh" });
  }

  async #signingIn(params: { token: string } | { source: "gh" }): Promise<void> {
    if (this.#state.signingIn) return;
    this.#set({ signingIn: true, signInProblem: null });
    try {
      await this.#sidecar.call("graft.hosting.signIn", { ...params, root: this.#root });
    } catch (error) {
      this.#set({ signingIn: false, signInProblem: problemOf(error) });
      return;
    }
    this.#set({ signingIn: false });
    await this.load();
  }

  #fail(error: unknown): void {
    const problem = problemOf(error);
    // A token GitHub refused ends the sign-in: back to the form.
    if (problem.code === "GRAFT-S-HOSTING-SIGNEDOUT") void this.load();
    else this.#set({ phase: "failed", problem, refreshing: false });
  }

  accountChanged(): void {
    void this.load();
  }
}
